//! `farai runner`: pair this machine as a local runner, keep it online, and
//! serve workspace attachments (ADR 0010). Independent of `farai login`:
//! the runner secret minted at pairing is the only credential.

use std::collections::HashMap;
use std::io::IsTerminal as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use farai_keyring_store::KeyringStore as _;
use farai_platform_client::client::fetch_auth_config;
use farai_platform_client::cloud::http_client;
use farai_platform_client::credential_store::platform_credential_store;
use farai_platform_client::runner::RUNNER_SECRET_SERVICE;
use farai_platform_client::runner::RunnerClient;
use farai_platform_client::runner::RunnerConfig;
use farai_platform_client::runner::delete_runner_config;
use farai_platform_client::runner::load_runner_config;
use farai_platform_client::runner::pair_lookup;
use farai_platform_client::runner::pair_redeem;
use farai_platform_client::runner::resolve_workspace_dir_name;
use farai_platform_client::runner::runner_secret_account;
use farai_platform_client::runner::save_runner_config;
use farai_websocket_client::WebSocketConnector;
use futures::StreamExt as _;
use tokio_tungstenite::tungstenite::Message;

use crate::connect::ConnectorParams;
use crate::connect::run_connector;

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_else(|| "local-runner".to_string())
}

fn normalize_cloud_url(url: &str) -> String {
    let url = url.trim_end_matches('/');
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

fn gateway_ws_url(gateway_url: &str) -> String {
    let base = gateway_url.trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_string()
    };
    format!("{ws}/v1/runners/connect")
}

/// Load the runner config and secret, or bail with guidance.
fn load_runner_identity() -> anyhow::Result<(RunnerConfig, String)> {
    let config = load_runner_config()?.ok_or_else(|| {
        anyhow::anyhow!("this machine is not paired; run `farai runner pair <CODE>` first")
    })?;
    let store = platform_credential_store()?;
    let account = runner_secret_account(&config.api_url);
    let secret = store
        .load(RUNNER_SECRET_SERVICE, &account)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .ok_or_else(|| anyhow::anyhow!(
            "runner secret missing from the credential store; pair again with `farai runner pair <CODE>`"
        ))?;
    Ok((config, secret))
}

/// `farai runner pair <CODE>`: preview what the code binds, ask consent,
/// redeem, store the secret and the non-secret config.
pub async fn runner_pair(
    code: &str,
    cloud_url: Option<String>,
    name: Option<String>,
    yes: bool,
) -> anyhow::Result<()> {
    let api_url = match cloud_url.as_deref() {
        Some(url) => normalize_cloud_url(url),
        None => match farai_platform_client::config::load_cloud_config()? {
            Some(config) => config.api_url,
            None => anyhow::bail!(
                "no cloud URL known; pass --cloud-url, e.g. `--cloud-url https://api.farai.red`"
            ),
        },
    };
    if load_runner_config()?.is_some() {
        anyhow::bail!("this machine is already paired as a runner; `farai runner unpair` first");
    }
    let http = http_client();
    let lookup = pair_lookup(&http, &api_url, code).await?;

    let name = name.unwrap_or_else(hostname);
    if !yes {
        if !std::io::stdin().is_terminal() {
            anyhow::bail!(
                "pairing lets cloud workspaces run commands on this machine; \
                 pass --yes to consent non-interactively"
            );
        }
        eprintln!();
        eprintln!("You are about to pair this machine as a runner:");
        eprintln!("  org:   {} ({})", lookup.org_name, lookup.org_id);
        eprintln!("  scope: {}", lookup.scope);
        eprintln!("  user:  {}", lookup.user_email);
        eprintln!("  name:  {name}");
        eprintln!();
        eprintln!(
            "Cloud workspaces you (or your org, for org-scope runners) choose will run \
             commands on this machine as your OS user, each in its own directory under \
             the workdir you pass to `farai runner start`. Every command is printed and logged."
        );
        eprint!("type \"yes\" to continue: ");
        std::io::stderr().flush().ok();
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .context("reading consent")?;
        if line.trim() != "yes" {
            anyhow::bail!("not consented; nothing paired");
        }
    }

    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let version = env!("CARGO_PKG_VERSION").to_string();
    let paired = pair_redeem(&http, &api_url, code, &name, &os, &arch, &version).await?;

    // The control socket needs the gateway base URL; auth config is public.
    let auth_config = fetch_auth_config(&http, &api_url).await?;
    let config = RunnerConfig {
        api_url: api_url.clone(),
        gateway_url: auth_config.gateway_url.trim_end_matches('/').to_string(),
        runner_id: paired.runner_id.clone(),
        name: name.clone(),
    };
    save_runner_config(&config)?;
    let store = platform_credential_store()?;
    store
        .save(
            RUNNER_SECRET_SERVICE,
            &runner_secret_account(&api_url),
            &paired.runner_secret,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    println!(
        "paired as runner `{name}` in org {} (scope {}); run `farai runner start` to come online",
        lookup.org_name, lookup.scope
    );
    Ok(())
}

/// `farai runner status`: show what this machine is paired as.
pub async fn runner_status() -> anyhow::Result<()> {
    let (config, secret) = load_runner_identity()?;
    let client = RunnerClient::new(http_client(), &config.api_url, &secret);
    match client.self_info().await {
        Ok(info) => {
            println!("runner:    {}", info.name);
            println!("org:       {} ({})", info.org_name, info.org_id);
            println!("scope:     {}", info.scope);
            println!("runner id: {}", info.runner_id);
            println!("paired against {}", config.api_url);
        }
        Err(err) => {
            println!("runner is paired locally but the server rejects it: {err}");
            println!(
                "(revoked runners must be paired again; `farai runner unpair` clears local state)"
            );
        }
    }
    Ok(())
}

/// `farai runner unpair`: revoke server-side and delete local state.
pub async fn runner_unpair() -> anyhow::Result<()> {
    let (config, secret) = load_runner_identity()?;
    let client = RunnerClient::new(http_client(), &config.api_url, &secret);
    if let Err(err) = client.self_revoke().await {
        eprintln!("warning: server-side revocation failed ({err}); clearing local state anyway");
    }
    let store = platform_credential_store()?;
    let _ = store.delete(
        RUNNER_SECRET_SERVICE,
        &runner_secret_account(&config.api_url),
    );
    delete_runner_config()?;
    println!("unpaired; the runner is revoked and local state is deleted");
    Ok(())
}

/// One in-flight workspace attachment: the worker child process and the
/// workspace directory it is scoped to. One process per attachment because
/// the exec-server reports its own process working directory to the cloud —
/// only a dedicated process can have the per-workspace cwd.
struct Attachment {
    child: tokio::process::Child,
    dir: PathBuf,
}

/// `farai runner start`: hold the control socket and serve attachments
/// until Ctrl-C. Reconnects with backoff when the socket drops.
pub async fn runner_start(workdir: Option<PathBuf>, no_network: bool) -> anyhow::Result<()> {
    let (config, secret) = load_runner_identity()?;
    let workdir = match workdir {
        Some(dir) => dir,
        None => std::env::current_dir().context("current directory")?,
    };
    std::fs::create_dir_all(&workdir).with_context(|| format!("creating {}", workdir.display()))?;
    println!(
        "runner `{}` online loop starting; workspaces live under {}",
        config.name,
        workdir.display()
    );
    if no_network {
        println!("network isolation: commands have no network access (--no-network)");
    }

    let mut backoff = Duration::from_secs(1);
    loop {
        match control_connection(&config, &secret, &workdir, no_network).await {
            ControlOutcome::Shutdown => {
                println!("runner stopped");
                return Ok(());
            }
            ControlOutcome::Revoked => {
                println!(
                    "this runner was revoked; the control socket is closed. Unpair and pair again to use this machine."
                );
                return Ok(());
            }
            ControlOutcome::Dropped(reason) => {
                println!(
                    "control socket dropped ({reason}); reconnecting in {}s",
                    backoff.as_secs()
                );
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
            ControlOutcome::Connected => {
                backoff = Duration::from_secs(1);
            }
        }
    }
}

enum ControlOutcome {
    /// The connection ended cleanly server-side or the user hit Ctrl-C.
    Shutdown,
    /// The server closed the socket because the runner is revoked.
    Revoked,
    /// Connectivity problem; reconnect.
    Dropped(String),
    /// Placeholder for a clean reconnect (never constructed today).
    #[allow(dead_code)]
    Connected,
}

/// One control-socket lifetime: connect, then multiplex inbound messages,
/// per-workspace attachment tasks and Ctrl-C until the socket ends.
async fn control_connection(
    config: &RunnerConfig,
    secret: &str,
    workdir: &std::path::Path,
    no_network: bool,
) -> ControlOutcome {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

    let url = gateway_ws_url(&config.gateway_url);
    let mut request = match url.as_str().into_client_request() {
        Ok(request) => request,
        Err(err) => return ControlOutcome::Dropped(format!("bad control url: {err}")),
    };
    let bearer = match format!("Bearer {secret}").parse() {
        Ok(value) => value,
        Err(err) => return ControlOutcome::Dropped(format!("bad bearer header: {err}")),
    };
    request.headers_mut().insert("authorization", bearer);
    let connector = match WebSocketConnector::new(&farai_http_client::HttpClientFactory::new(
        farai_http_client::OutboundProxyPolicy::ReqwestDefault,
    )) {
        Ok(connector) => connector.with_tcp_nodelay(),
        Err(err) => return ControlOutcome::Dropped(format!("ws connector: {err}")),
    };
    let (socket, _) = match connector
        .connect(
            request,
            tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default(),
        )
        .await
    {
        Ok(pair) => pair,
        Err(err) => return ControlOutcome::Dropped(format!("connect failed: {err}")),
    };
    println!("control socket connected");
    let mut socket = socket;
    let mut attachments: HashMap<String, Attachment> = HashMap::new();

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                for (_, mut attachment) in attachments.drain() {
                    let _ = attachment.child.kill().await;
                }
                return ControlOutcome::Shutdown;
            }
            frame = socket.next() => {
                let frame = match frame {
                    Some(Ok(frame)) => frame,
                    Some(Err(err)) => {
                        for (_, mut attachment) in attachments.drain() {
                            let _ = attachment.child.kill().await;
                        }
                        return ControlOutcome::Dropped(format!("{err}"));
                    }
                    None => {
                        for (_, mut attachment) in attachments.drain() {
                            let _ = attachment.child.kill().await;
                        }
                        return ControlOutcome::Dropped("server closed".to_string());
                    }
                };
                match frame {
                    Message::Text(text) => {
                        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                            continue;
                        };
                        match value["type"].as_str() {
                            Some("attach") => {
                                let env_id = value["environment_id"].as_str().unwrap_or_default().to_string();
                                let session_id = value["session_id"].as_str().unwrap_or_default().to_string();
                                let session_name = value["session_name"].as_str().unwrap_or("workspace").to_string();
                                if env_id.is_empty() || attachments.contains_key(&env_id) {
                                    continue; // the daemon is idempotent
                                }
                                let dir_name = resolve_workspace_dir_name(workdir, &session_name, &session_id);
                                let dir = workdir.join(&dir_name);
                                println!("attach {env_id}: workspace `{session_name}` in {}", dir.display());
                                if let Err(err) = std::fs::create_dir_all(&dir) {
                                    eprintln!("attach {env_id}: cannot create {}: {err}", dir.display());
                                    continue;
                                }
                                let Ok(exe) = std::env::current_exe() else {
                                    eprintln!("attach {env_id}: cannot resolve own executable");
                                    continue;
                                };
                                let mut command = tokio::process::Command::new(exe);
                                command
                                    .arg("runner")
                                    .arg("attach-worker")
                                    .arg(&env_id)
                                    .arg(&session_name)
                                    .current_dir(&dir)
                                    .stdin(std::process::Stdio::null())
                                    .stdout(std::process::Stdio::inherit())
                                    .stderr(std::process::Stdio::inherit())
                                    .kill_on_drop(true);
                                if no_network {
                                    command.arg("--no-network");
                                }
                                match command.spawn() {
                                    Ok(child) => {
                                        attachments
                                            .insert(env_id, Attachment { child, dir });
                                    }
                                    Err(err) => {
                                        eprintln!("attach {env_id}: worker spawn failed: {err}");
                                    }
                                }
                            }
                            Some("detach") => {
                                let env_id = value["environment_id"].as_str().unwrap_or_default().to_string();
                                if let Some(mut attachment) = attachments.remove(&env_id) {
                                    println!("detach {env_id}: closing {}", attachment.dir.display());
                                    let _ = attachment.child.kill().await;
                                }
                            }
                            _ => {}
                        }
                    }
                    Message::Close(frame) => {
                        for (_, mut attachment) in attachments.drain() {
                            let _ = attachment.child.kill().await;
                        }
                        let reason = frame
                            .as_ref()
                            .map(|f| f.reason.to_string())
                            .unwrap_or_default();
                        if reason.contains("revoked") {
                            return ControlOutcome::Revoked;
                        }
                        return ControlOutcome::Dropped(format!("close frame: {reason}"));
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Internal worker: one process per workspace attachment, spawned by the
/// daemon with the per-workspace directory as its cwd. The exec-server
/// reports the process cwd to the cloud as the environment's working
/// directory, so the cloud agent lands in the right place; the write scope
/// is the same directory.
pub async fn runner_attach_worker(
    environment_id: &str,
    session_name: &str,
    no_network: bool,
    arg0_paths: farai_arg0::Arg0DispatchPaths,
) -> anyhow::Result<()> {
    let (config, secret) = load_runner_identity()?;
    let api = RunnerClient::new(http_client(), &config.api_url, &secret);
    let token = api.environment_token(environment_id).await?;
    let workdir = std::env::current_dir().context("worker cwd")?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = shutdown_tx.send(());
        }
    });
    run_connector(
        ConnectorParams {
            gateway_url: config.gateway_url.clone(),
            environment_id: environment_id.to_string(),
            environment_token: token,
            name: session_name.to_string(),
            workdir,
            no_network,
            arg0_paths,
        },
        async move {
            let _ = shutdown_rx.await;
        },
    )
    .await
}
