//! Cloud-session execution environment selection for CLI clients (WS7d).
//!
//! Resolves which of a session's paired environments a thread should use,
//! queries each for its working directory through the app-server connection
//! (`environment/info`, forwarded by the gateway), and assembles the
//! `thread/start.environments` payload. Selection is always client-driven:
//! the cloud never picks environments on the CLI's behalf.

use farai_app_server_protocol::ClientRequest;
use farai_app_server_protocol::EnvironmentInfoParams;
use farai_app_server_protocol::EnvironmentInfoResponse;
use farai_app_server_protocol::TurnEnvironmentParams;
use farai_platform_client::client::EnvironmentInfo;
use farai_utils_path_uri::LegacyAppPathString;

use crate::AppServerClient;

fn next_request_id() -> farai_app_server_protocol::RequestId {
    use std::sync::atomic::AtomicI64;
    use std::sync::atomic::Ordering;
    static COUNTER: AtomicI64 = AtomicI64::new(1);
    farai_app_server_protocol::RequestId::Integer(COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Environments resolved for one thread start, plus user-facing hints.
#[derive(Debug, Default)]
pub struct SessionEnvironmentSelection {
    pub environments: Vec<TurnEnvironmentParams>,
    /// One-line hint printed when no environment could be selected.
    pub hint: Option<String>,
}

/// Selects paired environments: every paired environment (runners first,
/// then connectors) when `requested` is empty, otherwise the named ones.
///
/// Matching accepts an environment's name or id. Unknown names are an error
/// listing every selectable environment.
pub fn select_paired_environments(
    available: &[EnvironmentInfo],
    requested: &[String],
) -> Result<Vec<EnvironmentInfo>, String> {
    let paired: Vec<&EnvironmentInfo> = available
        .iter()
        .filter(|environment| environment.status == "paired")
        .collect();
    if requested.is_empty() {
        let mut runners: Vec<_> = paired
            .iter()
            .filter(|environment| environment.kind == "runner")
            .copied()
            .collect();
        let mut connectors: Vec<_> = paired
            .iter()
            .filter(|environment| environment.kind != "runner")
            .copied()
            .collect();
        runners.append(&mut connectors);
        return Ok(runners.into_iter().cloned().collect());
    }
    let mut selected = Vec::with_capacity(requested.len());
    for name in requested {
        let environment = match paired
            .iter()
            .find(|environment| &environment.name == name || &environment.id == name)
        {
            Some(environment) => environment,
            None => {
                let names = paired
                    .iter()
                    .map(|environment| format!("{} ({})", environment.name, environment.kind))
                    .collect::<Vec<_>>()
                    .join(", ");
                let names = if names.is_empty() {
                    "none".to_string()
                } else {
                    names
                };
                return Err(format!(
                    "unknown environment `{name}`; available paired environments: {names}"
                ));
            }
        };
        if !selected
            .iter()
            .any(|existing: &EnvironmentInfo| existing.id == environment.id)
        {
            selected.push((*environment).clone());
        }
    }
    Ok(selected)
}

/// Resolves `environment/info` for each selected environment through the
/// app-server connection and builds the `thread/start.environments` payload.
/// Environments whose info cannot be read are dropped with a warning in the
/// hint; when nothing remains, the hint tells the user how to connect one.
pub async fn resolve_session_environments(
    client: &AppServerClient,
    available: &[EnvironmentInfo],
    requested: &[String],
    session_id: &str,
) -> color_eyre::eyre::Result<SessionEnvironmentSelection> {
    let selected = select_paired_environments(available, requested)
        .map_err(|message| color_eyre::eyre::eyre!(message))?;
    let mut outcome = SessionEnvironmentSelection::default();
    let mut skipped = Vec::new();
    for environment in selected {
        let info: Result<EnvironmentInfoResponse, _> = client
            .request_typed(ClientRequest::EnvironmentInfo {
                request_id: next_request_id(),
                params: EnvironmentInfoParams {
                    environment_id: environment.id.clone(),
                },
            })
            .await;
        let cwd = match info {
            Ok(info) => info.cwd,
            Err(error) => {
                tracing::warn!(
                    "environment/info for `{}` failed: {error}",
                    environment.name
                );
                None
            }
        };
        let Some(cwd) = cwd else {
            skipped.push(environment.name.clone());
            continue;
        };
        let cwd = LegacyAppPathString::from(cwd);
        outcome.environments.push(TurnEnvironmentParams {
            environment_id: environment.id,
            runtime_workspace_roots: Some(vec![cwd.clone()]),
            cwd,
        });
    }
    let mut hints = Vec::new();
    if !skipped.is_empty() {
        hints.push(format!(
            "skipped environments without a reported working directory: {}",
            skipped.join(", ")
        ));
    }
    if outcome.environments.is_empty() {
        hints.push(format!(
            "no usable execution environments; start one with `farai connect --session {session_id}` or create a runner"
        ));
    }
    outcome.hint = (!hints.is_empty()).then(|| hints.join("; "));
    Ok(outcome)
}

#[cfg(test)]
#[path = "session_environments_tests.rs"]
mod tests;
