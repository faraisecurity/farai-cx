use crate::outgoing_message::ConnectionId;
use crate::outgoing_message::OutgoingError;
use crate::outgoing_message::OutgoingMessage;
use crate::outgoing_message::QueuedOutgoingMessage;
use farai_app_server_protocol::JSONRPCErrorError;
use farai_app_server_protocol::JSONRPCMessage;
use farai_app_server_protocol::RequestId;
use farai_utils_absolute_path::AbsolutePathBuf;
use farai_utils_home_dir::find_codex_home;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::error;
use tracing::warn;

/// Size of the bounded channels used to communicate between tasks. The value
/// is a balance between throughput and memory usage - 128 messages should be
/// plenty for an interactive CLI.
pub const CHANNEL_CAPACITY: usize = 128;

#[cfg(feature = "remote-control")]
mod remote_control;
mod stdio;
mod unix_socket;
#[cfg(test)]
mod unix_socket_tests;
mod websocket;

/// Internal marker used by the daemon to disable remote control without requiring a new CLI flag.
pub const REMOTE_CONTROL_DISABLED_ENV_VAR: &str =
    "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED";
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlDisabledByRequirements;
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlEnableError;
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlHandle;
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlPolicy;
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlStartConfig;
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlStartupMode;
#[cfg(feature = "remote-control")]
pub use remote_control::RemoteControlUnavailable;
#[cfg(feature = "remote-control")]
pub use remote_control::start_remote_control;
#[cfg(feature = "remote-control")]
pub use remote_control::take_remote_control_disabled_env;
pub use stdio::start_stdio_connection;
pub use unix_socket::AppServerStartupLock;
pub use unix_socket::DaemonShutdownAccess;
pub use unix_socket::DaemonSocketFileGuard;
pub use unix_socket::acquire_app_server_startup_lock;
pub use unix_socket::bind_private_daemon_socket;
pub use unix_socket::start_control_socket_acceptor;
pub use unix_socket::verified_local_daemon_socket;
pub use websocket::start_websocket_acceptor;

const INTERNAL_ERROR_CODE: i64 = -32603;
const OVERLOADED_ERROR_CODE: i64 = -32001;

const DAEMON_RECOVERY_FILE_NAME: &str = "loaded-threads.json";

pub fn daemon_recovery_file_path(farai_home: &Path) -> PathBuf {
    farai_home
        .join("app-server-daemon")
        .join(DAEMON_RECOVERY_FILE_NAME)
}

pub use farai_app_server_remote_client::app_server_control_socket_path;
pub use farai_app_server_remote_client::app_server_startup_lock_path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppServerTransport {
    Stdio,
    UnixSocket { socket_path: AbsolutePathBuf },
    WebSocket { bind_address: SocketAddr },
    Off,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum AppServerTransportParseError {
    UnsupportedListenUrl(String),
    InvalidUnixSocketPath { listen_url: String, message: String },
    InvalidWebSocketListenUrl(String),
}

impl std::fmt::Display for AppServerTransportParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppServerTransportParseError::UnsupportedListenUrl(listen_url) => write!(
                f,
                "unsupported --listen URL `{listen_url}`; expected `stdio://`, `unix://`, `unix://PATH`, `ws://IP:PORT`, or `off`"
            ),
            AppServerTransportParseError::InvalidUnixSocketPath {
                listen_url,
                message,
            } => write!(
                f,
                "invalid unix socket --listen URL `{listen_url}`; failed to resolve socket path: {message}"
            ),
            AppServerTransportParseError::InvalidWebSocketListenUrl(listen_url) => write!(
                f,
                "invalid websocket --listen URL `{listen_url}`; expected `ws://IP:PORT`"
            ),
        }
    }
}

impl std::error::Error for AppServerTransportParseError {}

impl AppServerTransport {
    pub const DEFAULT_LISTEN_URL: &'static str = "stdio://";

    pub fn from_listen_url(listen_url: &str) -> Result<Self, AppServerTransportParseError> {
        if listen_url == Self::DEFAULT_LISTEN_URL {
            return Ok(Self::Stdio);
        }

        if let Some(raw_socket_path) = listen_url.strip_prefix("unix://") {
            let socket_path = if raw_socket_path.is_empty() {
                let farai_home = find_codex_home().map_err(|err| {
                    AppServerTransportParseError::InvalidUnixSocketPath {
                        listen_url: listen_url.to_string(),
                        message: format!("failed to resolve FARAI_HOME: {err}"),
                    }
                })?;
                app_server_control_socket_path(&farai_home).map_err(|err| {
                    AppServerTransportParseError::InvalidUnixSocketPath {
                        listen_url: listen_url.to_string(),
                        message: err.to_string(),
                    }
                })?
            } else {
                AbsolutePathBuf::relative_to_current_dir(raw_socket_path).map_err(|err| {
                    AppServerTransportParseError::InvalidUnixSocketPath {
                        listen_url: listen_url.to_string(),
                        message: err.to_string(),
                    }
                })?
            };
            return Ok(Self::UnixSocket { socket_path });
        }

        if listen_url == "off" {
            return Ok(Self::Off);
        }

        if let Some(socket_addr) = listen_url.strip_prefix("ws://") {
            let bind_address = socket_addr.parse::<SocketAddr>().map_err(|_| {
                AppServerTransportParseError::InvalidWebSocketListenUrl(listen_url.to_string())
            })?;
            return Ok(Self::WebSocket { bind_address });
        }

        Err(AppServerTransportParseError::UnsupportedListenUrl(
            listen_url.to_string(),
        ))
    }
}

impl FromStr for AppServerTransport {
    type Err = AppServerTransportParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_listen_url(s)
    }
}

#[derive(Debug)]
pub enum TransportEvent {
    /// Accepted on the managed local control socket, outside JSON-RPC.
    DaemonShutdown,
    ConnectionOpened {
        connection_id: ConnectionId,
        origin: ConnectionOrigin,
        auth: Option<crate::ConnectionAuth>,
        writer: mpsc::Sender<QueuedOutgoingMessage>,
        disconnect_sender: Option<CancellationToken>,
    },
    ConnectionClosed {
        connection_id: ConnectionId,
    },
    IncomingMessage {
        connection_id: ConnectionId,
        message: JSONRPCMessage,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionOrigin {
    Stdio,
    InProcess,
    WebSocket,
    RemoteControl,
}

static CONNECTION_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn next_connection_id() -> ConnectionId {
    ConnectionId(CONNECTION_ID_COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn parse_incoming_message(payload: &str) -> Option<JSONRPCMessage> {
    serde_json::from_str(payload)
        .inspect_err(|err| error!("Failed to deserialize JSONRPCMessage: {err}"))
        .ok()
}

async fn enqueue_incoming_message(
    transport_event_tx: &mpsc::Sender<TransportEvent>,
    writer: &mpsc::Sender<QueuedOutgoingMessage>,
    connection_id: ConnectionId,
    message: JSONRPCMessage,
) -> bool {
    let event = TransportEvent::IncomingMessage {
        connection_id,
        message,
    };
    match transport_event_tx.try_send(event) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Closed(_)) => false,
        Err(mpsc::error::TrySendError::Full(TransportEvent::IncomingMessage {
            connection_id,
            message: JSONRPCMessage::Request(request),
        })) => {
            let overload_error = OutgoingMessage::Error(OutgoingError {
                id: request.id,
                error: JSONRPCErrorError {
                    code: OVERLOADED_ERROR_CODE,
                    message: "Server overloaded; retry later.".to_string(),
                    data: None,
                },
            });
            match writer.try_send(QueuedOutgoingMessage::new(overload_error)) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Closed(_)) => false,
                Err(mpsc::error::TrySendError::Full(_overload_error)) => {
                    warn!(
                        "dropping overload response for connection {:?}: outbound queue is full",
                        connection_id
                    );
                    true
                }
            }
        }
        Err(mpsc::error::TrySendError::Full(event)) => transport_event_tx.send(event).await.is_ok(),
    }
}

fn serialize_outgoing_message(outgoing_message: OutgoingMessage) -> Option<String> {
    match serde_json::to_string(&outgoing_message) {
        Ok(json) => Some(json),
        Err(err) => {
            error!("Failed to serialize JSONRPCMessage: {err}");
            let OutgoingMessage::Response(response) = outgoing_message else {
                return None;
            };
            serde_json::to_string(&response_serialization_error(response.id, err))
                .inspect_err(|err| error!("Failed to serialize JSONRPC error: {err}"))
                .ok()
        }
    }
}

fn response_serialization_error(
    request_id: RequestId,
    err: impl std::fmt::Display,
) -> OutgoingMessage {
    OutgoingMessage::Error(OutgoingError {
        id: request_id,
        error: JSONRPCErrorError {
            code: INTERNAL_ERROR_CODE,
            message: format!("failed to serialize response: {err}"),
            data: None,
        },
    })
}

