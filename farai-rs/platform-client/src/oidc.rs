//! OIDC discovery, the device authorization grant (RFC 8628), refresh, and
//! revocation against the issuer advertised by the control plane.

use anyhow::Context as _;
use serde::Deserialize;
use std::time::Duration;

pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

#[derive(Debug, Clone, Deserialize)]
pub struct OidcDiscovery {
    pub issuer: String,
    pub device_authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub revocation_endpoint: Option<String>,
}

pub async fn discover_oidc(http: &reqwest::Client, issuer: &str) -> anyhow::Result<OidcDiscovery> {
    let url = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    );
    let response = http.get(&url).send().await?;
    if !response.status().is_success() {
        anyhow::bail!(
            "OIDC discovery at {url} failed with status {}",
            response.status()
        );
    }
    response
        .json::<OidcDiscovery>()
        .await
        .context("invalid OIDC discovery document")
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default)]
    pub expires_in: u64,
}

fn default_interval() -> u64 {
    5
}

pub async fn request_device_authorization(
    http: &reqwest::Client,
    device_authorization_endpoint: &str,
    client_id: &str,
    scopes: &str,
) -> anyhow::Result<DeviceAuthorization> {
    let response = http
        .post(device_authorization_endpoint)
        .form(&[("client_id", client_id), ("scope", scopes)])
        .send()
        .await?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("device authorization request failed with status {status}: {body}");
    }
    response
        .json::<DeviceAuthorization>()
        .await
        .context("invalid device authorization response")
}

#[derive(Debug, Clone, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct TokenError {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

/// Outcome of one poll against the token endpoint.
#[derive(Debug)]
pub enum PollOutcome {
    /// Not authorized yet; wait this long before the next poll. `slow_down`
    /// responses already have the RFC-mandated +5s folded in.
    Pending(Duration),
    Done(TokenSet),
    /// Terminal failure (`expired_token`, `access_denied`, or a server error).
    Failed(String),
}

pub async fn poll_device_token_once(
    http: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    device_code: &str,
    interval: Duration,
) -> anyhow::Result<PollOutcome> {
    let response = http
        .post(token_endpoint)
        .form(&[
            ("grant_type", DEVICE_GRANT_TYPE),
            ("device_code", device_code),
            ("client_id", client_id),
        ])
        .send()
        .await?;
    if response.status().is_success() {
        let tokens = response
            .json::<TokenSet>()
            .await
            .context("invalid token response")?;
        return Ok(PollOutcome::Done(tokens));
    }
    let error = response.json::<TokenError>().await.unwrap_or(TokenError {
        error: "unknown_error".into(),
        error_description: None,
    });
    Ok(match error.error.as_str() {
        "authorization_pending" => PollOutcome::Pending(interval),
        "slow_down" => PollOutcome::Pending(interval + Duration::from_secs(5)),
        other => PollOutcome::Failed(
            error
                .error_description
                .unwrap_or_else(|| format!("device authorization failed: {other}")),
        ),
    })
}

/// Drive the device flow to completion, sleeping between polls. Honors the
/// server's interval and `slow_down` adjustments; fails on `expired_token`
/// or when the device code's lifetime elapses.
pub async fn poll_device_token_until_done(
    http: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    authorization: &DeviceAuthorization,
) -> anyhow::Result<TokenSet> {
    let mut interval = Duration::from_secs(authorization.interval.max(1));
    let deadline = std::time::Instant::now()
        + Duration::from_secs(if authorization.expires_in == 0 {
            600
        } else {
            authorization.expires_in
        });
    loop {
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("device authorization expired before it was approved");
        }
        tokio::time::sleep(interval).await;
        match poll_device_token_once(
            http,
            token_endpoint,
            client_id,
            &authorization.device_code,
            interval,
        )
        .await?
        {
            PollOutcome::Pending(next) => interval = next,
            PollOutcome::Done(tokens) => return Ok(tokens),
            PollOutcome::Failed(message) => anyhow::bail!(message),
        }
    }
}

pub async fn refresh_tokens(
    http: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    refresh_token: &str,
) -> anyhow::Result<TokenSet> {
    let response = http
        .post(token_endpoint)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ])
        .send()
        .await?;
    if !response.status().is_success() {
        let error = response.json::<TokenError>().await.unwrap_or(TokenError {
            error: "unknown_error".into(),
            error_description: None,
        });
        anyhow::bail!(
            "token refresh failed: {}",
            error.error_description.unwrap_or(error.error)
        );
    }
    response
        .json::<TokenSet>()
        .await
        .context("invalid refresh response")
}

/// Best-effort revocation of the refresh token (RFC 7009). Zitadel advertises
/// a revocation endpoint; when it does not, there is nothing to revoke.
pub async fn revoke_refresh_token(
    http: &reqwest::Client,
    revocation_endpoint: Option<&str>,
    client_id: &str,
    refresh_token: &str,
) -> anyhow::Result<()> {
    let Some(endpoint) = revocation_endpoint else {
        return Ok(());
    };
    let response = http
        .post(endpoint)
        .form(&[
            ("token", refresh_token),
            ("client_id", client_id),
            ("token_type_hint", "refresh_token"),
        ])
        .send()
        .await?;
    if !response.status().is_success() {
        anyhow::bail!("token revocation failed with status {}", response.status());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::Mock;
    use wiremock::MockServer;
    use wiremock::ResponseTemplate;
    use wiremock::matchers::method;
    use wiremock::matchers::path;

    #[tokio::test]
    async fn poll_pending_then_slow_down_then_success() {
        let server = MockServer::start().await;
        // The mock hands out, in order: pending, slow_down, success.
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter2 = counter.clone();
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(move |_req: &wiremock::Request| {
                let n = counter2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                match n {
                    0 => ResponseTemplate::new(400).set_body_json(serde_json::json!({
                        "error": "authorization_pending"
                    })),
                    1 => ResponseTemplate::new(400).set_body_json(serde_json::json!({
                        "error": "slow_down"
                    })),
                    _ => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "access_token": "at-1",
                        "refresh_token": "rt-1",
                        "expires_in": 300
                    })),
                }
            })
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let url = format!("{}/token", server.uri());
        let first = poll_device_token_once(&http, &url, "client", "dc", Duration::from_secs(5))
            .await
            .unwrap();
        assert!(matches!(first, PollOutcome::Pending(d) if d == Duration::from_secs(5)));
        let second = poll_device_token_once(&http, &url, "client", "dc", Duration::from_secs(5))
            .await
            .unwrap();
        assert!(matches!(second, PollOutcome::Pending(d) if d == Duration::from_secs(10)));
        let third = poll_device_token_once(&http, &url, "client", "dc", Duration::from_secs(10))
            .await
            .unwrap();
        match third {
            PollOutcome::Done(tokens) => {
                assert_eq!(tokens.access_token, "at-1");
                assert_eq!(tokens.refresh_token.as_deref(), Some("rt-1"));
            }
            other => panic!("expected Done, got {other:?}"),
        }
        let _ = counter;
    }

    #[tokio::test]
    async fn expired_token_is_terminal() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": "expired_token"
            })))
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let outcome = poll_device_token_once(
            &http,
            &format!("{}/token", server.uri()),
            "client",
            "dc",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(matches!(outcome, PollOutcome::Failed(_)));
    }

    #[tokio::test]
    async fn refresh_uses_refresh_token_grant() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "at-2",
                "refresh_token": "rt-2",
                "expires_in": 300
            })))
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let tokens = refresh_tokens(&http, &format!("{}/token", server.uri()), "client", "rt-1")
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "at-2");
        // Zitadel rotates refresh tokens; the new one must replace the old.
        assert_eq!(tokens.refresh_token.as_deref(), Some("rt-2"));
    }
}
