//! High-level cloud session flows shared by the CLI commands and the
//! exec/TUI default-target resolution.

use crate::client::ExchangeResult;
use crate::client::OrgMembership;
use crate::client::PlatformClient;
use crate::client::ProjectInfo;
use crate::client::exchange_zitadel_token;
use crate::client::fetch_auth_config;
use crate::config::CloudConfig;
use crate::config::load_cloud_config;
use crate::config::save_cloud_config;
use crate::credentials::StoredCredentials;
use crate::credentials::delete_credentials;
use crate::credentials::load_credentials;
use crate::credentials::save_credentials;
use crate::oidc::DeviceAuthorization;
use crate::oidc::discover_oidc;
use crate::oidc::poll_device_token_until_done;
use crate::oidc::refresh_tokens;
use crate::oidc::request_device_authorization;
use crate::oidc::revoke_refresh_token;
use anyhow::Context as _;
use farai_keyring_store::KeyringStore;

/// Refresh the platform token when it expires within this margin.
pub const EXPIRY_MARGIN_SECS: u64 = 60;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("farai-cli/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

#[derive(Debug)]
pub enum LoginOutcome {
    LoggedIn {
        org_id: String,
        role: String,
    },
    /// 409 from the exchange: the user belongs to several orgs and must
    /// rerun login with `--org`.
    NeedsOrgSelection(Vec<OrgMembership>),
}

/// Full device-flow login: discovery, device authorization, polling, exchange,
/// then persistence. `notify` is invoked exactly once with the device
/// authorization so the caller can show the user code and verification URL.
pub async fn perform_login(
    store: &dyn KeyringStore,
    api_url: &str,
    org_override: Option<&str>,
    notify: impl FnOnce(&DeviceAuthorization),
) -> anyhow::Result<LoginOutcome> {
    let api_url = api_url.trim_end_matches('/').to_string();
    let http = http_client();
    let auth_config = fetch_auth_config(&http, &api_url).await?;
    let oidc = discover_oidc(&http, &auth_config.issuer).await?;
    let authorization = request_device_authorization(
        &http,
        &oidc.device_authorization_endpoint,
        &auth_config.client_id,
        &auth_config.scopes,
    )
    .await?;
    notify(&authorization);
    let tokens = poll_device_token_until_done(
        &http,
        &oidc.token_endpoint,
        &auth_config.client_id,
        &authorization,
    )
    .await?;
    let refresh_token = tokens.refresh_token.clone().ok_or_else(|| {
        anyhow::anyhow!(
            "the issuer did not return a refresh token; the OIDC app must allow offline_access"
        )
    })?;
    let result =
        exchange_zitadel_token(&http, &api_url, &tokens.access_token, org_override).await?;
    let success = match result {
        ExchangeResult::OrgSelection(memberships) => {
            return Ok(LoginOutcome::NeedsOrgSelection(memberships));
        }
        ExchangeResult::Exchanged(success) => success,
    };
    save_credentials(
        store,
        &api_url,
        &StoredCredentials {
            refresh_token,
            access_token: Some(success.access_token.clone()),
            access_token_expires_at: Some(success.expires_at),
        },
    )?;
    save_cloud_config(&CloudConfig {
        api_url: api_url.clone(),
        org_id: Some(success.org_id.clone()),
        default_project: load_cloud_config()?.and_then(|c| c.default_project),
    })?;
    Ok(LoginOutcome::LoggedIn {
        org_id: success.org_id,
        role: success.role,
    })
}

/// Revoke the refresh token at the issuer and clear the keyring entries.
/// Best-effort on the network side: local state is always cleared.
pub async fn perform_logout(store: &dyn KeyringStore) -> anyhow::Result<()> {
    let Some(config) = load_cloud_config()? else {
        return Ok(());
    };
    let http = http_client();
    if let Some(credentials) = load_credentials(store, &config.api_url)?
        && let Ok(auth_config) = fetch_auth_config(&http, &config.api_url).await
        && let Ok(oidc) = discover_oidc(&http, &auth_config.issuer).await
    {
        let _ = revoke_refresh_token(
            &http,
            oidc.revocation_endpoint.as_deref(),
            &auth_config.client_id,
            &credentials.refresh_token,
        )
        .await
        .map_err(|err| tracing::warn!("token revocation failed: {err}"));
    }
    delete_credentials(store, &config.api_url)?;
    Ok(())
}

/// A usable platform access token plus the config it belongs to.
pub struct FreshToken {
    pub access_token: String,
    pub config: CloudConfig,
}

/// Load credentials and return a platform token, refreshing the Zitadel token
/// and re-exchanging when the platform token is expired or close to expiry
/// (ADR 0009). Persists rotated credentials back to the keyring.
pub async fn ensure_fresh_platform_token(store: &dyn KeyringStore) -> anyhow::Result<FreshToken> {
    let config = load_cloud_config()?
        .ok_or_else(|| anyhow::anyhow!("not logged in; run `farai login` first"))?;
    let Some(credentials) = load_credentials(store, &config.api_url)? else {
        anyhow::bail!("not logged in; run `farai login` first");
    };
    if let (Some(access_token), Some(expires_at)) = (
        credentials.access_token.clone(),
        credentials.access_token_expires_at,
    ) && expires_at > unix_now() + EXPIRY_MARGIN_SECS
    {
        return Ok(FreshToken {
            access_token,
            config,
        });
    }

    let http = http_client();
    let access_token = refresh_and_reexchange(&http, store, &config, &credentials).await?;
    Ok(FreshToken {
        access_token,
        config,
    })
}

/// Refresh the Zitadel token, re-exchange for a fresh platform token, persist
/// rotated credentials. Split from `ensure_fresh_platform_token` so the logic
/// is testable against a mock issuer/control plane.
async fn refresh_and_reexchange(
    http: &reqwest::Client,
    store: &dyn KeyringStore,
    config: &CloudConfig,
    credentials: &StoredCredentials,
) -> anyhow::Result<String> {
    let auth_config = fetch_auth_config(http, &config.api_url).await?;
    let oidc = discover_oidc(http, &auth_config.issuer).await?;
    let tokens = refresh_tokens(
        http,
        &oidc.token_endpoint,
        &auth_config.client_id,
        &credentials.refresh_token,
    )
    .await
    .context("failed to refresh the login session; run `farai login` again")?;
    let result = exchange_zitadel_token(
        http,
        &config.api_url,
        &tokens.access_token,
        config.org_id.as_deref(),
    )
    .await?;
    let success = match result {
        ExchangeResult::Exchanged(success) => success,
        ExchangeResult::OrgSelection(_) => {
            anyhow::bail!(
                "org selection is ambiguous after refresh; run `farai login --org <id>` again"
            );
        }
    };
    save_credentials(
        store,
        &config.api_url,
        &StoredCredentials {
            refresh_token: tokens
                .refresh_token
                .clone()
                .unwrap_or_else(|| credentials.refresh_token.clone()),
            access_token: Some(success.access_token.clone()),
            access_token_expires_at: Some(success.expires_at),
        },
    )?;
    Ok(success.access_token)
}

#[derive(Debug, Clone)]
pub struct CloudSessionEndpoint {
    /// `ws(s)://…/v1/sessions/{id}/app` gateway endpoint for the app server.
    pub websocket_url: String,
    /// Platform access token to send as the bearer.
    pub access_token: String,
    pub session_id: String,
}

/// Convert the HTTP(S) gateway URL from discovery into the WebSocket URL of a
/// session's app endpoint.
pub fn session_app_websocket_url(gateway_url: &str, session_id: &str) -> anyhow::Result<String> {
    let mut url = url::Url::parse(gateway_url.trim_end_matches('/'))
        .with_context(|| format!("invalid gateway url `{gateway_url}`"))?;
    let scheme = match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        other => anyhow::bail!("unsupported gateway url scheme `{other}`"),
    };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("invalid gateway url `{gateway_url}`"))?;
    Ok(format!(
        "{}/v1/sessions/{session_id}/app",
        url.as_str().trim_end_matches('/')
    ))
}

/// A resolved cloud session plus the platform client valid for its org.
pub struct CloudSessionResolution {
    pub endpoint: CloudSessionEndpoint,
    pub client: crate::client::PlatformClient,
}

/// Resolve which cloud session a command should attach to, keeping the
/// platform client for follow-up control-api calls such as environment lists.
pub async fn resolve_cloud_session(
    store: &dyn KeyringStore,
    session_override: Option<&str>,
) -> anyhow::Result<CloudSessionResolution> {
    let fresh = ensure_fresh_platform_token(store).await?;
    let http = http_client();
    let auth_config = fetch_auth_config(&http, &fresh.config.api_url).await?;
    let client = PlatformClient::new(http, &fresh.config.api_url, &fresh.access_token);
    let session_id = match session_override {
        Some(id) => id.to_string(),
        None => {
            let project = match fresh.config.default_project.clone() {
                Some(project) => project,
                None => default_project_from_list(&client.list_projects().await?)?,
            };
            client.create_session(&project).await?.id
        }
    };
    Ok(CloudSessionResolution {
        endpoint: CloudSessionEndpoint {
            websocket_url: session_app_websocket_url(&auth_config.gateway_url, &session_id)?,
            access_token: fresh.access_token,
            session_id,
        },
        client,
    })
}

/// Without a configured default project, the only attested project is the
/// unambiguous choice; otherwise the error lists the candidates.
fn default_project_from_list(projects: &[ProjectInfo]) -> anyhow::Result<String> {
    let attested: Vec<&ProjectInfo> = projects
        .iter()
        .filter(|p| p.attested_at.is_some())
        .collect();
    match attested.as_slice() {
        [only] => Ok(only.id.clone()),
        [] => anyhow::bail!(
            "no attested project yet; create and attest one in the web app or with \
             `farai platform projects create <name>` and `farai platform projects attest <id>`"
        ),
        many => {
            let list = many
                .iter()
                .map(|p| format!("  {}  {}", p.id, p.name))
                .collect::<Vec<_>>()
                .join("\n");
            anyhow::bail!(
                "no default project configured; pick one with \
                 `farai platform projects use <id>`, or pass --session <id>:\n{list}"
            )
        }
    }
}

/// Resolve which cloud session a command should attach to: the explicit
/// `--session` id, or a fresh session in the default project.
pub async fn resolve_cloud_session_endpoint(
    store: &dyn KeyringStore,
    session_override: Option<&str>,
) -> anyhow::Result<CloudSessionEndpoint> {
    Ok(resolve_cloud_session(store, session_override)
        .await?
        .endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_url_conversion() {
        assert_eq!(
            session_app_websocket_url("http://127.0.0.1:8081", "abc").unwrap(),
            "ws://127.0.0.1:8081/v1/sessions/abc/app"
        );
        assert_eq!(
            session_app_websocket_url("https://gw.example.com/", "abc").unwrap(),
            "wss://gw.example.com/v1/sessions/abc/app"
        );
        assert!(session_app_websocket_url("ftp://x", "abc").is_err());
    }

    #[tokio::test]
    async fn refresh_and_reexchange_persists_rotated_credentials() {
        use wiremock::Mock;
        use wiremock::MockServer;
        use wiremock::ResponseTemplate;
        use wiremock::matchers::method;
        use wiremock::matchers::path;

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/auth/config"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issuer": server.uri(),
                "client_id": "client",
                "scopes": "openid",
                "gateway_url": "http://127.0.0.1:1"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issuer": server.uri(),
                "device_authorization_endpoint": format!("{}/device", server.uri()),
                "token_endpoint": format!("{}/token", server.uri())
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "zitadel-fresh",
                "refresh_token": "rt-rotated",
                "expires_in": 300
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/auth/exchange"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "platform-fresh",
                "expires_at": 9999999999_u64,
                "org_id": "o1",
                "role": "owner"
            })))
            .mount(&server)
            .await;

        let store = farai_keyring_store::tests::MockKeyringStore::default();
        let config = crate::config::CloudConfig {
            api_url: server.uri(),
            org_id: Some("o1".into()),
            default_project: None,
        };
        let credentials = crate::credentials::StoredCredentials {
            refresh_token: "rt-old".into(),
            access_token: Some("platform-stale".into()),
            access_token_expires_at: Some(1),
        };
        let http = reqwest::Client::new();
        let token = refresh_and_reexchange(&http, &store, &config, &credentials)
            .await
            .unwrap();
        assert_eq!(token, "platform-fresh");
        let stored = crate::credentials::load_credentials(&store, &server.uri())
            .unwrap()
            .unwrap();
        assert_eq!(stored.refresh_token, "rt-rotated");
        assert_eq!(stored.access_token.as_deref(), Some("platform-fresh"));
        assert_eq!(stored.access_token_expires_at, Some(9999999999));
    }

    #[test]
    fn default_project_picks_the_only_attested_one() {
        let project = |id: &str, attested: bool| ProjectInfo {
            id: id.into(),
            name: format!("name-{id}"),
            attested_at: attested.then(|| "2026-01-01T00:00:00Z".into()),
        };
        assert_eq!(
            default_project_from_list(&[project("a", false), project("b", true)]).unwrap(),
            "b"
        );
        assert!(default_project_from_list(&[project("a", false)]).is_err());
        let err = default_project_from_list(&[project("a", true), project("b", true)])
            .unwrap_err()
            .to_string();
        assert!(err.contains("farai platform projects use") && err.contains("name-b"));
    }
}
