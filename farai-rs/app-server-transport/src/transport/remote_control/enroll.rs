use super::auth::request_client;
use super::pairing_unavailable_error;
use super::protocol::RemoteControlPairingStatusRequest;
use super::protocol::RemoteControlPairingStatusResponse as BackendRemoteControlPairingStatusResponse;
use super::protocol::RemoteControlTarget;
use super::protocol::StartRemoteControlPairingRequest;
use super::protocol::StartRemoteControlPairingResponse;
use super::server_api::RemoteControlServerRequestError;
use super::server_api::retry_after_with_jitter;
use axum::http::StatusCode;
use farai_app_server_protocol::RemoteControlPairingStartResponse;
use farai_app_server_protocol::RemoteControlPairingStatusResponse;
use farai_http_client::HttpClientFactory;
use farai_state::RemoteControlEnrollmentRecord;
use farai_state::StateRuntime;
use std::io;
use std::io::ErrorKind;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tracing::info;
use tracing::warn;

const REMOTE_CONTROL_PAIRING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const REMOTE_CONTROL_RESPONSE_BODY_MAX_BYTES: usize = 4096;
const REMOTE_CONTROL_SERVER_TOKEN_REFRESH_SKEW_SECS: i64 = 5 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemoteControlEnrollment {
    pub(super) remote_control_target: RemoteControlTarget,
    pub(super) account_id: String,
    pub(super) environment_id: String,
    pub(super) server_id: String,
    pub(super) server_name: String,
    pub(super) remote_control_token: Option<String>,
    pub(super) expires_at: Option<OffsetDateTime>,
    pub(super) next_refresh_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemoteControlServerTokenRefreshRequirement {
    Required,
    Proactive,
    NotNeeded,
}

impl RemoteControlEnrollment {
    pub(super) async fn start_pairing(
        &self,
        http_client_factory: &HttpClientFactory,
        request: StartRemoteControlPairingRequest,
    ) -> io::Result<RemoteControlPairingStartResponse> {
        if self.server_token_refresh_requirement()
            == RemoteControlServerTokenRefreshRequirement::Required
        {
            return Err(pairing_unavailable_error());
        }
        let remote_control_token = self
            .remote_control_token
            .as_deref()
            .ok_or_else(pairing_unavailable_error)?;

        let response = request_client(http_client_factory, &self.remote_control_target.pair_url)
            .await?
            .post(&self.remote_control_target.pair_url)
            .timeout(REMOTE_CONTROL_PAIRING_TIMEOUT)
            .bearer_auth(remote_control_token)
            .json(&request)
            .send()
            .await
            .map_err(super::auth::request_error)?;
        let headers = response.farai_headers().copy_request_id_headers();
        let ids = headers.request_id_summary();
        let status = response.status();
        let retry_at = retry_after_with_jitter(response.headers(), OffsetDateTime::now_utc());
        let body = response.bytes().await.map_err(|err| {
            if matches!(err, farai_http_client::HttpError::Policy(_))
                && !(retry_at.is_some() && matches!(status.as_u16(), 429 | 503))
            {
                return super::auth::request_error(err);
            }
            pairing_response_error(
                format!(
                    "failed to read remote control pairing response from `{}`: {err}",
                    self.remote_control_target.pair_url
                ),
                status,
                retry_at,
                ErrorKind::Other,
            )
        })?;
        let body_preview = preview_remote_control_response_body(&body);
        if !status.is_success() {
            let error_kind = match status.as_u16() {
                401 | 403 => ErrorKind::PermissionDenied,
                404 => ErrorKind::NotFound,
                _ => ErrorKind::Other,
            };
            return Err(pairing_response_error(
                format!(
                    "remote control pairing failed at `{}`: HTTP {status}, request IDs: {ids}, body: {body_preview}",
                    self.remote_control_target.pair_url,
                ),
                status,
                retry_at,
                error_kind,
            ));
        }

        let pairing = serde_json::from_slice::<StartRemoteControlPairingResponse>(&body).map_err(
            |err| {
                io::Error::other(format!(
                    "failed to parse remote control pairing response from `{}`: HTTP {status}, request IDs: {ids}, body: {body_preview}, decode error: {err}",
                    self.remote_control_target.pair_url,
                ))
            },
        )?;
        let StartRemoteControlPairingResponse {
            pairing_code,
            manual_pairing_code,
            server_id,
            environment_id,
            expires_at,
        } = pairing;
        if server_id != self.server_id || environment_id != self.environment_id {
            return Err(io::Error::other(format!(
                "remote control pairing returned mismatched enrollment: expected server_id={}, environment_id={}; got server_id={}, environment_id={}",
                self.server_id, self.environment_id, server_id, environment_id
            )));
        }
        let expires_at = OffsetDateTime::parse(&expires_at, &Rfc3339)
            .map_err(|err| {
                io::Error::new(
                    ErrorKind::InvalidData,
                    format!(
                        "failed to parse remote control pairing response from `{}`: HTTP {status}, request IDs: {ids}, body: {body_preview}, expires_at parse error: {err}",
                        self.remote_control_target.pair_url,
                    ),
                )
            })?
            .unix_timestamp();

        Ok(RemoteControlPairingStartResponse {
            pairing_code,
            manual_pairing_code,
            environment_id,
            expires_at,
        })
    }

    pub(super) async fn pairing_status(
        &self,
        http_client_factory: &HttpClientFactory,
        request: RemoteControlPairingStatusRequest,
    ) -> io::Result<RemoteControlPairingStatusResponse> {
        if self.server_token_refresh_requirement()
            == RemoteControlServerTokenRefreshRequirement::Required
        {
            return Err(pairing_unavailable_error());
        }
        let remote_control_token = self
            .remote_control_token
            .as_deref()
            .ok_or_else(pairing_unavailable_error)?;

        let response = request_client(
            http_client_factory,
            &self.remote_control_target.pair_status_url,
        )
        .await?
        .post(&self.remote_control_target.pair_status_url)
        .timeout(REMOTE_CONTROL_PAIRING_TIMEOUT)
        .bearer_auth(remote_control_token)
        .json(&request)
        .send()
        .await
        .map_err(super::auth::request_error)?;
        let headers = response.farai_headers().copy_request_id_headers();
        let ids = headers.request_id_summary();
        let status = response.status();
        let retry_at = retry_after_with_jitter(response.headers(), OffsetDateTime::now_utc());
        let body = response.bytes().await.map_err(|err| {
            if matches!(err, farai_http_client::HttpError::Policy(_))
                && !(retry_at.is_some() && matches!(status.as_u16(), 429 | 503))
            {
                return super::auth::request_error(err);
            }
            pairing_response_error(
                format!(
                    "failed to read remote control pairing status response from `{}`: {err}",
                    self.remote_control_target.pair_status_url
                ),
                status,
                retry_at,
                ErrorKind::Other,
            )
        })?;
        let body_preview = preview_remote_control_response_body(&body);
        if !status.is_success() {
            let error_kind = match status.as_u16() {
                401 | 403 => ErrorKind::PermissionDenied,
                404 | 410 => ErrorKind::InvalidInput,
                _ => ErrorKind::Other,
            };
            return Err(pairing_response_error(
                format!(
                    "remote control pairing status failed at `{}`: HTTP {status}, request IDs: {ids}, body: {body_preview}",
                    self.remote_control_target.pair_status_url,
                ),
                status,
                retry_at,
                error_kind,
            ));
        }

        let response = serde_json::from_slice::<BackendRemoteControlPairingStatusResponse>(&body)
            .map_err(|err| {
                io::Error::other(format!(
                    "failed to parse remote control pairing status response from `{}`: HTTP {status}, request IDs: {ids}, body: {body_preview}, decode error: {err}",
                    self.remote_control_target.pair_status_url,
                ))
            })?;
        Ok(RemoteControlPairingStatusResponse {
            claimed: response.claimed,
        })
    }

    pub(super) fn server_token_refresh_requirement(
        &self,
    ) -> RemoteControlServerTokenRefreshRequirement {
        self.server_token_refresh_requirement_at(OffsetDateTime::now_utc())
    }

    pub(super) fn should_refresh_server_token(&self) -> bool {
        self.server_token_refresh_requirement()
            != RemoteControlServerTokenRefreshRequirement::NotNeeded
    }

    pub(super) fn server_token_refresh_requirement_at(
        &self,
        now: OffsetDateTime,
    ) -> RemoteControlServerTokenRefreshRequirement {
        let Some(expires_at) = self.remote_control_token.as_ref().and(self.expires_at) else {
            return RemoteControlServerTokenRefreshRequirement::Required;
        };
        if expires_at <= now {
            return RemoteControlServerTokenRefreshRequirement::Required;
        }
        if expires_at > now + time::Duration::seconds(REMOTE_CONTROL_SERVER_TOKEN_REFRESH_SKEW_SECS)
            || self
                .next_refresh_at
                .is_some_and(|next_refresh_at| next_refresh_at > now)
        {
            return RemoteControlServerTokenRefreshRequirement::NotNeeded;
        }
        RemoteControlServerTokenRefreshRequirement::Proactive
    }

    pub(super) fn clear_server_token(&mut self) {
        self.remote_control_token = None;
        self.expires_at = None;
    }
}

fn pairing_response_error(
    message: String,
    status: StatusCode,
    retry_at: Option<OffsetDateTime>,
    fallback_kind: ErrorKind,
) -> io::Error {
    if matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
    ) {
        RemoteControlServerRequestError::io_error(
            message,
            Some(status),
            retry_at,
            /*timed_out*/ false,
        )
    } else {
        io::Error::new(fallback_kind, message)
    }
}

pub(super) async fn load_persisted_remote_control_enrollment(
    state_db: Option<&StateRuntime>,
    remote_control_target: &RemoteControlTarget,
    account_id: &str,
    app_server_client_name: Option<&str>,
) -> io::Result<Option<RemoteControlEnrollment>> {
    let Some(state_db) = state_db else {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            format!(
                "remote control enrollment cache unavailable because sqlite state db is disabled: websocket_url={}, account_id={}, app_server_client_name={:?}",
                remote_control_target.websocket_url, account_id, app_server_client_name
            ),
        ));
    };
    let enrollment = match state_db
        .get_remote_control_enrollment(
            &remote_control_target.websocket_url,
            account_id,
            app_server_client_name,
        )
        .await
    {
        Ok(enrollment) => enrollment,
        Err(err) => {
            warn!(
                "failed to load persisted remote control enrollment: websocket_url={}, account_id={}, app_server_client_name={:?}, err={err}",
                remote_control_target.websocket_url, account_id, app_server_client_name
            );
            return Err(io::Error::other(err));
        }
    };

    match enrollment {
        Some(enrollment) => {
            info!(
                "reusing persisted remote control enrollment: websocket_url={}, account_id={}, app_server_client_name={:?}, server_id={}, environment_id={}",
                remote_control_target.websocket_url,
                account_id,
                app_server_client_name,
                enrollment.server_id,
                enrollment.environment_id
            );
            Ok(Some(RemoteControlEnrollment {
                remote_control_target: remote_control_target.clone(),
                account_id: enrollment.account_id,
                environment_id: enrollment.environment_id,
                server_id: enrollment.server_id,
                server_name: enrollment.server_name,
                remote_control_token: None,
                expires_at: None,
                next_refresh_at: None,
            }))
        }
        None => {
            info!(
                "no persisted remote control enrollment found: websocket_url={}, account_id={}, app_server_client_name={:?}",
                remote_control_target.websocket_url, account_id, app_server_client_name
            );
            Ok(None)
        }
    }
}

pub(super) async fn update_persisted_remote_control_enrollment(
    state_db: Option<&StateRuntime>,
    remote_control_target: &RemoteControlTarget,
    account_id: &str,
    app_server_client_name: Option<&str>,
    enrollment: Option<&RemoteControlEnrollment>,
    remote_control_enabled: Option<bool>,
) -> io::Result<()> {
    let Some(state_db) = state_db else {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            format!(
                "remote control enrollment persistence unavailable because sqlite state db is disabled: websocket_url={}, account_id={}, app_server_client_name={:?}, has_enrollment={}",
                remote_control_target.websocket_url,
                account_id,
                app_server_client_name,
                enrollment.is_some()
            ),
        ));
    };
    if let &Some(enrollment) = &enrollment
        && enrollment.account_id != account_id
    {
        return Err(io::Error::other(format!(
            "enrollment account_id does not match expected account_id `{account_id}`"
        )));
    }

    if let Some(enrollment) = enrollment {
        state_db
            .upsert_remote_control_enrollment(&RemoteControlEnrollmentRecord {
                websocket_url: remote_control_target.websocket_url.clone(),
                account_id: account_id.to_string(),
                app_server_client_name: app_server_client_name.map(str::to_string),
                server_id: enrollment.server_id.clone(),
                environment_id: enrollment.environment_id.clone(),
                server_name: enrollment.server_name.clone(),
                remote_control_enabled,
            })
            .await
            .map_err(io::Error::other)?;
        info!(
            "persisted remote control enrollment: websocket_url={}, account_id={}, app_server_client_name={:?}, server_id={}, environment_id={}",
            remote_control_target.websocket_url,
            account_id,
            app_server_client_name,
            enrollment.server_id,
            enrollment.environment_id
        );
        Ok(())
    } else {
        let rows_affected = state_db
            .delete_remote_control_enrollment(
                &remote_control_target.websocket_url,
                account_id,
                app_server_client_name,
            )
            .await
            .map_err(io::Error::other)?;
        info!(
            "cleared persisted remote control enrollment: websocket_url={}, account_id={}, app_server_client_name={:?}, rows_affected={rows_affected}",
            remote_control_target.websocket_url, account_id, app_server_client_name
        );
        Ok(())
    }
}

pub(crate) fn preview_remote_control_response_body(body: &[u8]) -> String {
    let body = String::from_utf8_lossy(body);
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "<empty>".to_string();
    }
    let redacted = redact_remote_control_response_body(trimmed);
    if redacted.len() <= REMOTE_CONTROL_RESPONSE_BODY_MAX_BYTES {
        return redacted;
    }

    let mut cut = REMOTE_CONTROL_RESPONSE_BODY_MAX_BYTES;
    while !redacted.is_char_boundary(cut) {
        cut = cut.saturating_sub(1);
    }
    let mut truncated = redacted[..cut].to_string();
    truncated.push_str("...");
    truncated
}

fn redact_remote_control_response_body(body: &str) -> String {
    let Ok(mut body_json) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.to_string();
    };
    let Some(body_object) = body_json.as_object_mut() else {
        return body.to_string();
    };
    for sensitive_field in [
        "remote_control_token",
        "pairing_code",
        "manual_pairing_code",
    ] {
        if let Some(value) = body_object.get_mut(sensitive_field) {
            *value = serde_json::Value::String("<redacted>".to_string());
        }
    }
    body_json.to_string()
}

