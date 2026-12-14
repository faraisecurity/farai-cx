//! Cloud target resolution: when no explicit `--remote` is given, attach to
//! a platform cloud session (ADR 0009). Public builds default to this; in
//! local-harness builds `--session` opts in explicitly.

use farai_app_server_client::RemoteAppServerEndpoint;
use farai_keyring_store::DefaultKeyringStore;
use farai_platform_client::cloud::resolve_cloud_session_endpoint;

pub async fn cloud_session_endpoint(
    session: Option<String>,
) -> anyhow::Result<RemoteAppServerEndpoint> {
    let resolved = resolve_cloud_session_endpoint(&DefaultKeyringStore, session.as_deref()).await?;
    Ok(RemoteAppServerEndpoint::WebSocket {
        websocket_url: resolved.websocket_url,
        auth_token: Some(resolved.access_token),
        wake_on_connect: true,
    })
}
