// Release builds exceed rustc's default query depth when laying out the async
// MessageProcessor::handle_initialized_client_request future.
#![recursion_limit = "256"]

//! Shared in-process app-server client facade for CLI surfaces.
//!
//! This crate wraps [`farai_app_server::in_process`] behind a single async API
//! used by surfaces like TUI and exec. It centralizes:
//!
//! - Runtime startup and initialize-capabilities handshake.
//! - Typed caller-provided startup identity (`SessionSource` + client name).
//! - Typed and raw request/notification dispatch.
//! - Server request resolution and rejection.
//! - Ordered, lossless event consumption that cannot block request processing.
//! - Bounded graceful shutdown with abort fallback.
//!
//! The facade interposes a worker task between the caller and the underlying
//! [`InProcessClientHandle`](farai_app_server::in_process::InProcessClientHandle),
//! bridging async `mpsc` channels on both sides. Commands and the underlying
//! runtime remain bounded; the local consumer event queue is unbounded so
//! unread notifications cannot prevent request responses from being delivered.

mod cloud;
#[cfg(feature = "in-process")]
pub mod cloud_backend;
pub use farai_cloud_client::EnvironmentSelection;
pub use farai_cloud_client::ProjectEnvironment;
pub use farai_cloud_client::SavedEnvironment;
mod path;
use farai_app_server_remote_client as remote;
mod remote_addr;
pub mod session_environments;
pub use cloud::CLOUD_RECOVERY_NETWORK_BLOCKED;
pub use cloud::CloudClient;
pub use cloud::CloudCommand;
pub use cloud::CloudOperation;
pub use cloud::CloudRecoveryRelease;
pub use cloud::CloudRecoverySignInChanged;
pub use cloud::CloudRequestHandle;
pub use cloud::CloudUserMessageReceipt;
pub use cloud::PreparedResumeEnded;
mod server_request;
pub use server_request::AppServerReplyHandle;

use std::io::Error as IoError;
#[cfg(feature = "in-process")]
use std::io::ErrorKind;
use std::io::Result as IoResult;
#[cfg(feature = "in-process")]
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "in-process")]
pub use farai_app_server::in_process::DEFAULT_IN_PROCESS_CHANNEL_CAPACITY;
#[cfg(feature = "in-process")]
pub use farai_app_server::in_process::EmbeddedNetworkPolicy;
#[cfg(feature = "in-process")]
pub use farai_app_server::in_process::InProcessServerEvent;
#[cfg(feature = "in-process")]
use farai_app_server::in_process::InProcessStartArgs;
#[cfg(feature = "in-process")]
use farai_app_server::in_process::LogDbLayer;
#[cfg(feature = "in-process")]
pub use farai_app_server::in_process::StateDbHandle;
#[cfg(feature = "in-process")]
pub use farai_app_server::in_process::ThreadPermissions;
#[cfg(feature = "in-process")]
use farai_app_server::in_process::ThreadPermissionsReader;
#[cfg(feature = "in-process")]
pub use farai_app_server::verified_local_daemon_socket;
#[cfg(feature = "in-process")]
use farai_app_server_protocol::ClientInfo;
use farai_app_server_protocol::ClientNotification;
use farai_app_server_protocol::ClientRequest;
#[cfg(feature = "in-process")]
use farai_app_server_protocol::ConfigWarningNotification;
#[cfg(feature = "in-process")]
use farai_app_server_protocol::InitializeCapabilities;
#[cfg(feature = "in-process")]
use farai_app_server_protocol::InitializeParams;
use farai_app_server_protocol::JSONRPCErrorError;
use farai_app_server_protocol::RequestId;
use farai_app_server_protocol::Result as JsonRpcResult;
#[cfg(feature = "in-process")]
use farai_app_server_protocol::ServerRequest;
use farai_app_server_protocol::ThreadSource;
pub use farai_app_server_remote_client::DEFAULT_REMOTE_CHANNEL_CAPACITY;
pub use farai_app_server_remote_client::app_server_control_socket_path;
#[cfg(feature = "in-process")]
use farai_arg0::Arg0DispatchPaths;
#[cfg(feature = "in-process")]
use farai_config::CloudConfigBundleLoader;
#[cfg(feature = "in-process")]
use farai_config::LoaderOverrides;
#[cfg(feature = "in-process")]
use farai_config::NoopThreadConfigLoader;
#[cfg(feature = "in-process")]
use farai_core::config::Config;
#[cfg(feature = "in-process")]
pub use farai_core::otel_init::build_provider as build_otel_provider;
#[cfg(feature = "in-process")]
pub use farai_exec_server::EnvironmentManager;
#[cfg(feature = "in-process")]
pub use farai_exec_server::ExecServerRuntimeOptions;
#[cfg(feature = "in-process")]
use farai_features::Feature;
#[cfg(feature = "in-process")]
use farai_protocol::ThreadId;
#[cfg(feature = "in-process")]
use farai_protocol::protocol::SessionSource;
use farai_utils_absolute_path::AbsolutePathBuf;
use serde::de::DeserializeOwned;
#[cfg(feature = "in-process")]
use tokio::sync::mpsc;
#[cfg(feature = "in-process")]
use tokio::sync::oneshot;
#[cfg(feature = "in-process")]
use tokio::time::timeout;
#[cfg(feature = "in-process")]
use toml::Value as TomlValue;
#[cfg(feature = "in-process")]
use tracing::warn;

pub use crate::path::AppServerPath;
pub use crate::remote::RemoteAppServerClient;
pub use crate::remote::RemoteAppServerConnectArgs;
pub use crate::remote::RemoteAppServerEndpoint;
pub use crate::remote_addr::resolve_remote_addr;
pub use crate::remote_addr::resolve_remote_endpoint;

/// Transitional access to core-only embedded app-server types.
///
/// New TUI behavior should prefer the app-server protocol methods. This
/// module exists so clients can remove a direct `farai-core` dependency
/// while legacy startup/config paths are migrated to RPCs.
#[cfg(feature = "in-process")]
pub mod legacy_core {
    pub mod config {
        pub use farai_core::config::ConfigCoreExt;
        pub use farai_core_config::*;

        pub mod edit {
            pub use farai_core_config::edit::*;
        }
    }

    pub mod statsig {
        pub use farai_core::statsig::*;
    }
}

#[cfg(not(feature = "in-process"))]
/// Client-side embedded-network policy placeholder for remote-only builds.
///
/// Remote servers own and enforce their network policy; the lightweight client only
/// needs the same type at shared startup call sites.
#[derive(Clone, Default)]
pub struct EmbeddedNetworkPolicy;

#[cfg(not(feature = "in-process"))]
impl EmbeddedNetworkPolicy {
    pub async fn load(_overrides: &farai_config::LoaderOverrides) -> Self {
        Self
    }

    pub fn bind(
        &self,
        factory: farai_http_client::HttpClientFactory,
    ) -> farai_http_client::HttpClientFactory {
        factory
    }

    pub fn activate(&self, _config: &mut farai_core_config::Config) {}

    pub fn bind_config(&self, _config: &mut farai_core_config::Config) {}

    pub fn bind_bootstrap_auth(
        &self,
        auth: farai_config::auth_config::AuthConfig,
    ) -> farai_config::auth_config::AuthConfig {
        auth
    }
}

#[cfg(not(feature = "in-process"))]
pub fn build_otel_provider(
    _config: &farai_core_config::Config,
    _service_version: &str,
    _service_name_override: Option<&str>,
    _default_analytics_enabled: bool,
) -> Result<Option<farai_otel::OtelProvider>, Box<dyn std::error::Error>> {
    Ok(None)
}

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
// Covers the embedded drain, its analytics flush, and final task join.
#[cfg(feature = "in-process")]
const IN_PROCESS_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(45);

pub use farai_app_server_remote_client::AppServerEvent;
pub use farai_app_server_remote_client::RequestResult;
pub use farai_app_server_remote_client::TypedRequestError;
use farai_app_server_remote_client::decode_typed_response;

#[cfg(feature = "in-process")]
#[derive(Clone)]
pub struct InProcessClientStartArgs {
    /// This client collects fresh human decisions for managed command checkpoints.
    pub required_human_approval: bool,
    /// Resolved argv0 dispatch paths used by command execution internals.
    pub arg0_paths: Arg0DispatchPaths,
    /// Shared config used to initialize app-server runtime.
    pub config: Arc<Config>,
    /// CLI config overrides that are already parsed into TOML values.
    pub cli_overrides: Vec<(String, TomlValue)>,
    /// Loader override knobs used by config API paths.
    pub loader_overrides: LoaderOverrides,
    /// Whether config API paths should reject unknown config fields.
    pub strict_config: bool,
    /// Preloaded cloud config bundle provider.
    pub cloud_config_bundle: CloudConfigBundleLoader,
    /// Policy shared with transports created by the embedder before startup.
    pub embedded_network_policy: EmbeddedNetworkPolicy,
    /// Feedback sink used by app-server/core telemetry and logs.
    /// SQLite tracing layer used to flush recently emitted logs before feedback upload.
    pub log_db: Option<LogDbLayer>,
    /// Process-wide SQLite state handle shared with the embedded app-server.
    pub state_db: Option<StateDbHandle>,
    /// Environment manager used by core execution and filesystem operations.
    pub environment_manager: Arc<EnvironmentManager>,
    /// Startup warnings emitted after initialize succeeds.
    pub config_warnings: Vec<ConfigWarningNotification>,
    /// Session source recorded in app-server thread metadata.
    pub session_source: SessionSource,
    /// Whether auth loading should honor the `CODEX_API_KEY` environment variable.
    pub enable_codex_api_key_env: bool,
    /// Client name reported during initialize.
    pub client_name: String,
    /// Client version reported during initialize.
    pub client_version: String,
    /// Whether experimental APIs are requested at initialize time.
    pub experimental_api: bool,
    /// Whether MCP servers may send `openai/form` elicitation requests.
    pub mcp_server_openai_form_elicitation: bool,
    /// Notification methods this client opts out of receiving.
    pub opt_out_notification_methods: Vec<String>,
    /// Queue capacity for command and embedded-runtime channels (clamped to at least 1).
    pub channel_capacity: usize,
}

#[cfg(feature = "in-process")]
impl InProcessClientStartArgs {
    /// Builds initialize params from caller-provided metadata.
    pub fn initialize_params(&self) -> InitializeParams {
        let capabilities = InitializeCapabilities {
            required_human_approval: self.required_human_approval,
            explicit_gateway_oauth: false,
            experimental_api: self.experimental_api,
            request_attestation: false,
            extensions: None,
            opt_out_notification_methods: if self.opt_out_notification_methods.is_empty() {
                None
            } else {
                Some(self.opt_out_notification_methods.clone())
            },
            mcp_server_openai_form_elicitation: self.mcp_server_openai_form_elicitation,
        };

        InitializeParams {
            client_info: ClientInfo {
                name: self.client_name.clone(),
                title: None,
                version: self.client_version.clone(),
            },
            capabilities: Some(capabilities),
        }
    }

    fn into_runtime_start_args(self) -> InProcessStartArgs {
        let initialize = self.initialize_params();
        InProcessStartArgs {
            arg0_paths: self.arg0_paths,
            config: self.config,
            cli_overrides: self.cli_overrides,
            loader_overrides: self.loader_overrides,
            strict_config: self.strict_config,
            cloud_config_bundle: self.cloud_config_bundle,
            embedded_network_policy: self.embedded_network_policy,
            thread_config_loader: Arc::new(NoopThreadConfigLoader),
            log_db: self.log_db,
            state_db: self.state_db,
            environment_manager: self.environment_manager,
            config_warnings: self.config_warnings,
            session_source: self.session_source,
            enable_codex_api_key_env: self.enable_codex_api_key_env,
            initialize,
            channel_capacity: self.channel_capacity,
        }
    }
}

/// Internal command sent from public facade methods to the worker task.
///
/// Each variant carries a oneshot sender so the caller can `await` the
/// result without holding a mutable reference to the client.
#[cfg(feature = "in-process")]
enum ClientCommand {
    Request {
        request: Box<ClientRequest>,
        response_tx: oneshot::Sender<IoResult<RequestResult>>,
    },
    Notify {
        notification: ClientNotification,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    ResolveServerRequest {
        request_id: RequestId,
        result: JsonRpcResult,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    RejectServerRequest {
        request_id: RequestId,
        error: JSONRPCErrorError,
        response_tx: oneshot::Sender<IoResult<()>>,
    },
    Shutdown {
        response_tx: oneshot::Sender<IoResult<()>>,
    },
}

/// Async facade over the in-process app-server runtime.
///
/// This type owns a worker task that bridges between:
/// - caller-facing async `mpsc` channels used by TUI/exec
/// - [`farai_app_server::in_process::InProcessClientHandle`], which speaks to
///   the embedded `MessageProcessor`
///
/// The facade intentionally preserves the server's request/notification/event
/// model instead of exposing direct core runtime handles. That keeps in-process
/// callers aligned with app-server behavior while still avoiding a process
/// boundary.
#[cfg(feature = "in-process")]
pub struct InProcessAppServerClient {
    command_tx: mpsc::Sender<ClientCommand>,
    thread_permissions_reader: ThreadPermissionsReader,
    event_rx: mpsc::UnboundedReceiver<InProcessServerEvent>,
    worker_handle: tokio::task::JoinHandle<()>,
}

#[cfg(feature = "in-process")]
#[derive(Clone)]
pub struct InProcessAppServerRequestHandle {
    command_tx: mpsc::Sender<ClientCommand>,
}

#[derive(Clone)]
pub enum AppServerRequestHandle {
    Cloud(CloudRequestHandle),
    #[cfg(feature = "in-process")]
    InProcess(InProcessAppServerRequestHandle),
    Remote(crate::remote::RemoteAppServerRequestHandle),
}

impl AppServerRequestHandle {
    /// Operating system reported by the app-server that serves these requests.
    pub fn platform_os(&self) -> Option<&str> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => Some(std::env::consts::OS),
            Self::Remote(client) => client.platform_os.as_deref(),
            Self::Cloud(_) => None,
        }
    }

    pub fn is_in_process(&self) -> bool {
        #[cfg(feature = "in-process")]
        {
            matches!(self, Self::InProcess(_))
        }
        #[cfg(not(feature = "in-process"))]
        {
            false
        }
    }
}

pub enum AppServerClient {
    Cloud(CloudClient),
    #[cfg(feature = "in-process")]
    InProcess(InProcessAppServerClient),
    Remote(RemoteAppServerClient),
}

#[cfg(feature = "in-process")]
impl InProcessAppServerClient {
    /// Starts the in-process runtime and facade worker task.
    ///
    /// The returned client is ready for requests and ordered event consumption.
    /// Request queues remain bounded without blocking on unread notifications.
    pub async fn start(args: InProcessClientStartArgs) -> IoResult<Self> {
        let prefer_search_mcp = args.experimental_api
            && matches!(
                args.session_source,
                SessionSource::Cli | SessionSource::Exec
            )
            && args.config.features.enabled(Feature::PreferSearchMcp);
        let channel_capacity = args.channel_capacity.max(1);
        let mut handle =
            farai_app_server::in_process::start(args.into_runtime_start_args()).await?;
        let request_sender = handle.sender();
        let thread_permissions_reader = handle.thread_permissions_reader();
        let (command_tx, mut command_rx) = mpsc::channel::<ClientCommand>(channel_capacity);
        // e9996ec62a preserved transcript events by awaiting a bounded queue, but that can
        // deadlock a foreground request whose response is behind unread notifications.
        // Match the remote-client fix in 79ea57715636: only this local consumer queue is
        // unbounded; commands and the embedded runtime stay bounded and events remain ordered.
        let (event_tx, event_rx) = mpsc::unbounded_channel::<InProcessServerEvent>();

        let worker_handle = tokio::spawn(async move {
            let mut event_stream_enabled = true;
            loop {
                tokio::select! {
                    command = command_rx.recv() => {
                        match command {
                            Some(ClientCommand::Request { mut request, response_tx }) => {
                                if prefer_search_mcp {
                                    apply_search_preference(&mut request);
                                }
                                let request_sender = request_sender.clone();
                                // Request waits happen on a detached task so
                                // this loop can keep draining runtime events
                                // while the request is blocked on client input.
                                tokio::spawn(async move {
                                    // Dropping the UI's request must drop the detached runtime
                                    // future too: its drop guard cancels verification and search.
                                    let cancellable = matches!(*request,
                                        ClientRequest::UserVerificationStatus { .. }
                                        | ClientRequest::UserVerificationEnroll { .. }
                                        | ClientRequest::UserVerificationDelete { .. }
                                        | ClientRequest::UserVerificationVerify { .. }
                                        | ClientRequest::ThreadSearch { .. }
                                        | ClientRequest::ThreadSearchStream { .. });
                                    let mut response_tx = response_tx;
                                    tokio::select! {
                                        _ = response_tx.closed(), if cancellable => {}
                                        result = request_sender.request(*request) => {
                                            let _ = response_tx.send(result);
                                        }
                                    }
                                });
                            }
                            Some(ClientCommand::Notify {
                                notification,
                                response_tx,
                            }) => {
                                let result = request_sender.notify(notification);
                                let _ = response_tx.send(result);
                            }
                            Some(ClientCommand::ResolveServerRequest {
                                request_id,
                                result,
                                response_tx,
                            }) => {
                                let send_result =
                                    request_sender.respond_to_server_request(request_id, result);
                                let _ = response_tx.send(send_result);
                            }
                            Some(ClientCommand::RejectServerRequest {
                                request_id,
                                error,
                                response_tx,
                            }) => {
                                let send_result = request_sender.fail_server_request(request_id, error);
                                let _ = response_tx.send(send_result);
                            }
                            Some(ClientCommand::Shutdown { response_tx }) => {
                                let shutdown_result = handle.shutdown().await;
                                let _ = response_tx.send(shutdown_result);
                                break;
                            }
                            None => {
                                let _ = handle.shutdown().await;
                                break;
                            }
                        }
                    }
                    event = handle.next_event(), if event_stream_enabled => {
                        let Some(event) = event else {
                            break;
                        };
                        if let InProcessServerEvent::ServerRequest(request) = &event
                            && let ServerRequest::ChatgptAuthTokensRefresh { request_id, .. } =
                                request.as_ref()
                        {
                            let send_result = request_sender.fail_server_request(
                                request_id.clone(),
                                JSONRPCErrorError {
                                    code: -32000,
                                    message: "chatgpt auth token refresh is not supported for in-process app-server clients".to_string(),
                                    data: None,
                                },
                            );
                            if let Err(err) = send_result {
                                warn!(
                                    "failed to reject unsupported chatgpt auth token refresh request: {err}"
                                );
                            }
                            continue;
                        }

                        if event_tx.send(event).is_err() {
                            event_stream_enabled = false;
                        }
                    }
                }
            }
        });

        Ok(Self {
            command_tx,
            thread_permissions_reader,
            event_rx,
            worker_handle,
        })
    }

    pub fn request_handle(&self) -> InProcessAppServerRequestHandle {
        InProcessAppServerRequestHandle {
            command_tx: self.command_tx.clone(),
        }
    }

    /// Reads effective permissions for a thread loaded in this embedded server.
    pub async fn thread_permissions(&self, thread_id: ThreadId) -> IoResult<ThreadPermissions> {
        self.thread_permissions_reader.read(thread_id).await
    }

    /// Sends a typed client request and returns raw JSON-RPC result.
    ///
    /// Callers that expect a concrete response type should usually prefer
    /// [`request_typed`](Self::request_typed).
    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(ClientCommand::Request {
                request: Box::new(request),
                response_tx,
            })
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::BrokenPipe,
                    "in-process app-server worker channel is closed",
                )
            })?;
        response_rx.await.map_err(|_| {
            IoError::new(
                ErrorKind::BrokenPipe,
                "in-process app-server request channel is closed",
            )
        })?
    }

    /// Sends a typed client request and decodes the successful response body.
    ///
    /// This still deserializes from a JSON value produced by app-server's
    /// JSON-RPC result envelope. Because the caller chooses `T`, `Deserialize`
    /// failures indicate an internal request/response mismatch at the call site
    /// (or an in-process bug), not transport skew from an external client.
    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        let method = request.method_name();
        let response = self.request(request).await;
        decode_typed_response(method, response)
    }

    /// Sends a typed client notification.
    pub async fn notify(&self, notification: ClientNotification) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(ClientCommand::Notify {
                notification,
                response_tx,
            })
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::BrokenPipe,
                    "in-process app-server worker channel is closed",
                )
            })?;
        response_rx.await.map_err(|_| {
            IoError::new(
                ErrorKind::BrokenPipe,
                "in-process app-server notify channel is closed",
            )
        })?
    }

    /// Resolves a pending server request.
    ///
    /// This should only be called with request IDs obtained from the current
    /// client's event stream.
    pub async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        self.request_handle()
            .resolve_server_request(request_id, result)
            .await
    }

    /// Rejects a pending server request with JSON-RPC error payload.
    pub async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
        self.request_handle()
            .reject_server_request(request_id, error)
            .await
    }

    /// Returns the next in-process event, or `None` when worker exits.
    ///
    /// Events remain ordered and are retained while callers await requests.
    pub async fn next_event(&mut self) -> Option<InProcessServerEvent> {
        self.event_rx.recv().await
    }

    /// Shuts down worker and in-process runtime with bounded wait.
    ///
    /// If graceful shutdown exceeds timeout, the worker task is aborted to
    /// avoid leaking background tasks in embedding callers.
    pub async fn shutdown(self) -> IoResult<()> {
        let Self {
            command_tx,
            thread_permissions_reader: _,
            event_rx,
            worker_handle,
        } = self;
        let mut worker_handle = worker_handle;
        // Stop forwarding caller-facing events before asking the worker to shut down.
        drop(event_rx);
        let (response_tx, response_rx) = oneshot::channel();
        if command_tx
            .send(ClientCommand::Shutdown { response_tx })
            .await
            .is_ok()
            && let Ok(command_result) = timeout(IN_PROCESS_SHUTDOWN_TIMEOUT, response_rx).await
        {
            command_result.map_err(|_| {
                IoError::new(
                    ErrorKind::BrokenPipe,
                    "in-process app-server shutdown channel is closed",
                )
            })??;
        }

        if let Err(_elapsed) = timeout(IN_PROCESS_SHUTDOWN_TIMEOUT, &mut worker_handle).await {
            worker_handle.abort();
            let _ = worker_handle.await;
        }
        Ok(())
    }
}

#[cfg(feature = "in-process")]
impl InProcessAppServerRequestHandle {
    pub(crate) async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(ClientCommand::ResolveServerRequest {
                request_id,
                result,
                response_tx,
            })
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::BrokenPipe,
                    "in-process app-server worker channel is closed",
                )
            })?;
        response_rx.await.map_err(|_| {
            IoError::new(
                ErrorKind::BrokenPipe,
                "in-process app-server resolve channel is closed",
            )
        })?
    }

    /// Rejects a pending server request with JSON-RPC error payload.
    pub(crate) async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(ClientCommand::RejectServerRequest {
                request_id,
                error,
                response_tx,
            })
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::BrokenPipe,
                    "in-process app-server worker channel is closed",
                )
            })?;
        response_rx.await.map_err(|_| {
            IoError::new(
                ErrorKind::BrokenPipe,
                "in-process app-server reject channel is closed",
            )
        })?
    }

    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        let (response_tx, response_rx) = oneshot::channel();
        self.command_tx
            .send(ClientCommand::Request {
                request: Box::new(request),
                response_tx,
            })
            .await
            .map_err(|_| {
                IoError::new(
                    ErrorKind::BrokenPipe,
                    "in-process app-server worker channel is closed",
                )
            })?;
        response_rx.await.map_err(|_| {
            IoError::new(
                ErrorKind::BrokenPipe,
                "in-process app-server request channel is closed",
            )
        })?
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        let method = request.method_name();
        let response = self.request(request).await;
        decode_typed_response(method, response)
    }
}

impl AppServerRequestHandle {
    /// Lists linked skills and ChatGPT skill names for the selected Cloud account.
    /// A missing inventory means discovery failed but the account was reverified.
    pub async fn cloud_account_skills(
        &self,
    ) -> color_eyre::eyre::Result<Option<Vec<farai_core_plugin_common::remote::AccountSkill>>> {
        match self {
            Self::Cloud(handle) => handle.uploaded_skills().await,
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => {
                color_eyre::eyre::bail!(
                    "Account skill discovery requires the native Cloud transport."
                );
            }
            Self::Remote(_) => {
                color_eyre::eyre::bail!(
                    "Account skill discovery requires the native Cloud transport."
                );
            }
        }
    }

    /// Starts a native Cloud thread with a saved config or a default project checkout.
    pub async fn start_cloud_thread_with_environment(
        &self,
        request_id: RequestId,
        params: farai_app_server_protocol::ThreadStartParams,
        environment: farai_cloud_client::EnvironmentSelection,
    ) -> Result<farai_app_server_protocol::ThreadStartResponse, TypedRequestError> {
        let response = match self {
            Self::Cloud(handle) => {
                handle
                    .start_thread_with_environment(request_id, params, environment)
                    .await
            }
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => Err(IoError::new(
                std::io::ErrorKind::Unsupported,
                "Selecting an environment requires the native Cloud transport.",
            )),
            Self::Remote(_) => Err(IoError::new(
                std::io::ErrorKind::Unsupported,
                "Selecting an environment requires the native Cloud transport.",
            )),
        };
        decode_typed_response("thread/start", response)
    }

    pub(crate) async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(handle) => handle.resolve_server_request(request_id, result).await,
            Self::Remote(handle) => handle.resolve_server_request(request_id, result).await,
            Self::Cloud(handle) => handle.resolve_server_request(request_id, result).await,
        }
    }

    pub(crate) async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(handle) => handle.reject_server_request(request_id, error).await,
            Self::Remote(handle) => handle.reject_server_request(request_id, error).await,
            Self::Cloud(handle) => handle.reject_server_request(request_id, error).await,
        }
    }

    pub async fn request(&self, mut request: ClientRequest) -> IoResult<RequestResult> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(handle) => handle.request(request).await,
            Self::Remote(handle) => {
                if handle.prefers_search_mcp() {
                    apply_search_preference(&mut request);
                }
                handle.request(request).await
            }
            Self::Cloud(handle) => handle.request(request).await,
        }
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        let method = request.method_name();
        let response = self.request(request).await;
        decode_typed_response(method, response)
    }
}

// Apply once at dispatch so auxiliary CLI launches follow the same preference.
fn apply_search_preference(request: &mut ClientRequest) {
    let choice = match request {
        ClientRequest::ThreadStart { params, .. } => {
            // Temporary structured requests intentionally have no environments.
            if matches!(params.thread_source, Some(ThreadSource::Feature(_)))
                && params.environments.as_ref().is_some_and(Vec::is_empty)
            {
                return;
            }
            &mut params.use_search_mcp
        }
        ClientRequest::ThreadResume { params, .. } => &mut params.use_search_mcp,
        // Prediction forks inherit the parent's config and reject launch overrides.
        ClientRequest::ThreadFork { params, .. } if !params.experimental_prediction_mode => {
            &mut params.use_search_mcp
        }
        _ => return,
    };
    choice.get_or_insert(true);
}

impl AppServerClient {
    /// App-server platform family, which can differ from the executor's platform.
    /// Older remote servers may omit this metadata.
    pub fn platform_family(&self) -> Option<&str> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => Some(std::env::consts::FAMILY),
            Self::Remote(client) => client.platform_family(),
            Self::Cloud(_) => None,
        }
    }

    /// App-server operating system as reported at initialization, including unknown values.
    pub fn platform_os(&self) -> Option<&str> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => Some(std::env::consts::OS),
            Self::Remote(client) => client.platform_os(),
            Self::Cloud(_) => None,
        }
    }

    pub fn is_in_process(&self) -> bool {
        #[cfg(feature = "in-process")]
        {
            matches!(self, Self::InProcess(_))
        }
        #[cfg(not(feature = "in-process"))]
        {
            false
        }
    }

    pub fn farai_home(&self, local_codex_home: &AbsolutePathBuf) -> Option<AppServerPath> {
        #[cfg(not(feature = "in-process"))]
        let _ = local_codex_home;
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => Some(AppServerPath::from_app_server(
                local_codex_home.display().to_string(),
            )),
            Self::Remote(client) => client.farai_home().map(AppServerPath::from_app_server),
            Self::Cloud(_) => None,
        }
    }

    pub async fn request(&self, request: ClientRequest) -> IoResult<RequestResult> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => client.request(request).await,
            Self::Remote(_) => self.request_handle().request(request).await,
            Self::Cloud(client) => client.request(request).await,
        }
    }

    pub async fn request_typed<T>(&self, request: ClientRequest) -> Result<T, TypedRequestError>
    where
        T: DeserializeOwned,
    {
        let method = request.method_name();
        let response = self.request(request).await;
        decode_typed_response(method, response)
    }

    pub async fn notify(&self, notification: ClientNotification) -> IoResult<()> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => client.notify(notification).await,
            Self::Remote(client) => client.notify(notification).await,
            Self::Cloud(client) => client.notify(notification).await,
        }
    }

    pub async fn resolve_server_request(
        &self,
        request_id: RequestId,
        result: JsonRpcResult,
    ) -> IoResult<()> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => client.resolve_server_request(request_id, result).await,
            Self::Remote(client) => client.resolve_server_request(request_id, result).await,
            Self::Cloud(client) => client.resolve_server_request(request_id, result).await,
        }
    }

    pub async fn reject_server_request(
        &self,
        request_id: RequestId,
        error: JSONRPCErrorError,
    ) -> IoResult<()> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => client.reject_server_request(request_id, error).await,
            Self::Remote(client) => client.reject_server_request(request_id, error).await,
            Self::Cloud(client) => client.reject_server_request(request_id, error).await,
        }
    }

    pub async fn next_event(&mut self) -> Option<AppServerEvent> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => client.next_event().await.map(Into::into),
            Self::Remote(client) => client.next_event().await,
            Self::Cloud(client) => client.next_event().await,
        }
    }

    pub async fn shutdown(self) -> IoResult<()> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => client.shutdown().await,
            Self::Remote(client) => client.shutdown().await,
            Self::Cloud(client) => client.shutdown().await,
        }
    }

    pub fn request_handle(&self) -> AppServerRequestHandle {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(client) => AppServerRequestHandle::InProcess(client.request_handle()),
            Self::Remote(client) => AppServerRequestHandle::Remote(client.request_handle()),
            Self::Cloud(client) => AppServerRequestHandle::Cloud(client.request_handle()),
        }
    }
}

