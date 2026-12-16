//! Connector pairing runtime shared by the runner daemon (ADR 0010): one
//! pairing scoped to a workspace directory, with writes limited to that
//! tree, optional network isolation, and every command printed and logged.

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

/// Everything one connector pairing needs: the registration bearer, the
/// write-scoped working directory and the local network policy. Shared by
/// `farai connect` (legacy raw connectors) and the runner daemon's
/// per-workspace attachments (ADR 0010) — the limits are enforced locally
/// in exactly the same way for both.
pub struct ConnectorParams {
    pub gateway_url: String,
    pub environment_id: String,
    pub environment_token: String,
    pub name: String,
    /// Writes are limited to this directory tree; reads are unconstrained.
    pub workdir: std::path::PathBuf,
    pub no_network: bool,
    pub arg0_paths: farai_arg0::Arg0DispatchPaths,
}

/// Run one connector pairing until the shutdown future resolves or the
/// pairing itself ends. Prints and logs every command the cloud agent runs
/// here, exactly as `farai connect` always has.
pub async fn run_connector(
    params: ConnectorParams,
    shutdown: impl std::future::Future<Output = ()> + Send,
) -> anyhow::Result<()> {
    let network_policy = connector_network_policy(params.no_network);
    let environment_id = params.environment_id.clone();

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

    let self_exe = params
        .arg0_paths
        .farai_self_exe
        .clone()
        .ok_or_else(|| anyhow::anyhow!("farai executable path is not configured"))?;
    let runtime_paths =
        ExecServerRuntimeOptions::new(self_exe, params.arg0_paths.farai_linux_sandbox_exe.clone())
            .map_err(anyhow::Error::new)?
            .with_exec_observer(observer)
            .with_local_permission_override(Some(
                farai_exec_server::LocalPermissionOverride::Scoped {
                    cwd: farai_utils_absolute_path::AbsolutePathBuf::from_absolute_path(
                        &params.workdir,
                    )
                    .context("connector workdir is not absolute")?,
                    network: network_policy,
                },
            ));

    let auth = platform_bearer_auth_provider(params.environment_token.clone())
        .map_err(anyhow::Error::new)?;
    let mut remote_config = RemoteEnvironmentConfig::new_with_transport(
        params.gateway_url.clone(),
        params.environment_id.clone(),
        RemoteEnvironmentTransport::Direct,
        auth,
        HttpClientFactory::new(OutboundProxyPolicy::ReqwestDefault),
    )
    .map_err(anyhow::Error::new)?;
    remote_config.name = params.name.clone();

    run_remote_environment_until_shutdown(remote_config, runtime_paths, shutdown)
        .await
        .map_err(anyhow::Error::new)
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
