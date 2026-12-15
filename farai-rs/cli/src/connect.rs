//! `farai connect`: attach this machine to a cloud session as a connector
//! environment. The session's agent may then run commands here as the
//! current OS user — the user consents explicitly before anything connects.

use std::io::IsTerminal as _;
use std::io::Write as _;
use std::sync::Arc;

use anyhow::Context as _;
use farai_exec_server::ExecObserver;
use farai_exec_server::ExecServerRuntimeOptions;
use farai_exec_server::RemoteEnvironmentConfig;
use farai_exec_server::RemoteEnvironmentTransport;
use farai_exec_server::platform_bearer_auth_provider;
use farai_exec_server::run_remote_environment_until_shutdown;
use farai_http_client::HttpClientFactory;
use farai_http_client::OutboundProxyPolicy;
use farai_keyring_store::DefaultKeyringStore;
use farai_platform_client::client::PlatformClient;
use farai_platform_client::client::fetch_auth_config;
use farai_platform_client::cloud::ensure_fresh_platform_token;
use farai_platform_client::cloud::http_client;

/// Runs the connector in the foreground until Ctrl-C, printing and logging
/// every command the cloud agent asks this machine to run.
pub async fn platform_connect(
    session_id: &str,
    name: Option<String>,
    yes: bool,
    no_network: bool,
    arg0_paths: farai_arg0::Arg0DispatchPaths,
) -> anyhow::Result<()> {
    let network_policy = connector_network_policy(no_network);
    let fresh = ensure_fresh_platform_token(&DefaultKeyringStore).await?;
    let http = http_client();
    let auth_config = fetch_auth_config(&http, &fresh.config.api_url).await?;
    let client = PlatformClient::new(http, &fresh.config.api_url, &fresh.access_token);

    let session = client
        .get_session(session_id)
        .await
        .with_context(|| format!("cannot see session {session_id}"))?;
    let me = client.me().await?;
    let hostname = std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_else(|| "local machine".to_string());
    let name = name.unwrap_or_else(|| hostname.clone());
    let cwd = std::env::current_dir().context("current directory")?;

    if !yes {
        if !std::io::stdin().is_terminal() {
            anyhow::bail!(
                "connecting lets the cloud session run commands on this machine; \
                 pass --yes to consent non-interactively"
            );
        }
        eprintln!();
        eprintln!("You are about to connect this machine to a cloud session:");
        eprintln!("  org:         {}", me.org_id);
        eprintln!("  project:     {}", session.project_id);
        eprintln!("  session:     {session_id}");
        eprintln!("  environment: {name}");
        eprintln!();
        if no_network {
            eprintln!(
                "The cloud agent will run commands on this machine as your OS user, \
                 inside the local sandbox: commands can read files on this machine, \
                 can only write inside {}, and have no network access. Every command \
                 is printed here and logged. Ctrl-C disconnects.",
                cwd.display()
            );
        } else {
            eprintln!(
                "The cloud agent will run commands on this machine as your OS user, \
                 inside the local sandbox: commands can read files on this machine, \
                 can only write inside {}, and can use this machine's network \
                 (including VPN-only hosts) — pass --no-network to block network \
                 access. Every command is printed here and logged. Ctrl-C disconnects.",
                cwd.display()
            );
        }
        eprint!("type \"yes\" to continue: ");
        std::io::stderr().flush().ok();
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .context("reading consent")?;
        if line.trim() != "yes" {
            anyhow::bail!("not consented; nothing connected");
        }
    }

    let created = client
        .create_connector_environment(session_id, &name)
        .await?;
    let environment_id = created.environment.id.clone();
    println!(
        "connecting environment {environment_id} ({name}) to session {session_id} as user {}; cwd {}",
        std::env::var("USER").unwrap_or_else(|_| "unknown".to_string()),
        cwd.display(),
    );

    // Every inbound exec request is printed and appended to a per-environment
    // log under $FARAI_HOME/connector-logs/.
    let log_dir = farai_utils_home_dir::find_codex_home()?.join("connector-logs");
    std::fs::create_dir_all(&log_dir).with_context(|| format!("creating {}", log_dir.display()))?;
    let log_path = log_dir.join(format!("{environment_id}.log"));
    println!("logging commands to {}", log_path.display());
    let observer = ExecObserver(Arc::new(move |argv: &[String], cwd: &str| {
        let line = format!(
            "{} exec: {} (cwd {cwd})",
            chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%z"),
            shell_join(argv),
        );
        println!("{line}");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            let _ = writeln!(file, "{line}");
        }
    }));

    let self_exe = arg0_paths
        .farai_self_exe
        .clone()
        .ok_or_else(|| anyhow::anyhow!("farai executable path is not configured"))?;
    let runtime_paths =
        ExecServerRuntimeOptions::new(self_exe, arg0_paths.farai_linux_sandbox_exe.clone())
            .map_err(anyhow::Error::new)?
            .with_exec_observer(observer)
            .with_local_permission_override(Some(
                farai_exec_server::LocalPermissionOverride::Scoped {
                    cwd: farai_utils_absolute_path::AbsolutePathBuf::from_absolute_path(&cwd)
                        .context("connector cwd is not absolute")?,
                    network: network_policy,
                },
            ));

    let auth = platform_bearer_auth_provider(created.environment_token.clone())
        .map_err(anyhow::Error::new)?;
    let mut remote_config = RemoteEnvironmentConfig::new_with_transport(
        auth_config.gateway_url.trim_end_matches('/').to_string(),
        environment_id.clone(),
        RemoteEnvironmentTransport::Direct,
        auth,
        HttpClientFactory::new(OutboundProxyPolicy::ReqwestDefault),
    )
    .map_err(anyhow::Error::new)?;
    remote_config.name = name.clone();

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = shutdown_tx.send(());
        }
    });
    let shutdown = async move {
        let _ = shutdown_rx.await;
    };
    let result = run_remote_environment_until_shutdown(remote_config, runtime_paths, shutdown)
        .await
        .map_err(anyhow::Error::new);
    println!("disconnected");
    result
}

/// Maps the `--no-network` flag onto the executor-local network policy:
/// the connector default allows this machine's network (VPN use case) and
/// `--no-network` restores isolation.
fn connector_network_policy(no_network: bool) -> farai_protocol::permissions::NetworkSandboxPolicy {
    if no_network {
        farai_protocol::permissions::NetworkSandboxPolicy::Restricted
    } else {
        farai_protocol::permissions::NetworkSandboxPolicy::Enabled
    }
}

fn shell_join(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if arg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._/=:,".contains(&b))
            {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::connector_network_policy;
    use farai_protocol::permissions::NetworkSandboxPolicy;

    #[test]
    fn connector_network_defaults_to_enabled() {
        assert_eq!(
            connector_network_policy(false),
            NetworkSandboxPolicy::Enabled
        );
    }

    #[test]
    fn no_network_flag_restores_isolation() {
        assert_eq!(
            connector_network_policy(true),
            NetworkSandboxPolicy::Restricted
        );
    }
}
