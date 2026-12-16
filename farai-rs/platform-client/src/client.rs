//! Typed REST client for the control-api surface the CLI uses (ADR 0009).

use anyhow::Context as _;
use serde::Deserialize;
use serde::Serialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AuthConfig {
    pub issuer: String,
    pub client_id: String,
    pub scopes: String,
    pub gateway_url: String,
}

pub async fn fetch_auth_config(
    http: &reqwest::Client,
    api_url: &str,
) -> anyhow::Result<AuthConfig> {
    let url = format!("{}/v1/auth/config", api_url.trim_end_matches('/'));
    let response = http.get(&url).send().await?;
    if !response.status().is_success() {
        anyhow::bail!(
            "failed to fetch auth config from {url}: status {}",
            response.status()
        );
    }
    response
        .json::<AuthConfig>()
        .await
        .context("invalid /v1/auth/config response")
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct OrgMembership {
    pub org_id: String,
    pub org_name: String,
    pub role: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExchangeSuccess {
    pub access_token: String,
    pub expires_at: u64,
    pub org_id: String,
    pub role: String,
}

#[derive(Debug)]
pub enum ExchangeResult {
    Exchanged(Box<ExchangeSuccess>),
    /// 409: several memberships and no org_id — the caller must pick one.
    OrgSelection(Vec<OrgMembership>),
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

pub async fn exchange_zitadel_token(
    http: &reqwest::Client,
    api_url: &str,
    zitadel_access_token: &str,
    org_id: Option<&str>,
) -> anyhow::Result<ExchangeResult> {
    let url = format!("{}/v1/auth/exchange", api_url.trim_end_matches('/'));
    let mut body = serde_json::json!({ "zitadel_access_token": zitadel_access_token });
    if let Some(org_id) = org_id {
        body["org_id"] = serde_json::json!(org_id);
    }
    let response = http.post(&url).json(&body).send().await?;
    if response.status() == reqwest::StatusCode::CONFLICT {
        #[derive(Deserialize)]
        struct ConflictBody {
            memberships: Vec<OrgMembership>,
        }
        let body = response
            .json::<ConflictBody>()
            .await
            .context("invalid 409 response from exchange")?;
        return Ok(ExchangeResult::OrgSelection(body.memberships));
    }
    if !response.status().is_success() {
        anyhow::bail!("token exchange failed: {}", error_message(response).await);
    }
    let success = response
        .json::<ExchangeSuccess>()
        .await
        .context("invalid exchange response")?;
    Ok(ExchangeResult::Exchanged(Box::new(success)))
}

#[derive(Debug, Clone, Deserialize)]
pub struct MeResponse {
    pub user_id: String,
    pub zitadel_sub: String,
    pub org_id: String,
    pub role: String,
    #[serde(default)]
    pub memberships: Vec<OrgMembership>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub attested_at: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ConnectorEnvironment {
    #[serde(flatten)]
    pub environment: EnvironmentInfo,
    #[serde(default)]
    pub environment_token: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct EnvironmentInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub status: String,
    #[serde(default)]
    pub runner_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub project_id: String,
    pub status: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Serialize)]
struct CreateProjectBody<'a> {
    name: &'a str,
}

#[derive(Serialize)]
struct AttestProjectBody<'a> {
    attestation_text: &'a str,
}

#[derive(Serialize)]
struct CreateSessionBody<'a> {
    project_id: &'a str,
    origin: &'a str,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct RunnerListEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub runner_type: String,
    pub name: String,
    #[serde(default)]
    pub scope: Option<String>,
    pub status: String,
    #[serde(default)]
    pub last_seen_at: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub owner_user_id: Option<String>,
}

/// Bearer-authenticated control-api client.
#[derive(Debug, Clone)]
pub struct PlatformClient {
    http: reqwest::Client,
    api_url: String,
    token: String,
}

impl PlatformClient {
    pub fn new(http: reqwest::Client, api_url: &str, token: &str) -> Self {
        Self {
            http,
            api_url: api_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.api_url)
    }

    async fn decode<T: serde::de::DeserializeOwned>(
        &self,
        response: reqwest::Response,
        what: &str,
    ) -> anyhow::Result<T> {
        if !response.status().is_success() {
            anyhow::bail!("{what} failed: {}", error_message(response).await);
        }
        response
            .json::<T>()
            .await
            .with_context(|| format!("invalid {what} response"))
    }

    pub async fn me(&self) -> anyhow::Result<MeResponse> {
        let response = self
            .http
            .get(self.url("/v1/me"))
            .bearer_auth(&self.token)
            .send()
            .await?;
        self.decode(response, "/v1/me").await
    }

    pub async fn list_projects(&self) -> anyhow::Result<Vec<ProjectInfo>> {
        let response = self
            .http
            .get(self.url("/v1/projects"))
            .bearer_auth(&self.token)
            .send()
            .await?;
        self.decode(response, "list projects").await
    }

    pub async fn create_project(&self, name: &str) -> anyhow::Result<ProjectInfo> {
        let response = self
            .http
            .post(self.url("/v1/projects"))
            .bearer_auth(&self.token)
            .json(&CreateProjectBody { name })
            .send()
            .await?;
        self.decode(response, "create project").await
    }

    /// Sessions can only be created in attested projects. Attestation is the
    /// user's explicit authorization statement; the CLI never writes it on
    /// their behalf.
    pub async fn attest_project(&self, id: &str, attestation_text: &str) -> anyhow::Result<()> {
        let response = self
            .http
            .post(self.url(&format!("/v1/projects/{id}/attest")))
            .bearer_auth(&self.token)
            .json(&AttestProjectBody { attestation_text })
            .send()
            .await?;
        let _: serde_json::Value = self.decode(response, "attest project").await?;
        Ok(())
    }

    pub async fn list_sessions(&self) -> anyhow::Result<Vec<SessionInfo>> {
        let response = self
            .http
            .get(self.url("/v1/sessions"))
            .bearer_auth(&self.token)
            .send()
            .await?;
        self.decode(response, "list sessions").await
    }

    /// Lists the execution environments registered on a session.
    pub async fn list_environments(
        &self,
        session_id: &str,
    ) -> anyhow::Result<Vec<EnvironmentInfo>> {
        let response = self
            .http
            .get(self.url(&format!("/v1/sessions/{session_id}/environments")))
            .bearer_auth(&self.token)
            .send()
            .await?;
        self.decode(response, "list environments").await
    }

    /// Creates a connector environment on a session. The returned
    /// environment token is the registration bearer for the exec-server's
    /// direct registration at the gateway.
    pub async fn create_connector_environment(
        &self,
        session_id: &str,
        name: &str,
    ) -> anyhow::Result<ConnectorEnvironment> {
        let response = self
            .http
            .post(self.url(&format!("/v1/sessions/{session_id}/environments")))
            .bearer_auth(&self.token)
            .json(&serde_json::json!({
                "kind": "connector",
                "name": name,
            }))
            .send()
            .await?;
        self.decode(response, "create connector environment").await
    }

    pub async fn create_session(&self, project_id: &str) -> anyhow::Result<SessionInfo> {
        let response = self
            .http
            .post(self.url("/v1/sessions"))
            .bearer_auth(&self.token)
            .json(&CreateSessionBody {
                project_id,
                origin: "cli",
            })
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::CONFLICT {
            let message = error_message(response).await;
            if message.contains("attest") {
                anyhow::bail!(
                    "create session failed: {message}; attest it with `farai projects attest {project_id} --statement \"<why you authorize this project>\"`"
                );
            }
            anyhow::bail!("create session failed: {message}");
        }
        self.decode(response, "create session").await
    }

    pub async fn get_session(&self, id: &str) -> anyhow::Result<SessionInfo> {
        let response = self
            .http
            .get(self.url(&format!("/v1/sessions/{id}")))
            .bearer_auth(&self.token)
            .send()
            .await?;
        self.decode(response, "get session").await
    }

    /// `GET /v1/runners`: the cloud entry first, then the usable local
    /// runners (ADR 0010).
    pub async fn list_runners(&self) -> anyhow::Result<Vec<RunnerListEntry>> {
        let response = self
            .http
            .get(self.url("/v1/runners"))
            .bearer_auth(&self.token)
            .send()
            .await?;
        self.decode(response, "list runners").await
    }

    /// Attach a local runner to a session (ADR 0010). Idempotent.
    pub async fn attach_runner(
        &self,
        session_id: &str,
        runner_id: &str,
    ) -> anyhow::Result<EnvironmentInfo> {
        let response = self
            .http
            .post(self.url(&format!("/v1/sessions/{session_id}/environments")))
            .bearer_auth(&self.token)
            .json(&serde_json::json!({ "runner_id": runner_id }))
            .send()
            .await?;
        self.decode(response, "attach runner").await
    }

    pub async fn stop_session(&self, id: &str) -> anyhow::Result<()> {
        let response = self
            .http
            .post(self.url(&format!("/v1/sessions/{id}/stop")))
            .bearer_auth(&self.token)
            .send()
            .await?;
        if !response.status().is_success() {
            anyhow::bail!("stop session failed: {}", error_message(response).await);
        }
        Ok(())
    }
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
    async fn exchange_conflict_yields_org_list() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/auth/exchange"))
            .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
                "error": "multiple memberships; supply org_id",
                "memberships": [
                    {"org_id": "o1", "org_name": "Org One", "role": "owner"},
                    {"org_id": "o2", "org_name": "Org Two", "role": "viewer"}
                ]
            })))
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let result = exchange_zitadel_token(&http, &server.uri(), "zt", None)
            .await
            .unwrap();
        match result {
            ExchangeResult::OrgSelection(orgs) => {
                assert_eq!(orgs.len(), 2);
                assert_eq!(orgs[0].org_name, "Org One");
            }
            other => panic!(
                "expected OrgSelection, got {}",
                std::any::type_name_of_val(&other)
            ),
        }
    }

    #[tokio::test]
    async fn exchange_success_decodes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/auth/exchange"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "pt",
                "expires_at": 1234,
                "org_id": "o1",
                "role": "owner"
            })))
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let result = exchange_zitadel_token(&http, &server.uri(), "zt", Some("o1"))
            .await
            .unwrap();
        match result {
            ExchangeResult::Exchanged(success) => {
                assert_eq!(success.access_token, "pt");
                assert_eq!(success.expires_at, 1234);
            }
            other => panic!(
                "expected Exchanged, got {}",
                std::any::type_name_of_val(&other)
            ),
        }
    }

    #[tokio::test]
    async fn forbidden_surfaces_server_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/auth/exchange"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "error": "no organization membership"
            })))
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let err = exchange_zitadel_token(&http, &server.uri(), "zt", None)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("no organization membership"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn create_session_unattested_project_hints_at_explicit_attest() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions"))
            .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
                "error": "project must be attested before sessions can start"
            })))
            .mount(&server)
            .await;
        let client = PlatformClient::new(reqwest::Client::new(), &server.uri(), "token");
        let err = client
            .create_session("proj-1")
            .await
            .expect_err("unattested project must fail");
        let message = format!("{err}");
        assert!(
            message.contains("farai projects attest proj-1 --statement"),
            "error must point at explicit attestation, got: {message}"
        );
    }

    #[tokio::test]
    async fn create_session_other_conflict_has_no_attest_hint() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions"))
            .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
                "error": "org is over quota"
            })))
            .mount(&server)
            .await;
        let client = PlatformClient::new(reqwest::Client::new(), &server.uri(), "token");
        let err = client
            .create_session("proj-1")
            .await
            .expect_err("conflict must fail");
        let message = format!("{err}");
        assert!(message.contains("over quota"), "got: {message}");
        assert!(
            !message.contains("--statement"),
            "unrelated conflicts must not suggest attestation, got: {message}"
        );
    }
}
