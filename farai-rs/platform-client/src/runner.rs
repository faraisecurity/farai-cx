//! Local-runner pairing and daemon support (ADR 0010): unauthenticated
//! pairing-code redemption, runner-secret self endpoints, and the non-secret
//! `runner.toml` state stored next to `cloud.toml`.

use anyhow::Context as _;
use serde::Deserialize;
use serde::Serialize;
use std::path::Path;
use std::path::PathBuf;

pub const RUNNER_CONFIG_FILE: &str = "runner.toml";

/// Non-secret runner state in `$FARAI_HOME/runner.toml`. The secret itself
/// lives in the platform credential store (keyring or the 0600 fallback
/// file) under service `farai-runner`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunnerConfig {
    /// Base URL of the control-api the runner paired against.
    pub api_url: String,
    /// Gateway base URL the control socket connects to.
    pub gateway_url: String,
    /// Runner id returned by pairing.
    pub runner_id: String,
    /// Runner name chosen at pairing.
    #[serde(default)]
    pub name: String,
}

pub fn runner_config_path(home: &Path) -> PathBuf {
    home.join(RUNNER_CONFIG_FILE)
}

pub fn load_runner_config_from(path: &Path) -> anyhow::Result<Option<RunnerConfig>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => {
            let config: RunnerConfig = toml::from_str(&contents)
                .map_err(|err| anyhow::anyhow!("invalid {}: {err}", path.display()))?;
            Ok(Some(config))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub fn save_runner_config_to(path: &Path, config: &RunnerConfig) -> anyhow::Result<()> {
    let contents = toml::to_string_pretty(config)?;
    std::fs::write(path, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn load_runner_config() -> anyhow::Result<Option<RunnerConfig>> {
    let home = farai_utils_home_dir::find_codex_home()?;
    load_runner_config_from(&runner_config_path(home.as_path()))
}

pub fn save_runner_config(config: &RunnerConfig) -> anyhow::Result<()> {
    let home = farai_utils_home_dir::find_codex_home()?;
    std::fs::create_dir_all(home.as_path())?;
    save_runner_config_to(&runner_config_path(home.as_path()), config)
}

pub fn delete_runner_config() -> anyhow::Result<()> {
    let home = farai_utils_home_dir::find_codex_home()?;
    match std::fs::remove_file(runner_config_path(home.as_path())) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Credential-store service and account the runner secret is kept under:
/// one runner per machine, keyed by the control-api URL it paired against.
pub const RUNNER_SECRET_SERVICE: &str = "farai-runner";

pub fn runner_secret_account(api_url: &str) -> String {
    api_url.trim_end_matches('/').to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct PairLookup {
    pub org_id: String,
    pub org_name: String,
    pub scope: String,
    pub user_email: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PairSuccess {
    pub runner_id: String,
    pub runner_secret: String,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    error: String,
}

async fn error_message(response: reqwest::Response) -> String {
    let status = response.status();
    match response.json::<ErrorBody>().await {
        Ok(body) => format!("{status}: {}", body.error),
        Err(_) => format!("{status}"),
    }
}

/// Unauthenticated preview of what a pairing code will bind this machine to.
pub async fn pair_lookup(
    http: &reqwest::Client,
    api_url: &str,
    code: &str,
) -> anyhow::Result<PairLookup> {
    let url = format!("{}/v1/runners/pair/lookup", api_url.trim_end_matches('/'));
    let response = http
        .post(&url)
        .json(&serde_json::json!({ "code": code }))
        .send()
        .await?;
    if !response.status().is_success() {
        anyhow::bail!(
            "pairing code lookup failed: {}",
            error_message(response).await
        );
    }
    response
        .json::<PairLookup>()
        .await
        .context("invalid lookup response")
}

/// Redeem a pairing code. Single use; the secret is returned exactly once.
pub async fn pair_redeem(
    http: &reqwest::Client,
    api_url: &str,
    code: &str,
    name: &str,
    os: &str,
    arch: &str,
    version: &str,
) -> anyhow::Result<PairSuccess> {
    let url = format!("{}/v1/runners/pair", api_url.trim_end_matches('/'));
    let response = http
        .post(&url)
        .json(&serde_json::json!({
            "code": code, "name": name, "os": os, "arch": arch, "version": version,
        }))
        .send()
        .await?;
    if !response.status().is_success() {
        anyhow::bail!("pairing failed: {}", error_message(response).await);
    }
    response
        .json::<PairSuccess>()
        .await
        .context("invalid pair response")
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunnerSelf {
    pub runner_id: String,
    pub name: String,
    pub org_id: String,
    pub org_name: String,
    pub scope: String,
}

/// Runner-secret authenticated client for the self endpoints.
#[derive(Debug, Clone)]
pub struct RunnerClient {
    http: reqwest::Client,
    api_url: String,
    secret: String,
}

impl RunnerClient {
    pub fn new(http: reqwest::Client, api_url: &str, secret: &str) -> Self {
        Self {
            http,
            api_url: api_url.trim_end_matches('/').to_string(),
            secret: secret.to_string(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.api_url)
    }

    pub async fn self_info(&self) -> anyhow::Result<RunnerSelf> {
        let response = self
            .http
            .get(self.url("/v1/runners/self"))
            .bearer_auth(&self.secret)
            .send()
            .await?;
        if !response.status().is_success() {
            anyhow::bail!("runner status failed: {}", error_message(response).await);
        }
        response
            .json::<RunnerSelf>()
            .await
            .context("invalid runner self response")
    }

    /// Revoke this runner server-side (`farai runner unpair`).
    pub async fn self_revoke(&self) -> anyhow::Result<()> {
        let response = self
            .http
            .delete(self.url("/v1/runners/self"))
            .bearer_auth(&self.secret)
            .send()
            .await?;
        if !response.status().is_success() {
            anyhow::bail!("runner unpair failed: {}", error_message(response).await);
        }
        Ok(())
    }

    /// Mint the environment token for an attachment owned by this runner.
    pub async fn environment_token(&self, environment_id: &str) -> anyhow::Result<String> {
        let response = self
            .http
            .post(self.url(&format!(
                "/v1/runners/self/environments/{environment_id}/token"
            )))
            .bearer_auth(&self.secret)
            .send()
            .await?;
        if !response.status().is_success() {
            anyhow::bail!(
                "environment token mint failed: {}",
                error_message(response).await
            );
        }
        #[derive(Deserialize)]
        struct TokenBody {
            environment_token: String,
        }
        Ok(response
            .json::<TokenBody>()
            .await
            .context("invalid environment token response")?
            .environment_token)
    }
}

/// Sanitize a workspace name into a directory-safe slug (ADR 0010 workspace
/// directories): lowercase ASCII alphanumeric runs joined by dashes.
pub fn workspace_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true; // leading dashes suppressed
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        "workspace".to_string()
    } else {
        slug.chars().take(48).collect()
    }
}

/// The stable per-session directory key: the last 12 hex characters of the
/// session id. uuidv7 ids share their leading bytes within a time window, so
/// the random tail is the collision-free part; keying on it also keeps the
/// directory stable across workspace renames.
pub fn workspace_key(session_id: &str) -> String {
    let hex: String = session_id.chars().filter(char::is_ascii_hexdigit).collect();
    let start = hex.len().saturating_sub(12);
    hex[start..].to_string()
}

/// `<slug>-<key>`: the per-workspace directory name a runner daemon uses
/// under its workdir when creating a fresh directory.
pub fn workspace_dir_name(session_name: &str, session_id: &str) -> String {
    format!(
        "{}-{}",
        workspace_slug(session_name),
        workspace_key(session_id)
    )
}

/// Pick the workspace directory under `workdir` for a session: reuse an
/// existing directory ending in `-<key>` (or exactly `<key>`) so renames and
/// slug changes keep the files, otherwise fall back to a fresh
/// `<slug>-<key>` name.
pub fn resolve_workspace_dir_name(
    workdir: &std::path::Path,
    session_name: &str,
    session_id: &str,
) -> String {
    let key = workspace_key(session_id);
    if let Ok(entries) = std::fs::read_dir(workdir) {
        let mut matches: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name == &key || name.ends_with(&format!("-{key}")))
            .collect();
        matches.sort();
        if let Some(existing) = matches.into_iter().next() {
            return existing;
        }
    }
    workspace_dir_name(session_name, session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_config_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = runner_config_path(dir.path());
        let config = RunnerConfig {
            api_url: "https://api.example.com".into(),
            gateway_url: "wss://gw.example.com".into(),
            runner_id: "r1".into(),
            name: "laptop".into(),
        };
        save_runner_config_to(&path, &config).unwrap();
        assert_eq!(load_runner_config_from(&path).unwrap(), Some(config));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn slug_sanitizes() {
        assert_eq!(workspace_slug("Pen-Test ACME, inc."), "pen-test-acme-inc");
        assert_eq!(workspace_slug("  "), "workspace");
        assert_eq!(workspace_slug("münchen"), "m-nchen");
        assert_eq!(workspace_slug("--lead--trail--"), "lead-trail");
    }

    #[test]
    fn dir_name_uses_random_tail_key() {
        let name = workspace_dir_name("My Workspace", "01234567-89ab-cdef-0000-000000000000");
        assert_eq!(name, "my-workspace-000000000000");
    }

    #[test]
    fn same_millisecond_uuidv7_ids_get_different_keys() {
        // uuidv7: same timestamp prefix, different random tail.
        let a = workspace_dir_name("ws", "01a28063-44ae-739c-8e94-c12a3b3964cb");
        let b = workspace_dir_name("ws", "01a28063-44ae-739c-8e94-ffffffffffff");
        assert_ne!(a, b);
        assert!(a.ends_with("-c12a3b3964cb"));
        assert!(b.ends_with("-ffffffffffff"));
    }

    #[test]
    fn rename_reuses_existing_dir() {
        let dir = tempfile::tempdir().unwrap();
        let session_id = "01a28063-44ae-739c-8e94-c12a3b3964cb";
        std::fs::create_dir(dir.path().join("old-name-c12a3b3964cb")).unwrap();
        assert_eq!(
            resolve_workspace_dir_name(dir.path(), "Renamed Workspace", session_id),
            "old-name-c12a3b3964cb"
        );
        // bare key directories are reused too
        std::fs::create_dir(dir.path().join("c12a3b3964cb")).unwrap();
        // the bare key sorts before the slugged one; either is accepted as reuse
        let picked = resolve_workspace_dir_name(dir.path(), "Renamed Workspace", session_id);
        assert!(picked == "c12a3b3964cb" || picked == "old-name-c12a3b3964cb");
    }

    #[test]
    fn fresh_dir_falls_back_to_slug_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("unrelated-c12a3b3964ff")).unwrap();
        assert_eq!(
            resolve_workspace_dir_name(dir.path(), "My WS", "01a28063-44ae-739c-8e94-c12a3b3964cb"),
            "my-ws-c12a3b3964cb"
        );
    }
}
