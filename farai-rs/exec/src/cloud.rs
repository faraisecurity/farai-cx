//! Cloud target resolution: when no explicit `--remote` is given, attach to
//! a platform cloud session (ADR 0009). Public builds default to this; in
//! local-harness builds `--session` opts in explicitly.

use farai_app_server_client::RemoteAppServerEndpoint;
use farai_platform_client::client::PlatformClient;
use farai_platform_client::cloud::resolve_cloud_session;

/// A cloud session target plus the platform client needed to inspect it.
pub struct CloudExecTarget {
    pub endpoint: RemoteAppServerEndpoint,
    pub session_id: String,
    pub client: PlatformClient,
}

pub async fn cloud_session_target(session: Option<String>) -> anyhow::Result<CloudExecTarget> {
    let resolved = resolve_cloud_session(
        &farai_platform_client::credential_store::platform_credential_store()?,
        session.as_deref(),
    )
    .await?;
    Ok(CloudExecTarget {
        endpoint: RemoteAppServerEndpoint::WebSocket {
            websocket_url: resolved.endpoint.websocket_url,
            auth_token: Some(resolved.endpoint.access_token),
            wake_on_connect: true,
        },
        session_id: resolved.endpoint.session_id,
        client: resolved.client,
    })
}
