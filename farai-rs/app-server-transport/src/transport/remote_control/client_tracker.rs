use super::CHANNEL_CAPACITY;
use super::TransportEvent;
use super::next_connection_id;
use super::protocol::ClientEnvelope;
pub use super::protocol::ClientEvent;
pub use super::protocol::ClientId;
use super::protocol::PongStatus;
use super::protocol::ServerEvent;
use super::protocol::StreamId;
use crate::outgoing_message::ConnectionId;
use crate::outgoing_message::QueuedOutgoingMessage;
use crate::transport::ConnectionOrigin;
use crate::transport::remote_control::QueuedServerEnvelope;
use farai_app_server_protocol::JSONRPCMessage;
use std::collections::HashMap;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::task::JoinSet;
use tokio::time::Duration;
use tokio::time::Instant;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::info;
use tracing::warn;

const REMOTE_CONTROL_CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub(crate) const REMOTE_CONTROL_IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
#[cfg(not(test))]
const REMOTE_CONTROL_TRANSPORT_EVENT_SEND_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(test)]
const REMOTE_CONTROL_TRANSPORT_EVENT_SEND_TIMEOUT: Duration = Duration::from_millis(10);

#[derive(Debug)]
pub(crate) struct Stopped;

struct ClientState {
    connection_id: ConnectionId,
    disconnect_token: CancellationToken,
    last_activity_at: Instant,
    last_inbound_seq_id: Option<u64>,
    status_tx: watch::Sender<PongStatus>,
}

pub(crate) struct ClientTracker {
    pub(super) auth: Option<crate::ConnectionAuth>,
    /// Whether the host has retried since it last had no live controllers.
    pub(super) retried_with_controller: bool,
    clients: HashMap<(ClientId, StreamId), ClientState>,
    legacy_stream_ids: HashMap<ClientId, StreamId>,
    join_set: JoinSet<(ConnectionId, (ClientId, StreamId))>,
    server_event_tx: mpsc::Sender<QueuedServerEnvelope>,
    transport_event_tx: mpsc::Sender<TransportEvent>,
    shutdown_token: CancellationToken,
}

impl ClientTracker {
    pub(super) fn has_controller(&self) -> bool {
        self.has_controller_at(Instant::now())
    }

    fn has_controller_at(&self, now: Instant) -> bool {
        self.clients
            .iter()
            .any(|((id, _), client)| is_live_controller(id, client, now))
    }

    // Sample liveness at the same instant that starts or refreshes a client.
    // A controller can expire while we await space for ConnectionOpened.
    fn begin_client_activity(&mut self) -> Instant {
        let now = Instant::now();
        if self.retried_with_controller && !self.has_controller_at(now) {
            self.retried_with_controller = false;
        }
        now
    }

    fn refresh_client(&mut self, key: &(ClientId, StreamId)) -> Option<&mut ClientState> {
        let now = self.begin_client_activity();
        let client = self.clients.get_mut(key)?;
        client.last_activity_at = now;
        Some(client)
    }

    pub(crate) fn new(
        server_event_tx: mpsc::Sender<QueuedServerEnvelope>,
        transport_event_tx: mpsc::Sender<TransportEvent>,
        shutdown_token: &CancellationToken,
    ) -> Self {
        Self {
            auth: None,
            retried_with_controller: false,
            clients: HashMap::new(),
            legacy_stream_ids: HashMap::new(),
            join_set: JoinSet::new(),
            server_event_tx,
            transport_event_tx,
            shutdown_token: shutdown_token.child_token(),
        }
    }

    pub(crate) async fn bookkeep_join_set(&mut self) -> Option<(ClientId, StreamId)> {
        while let Some(join_result) = self.join_set.join_next().await {
            let Ok((connection_id, client_key)) = join_result else {
                continue;
            };
            // A new connection can reuse this stream before its old writer exits.
            if self
                .clients
                .get(&client_key)
                .is_some_and(|client| client.connection_id != connection_id)
            {
                continue;
            }
            return Some(client_key);
        }
        futures::future::pending().await
    }

    pub(crate) async fn shutdown(&mut self) {
        self.shutdown_token.cancel();

        while let Some(client_key) = self.clients.keys().next().cloned() {
            let _ = self.close_client(&client_key).await;
        }

        self.drain_join_set().await;
    }

    async fn drain_join_set(&mut self) {
        while self.join_set.join_next().await.is_some() {}
    }

    pub(crate) async fn handle_message(
        &mut self,
        client_envelope: ClientEnvelope,
    ) -> Result<(), Stopped> {
        let ClientEnvelope {
            client_id,
            event,
            stream_id,
            seq_id,
            cursor: _,
        } = client_envelope;
        let is_legacy_stream_id = stream_id.is_none();
        let is_initialize = matches!(&event, ClientEvent::ClientMessage { message } if remote_control_message_starts_connection(message));
        let stream_id = match stream_id {
            Some(stream_id) => stream_id,
            None if is_initialize => {
                // TODO(ruslan): delete this fallback once all clients are updated to send stream_id.
                self.legacy_stream_ids
                    .remove(&client_id)
                    .unwrap_or_else(StreamId::new_random)
            }
            None => self
                .legacy_stream_ids
                .get(&client_id)
                .cloned()
                .unwrap_or_else(|| {
                    if matches!(&event, ClientEvent::Ping) {
                        StreamId::new_random()
                    } else {
                        StreamId(String::new())
                    }
                }),
        };
        if stream_id.0.is_empty() {
            return Ok(());
        }
        let client_key = (client_id.clone(), stream_id.clone());
        match event {
            ClientEvent::ClientMessage { message } => {
                let now = Instant::now();
                let existing = self.clients.get_mut(&client_key);
                let replacing_live_controller = is_initialize
                    && existing
                        .as_deref()
                        .is_some_and(|client| is_live_controller(&client_id, client, now));
                if let Some(seq_id) = seq_id
                    && let Some(client) = existing
                    && client
                        .last_inbound_seq_id
                        .is_some_and(|last_seq_id| last_seq_id >= seq_id)
                {
                    if !is_initialize {
                        return Ok(());
                    }
                    // Desktop starts a new stream for each fresh initialize. A replay
                    // keeps the live stream active without closing its terminals.
                    if !is_legacy_stream_id && replacing_live_controller {
                        client.last_activity_at = now;
                        return Ok(());
                    }
                }

                if !is_initialize {
                    let Some(client) = self.refresh_client(&client_key) else {
                        return Ok(());
                    };
                    let connection_id = client.connection_id;
                    self.send_transport_event(TransportEvent::IncomingMessage {
                        connection_id,
                        message,
                    })
                    .await?;
                    self.record_inbound_message_delivery(&client_key, seq_id);
                    return Ok(());
                }

                if self.clients.contains_key(&client_key) {
                    self.close_client(&client_key).await?;
                }

                let connection_id = next_connection_id();
                let (writer_tx, writer_rx) =
                    mpsc::channel::<QueuedOutgoingMessage>(CHANNEL_CAPACITY);
                let disconnect_token = self.shutdown_token.child_token();
                self.send_transport_event(TransportEvent::ConnectionOpened {
                    connection_id,
                    origin: ConnectionOrigin::RemoteControl,
                    auth: self.auth.clone(),
                    writer: writer_tx,
                    disconnect_sender: Some(disconnect_token.clone()),
                })
                .await?;

                let (status_tx, status_rx) = watch::channel(PongStatus::Active);
                self.join_set.spawn(Self::run_client_outbound(
                    connection_id,
                    client_id.clone(),
                    stream_id.clone(),
                    self.server_event_tx.clone(),
                    writer_rx,
                    status_rx,
                    disconnect_token.clone(),
                ));
                // A legacy reinitialize replaces the connection on the same live
                // stream. Its temporary removal is not a gap in controller activity.
                let last_activity_at = if replacing_live_controller {
                    Instant::now()
                } else {
                    self.begin_client_activity()
                };
                self.clients.insert(
                    client_key.clone(),
                    ClientState {
                        connection_id,
                        disconnect_token,
                        last_activity_at,
                        last_inbound_seq_id: None,
                        status_tx,
                    },
                );
                if is_legacy_stream_id {
                    self.legacy_stream_ids.insert(client_id.clone(), stream_id);
                }
                if let Err(err) = self
                    .send_transport_event(TransportEvent::IncomingMessage {
                        connection_id,
                        message,
                    })
                    .await
                {
                    if let Some(client) = self.remove_client(&client_key) {
                        client.disconnect_token.cancel();
                        // The initialize send already timed out on this queue; preserve close
                        // delivery without blocking reconnect on the same backpressure.
                        drop(self.spawn_connection_closed(client.connection_id));
                    }
                    return Err(err);
                }
                if !is_legacy_stream_id {
                    self.record_inbound_message_delivery(&client_key, seq_id);
                }
                Ok(())
            }
            ClientEvent::ClientMessageChunk { .. } | ClientEvent::Ack { .. } => Ok(()),
            ClientEvent::Ping => {
                if let Some(client) = self.refresh_client(&client_key) {
                    let _ = client.status_tx.send(PongStatus::Active);
                    return Ok(());
                }

                let server_event_tx = self.server_event_tx.clone();
                tokio::spawn(async move {
                    let server_envelope = QueuedServerEnvelope {
                        event: ServerEvent::Pong {
                            status: PongStatus::Unknown,
                        },
                        client_id,
                        stream_id,
                        write_complete_tx: None,
                    };
                    let _ = server_event_tx.send(server_envelope).await;
                });
                Ok(())
            }
            ClientEvent::ClientClosed => self.close_client(&client_key).await,
        }
    }

    async fn run_client_outbound(
        connection_id: ConnectionId,
        client_id: ClientId,
        stream_id: StreamId,
        server_event_tx: mpsc::Sender<QueuedServerEnvelope>,
        mut writer_rx: mpsc::Receiver<QueuedOutgoingMessage>,
        mut status_rx: watch::Receiver<PongStatus>,
        disconnect_token: CancellationToken,
    ) -> (ConnectionId, (ClientId, StreamId)) {
        loop {
            let (event, write_complete_tx) = tokio::select! {
                _ = disconnect_token.cancelled() => {
                    break;
                }
                queued_message = writer_rx.recv() => {
                    let Some(queued_message) = queued_message else {
                        break;
                    };
                    let event = ServerEvent::ServerMessage {
                        message: Box::new(queued_message.message),
                    };
                    (event, queued_message.write_complete_tx)
                }
                changed = status_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let event = ServerEvent::Pong { status: status_rx.borrow().clone() };
                    (event, None)
                }
            };
            let send_result = tokio::select! {
                _ = disconnect_token.cancelled() => {
                    break;
                }
                send_result = server_event_tx.send(QueuedServerEnvelope {
                    event,
                    client_id: client_id.clone(),
                    stream_id: stream_id.clone(),
                    write_complete_tx,
                }) => send_result,
            };
            if send_result.is_err() {
                break;
            }
        }
        disconnect_token.cancel();
        (connection_id, (client_id, stream_id))
    }

    pub(crate) async fn close_expired_clients(
        &mut self,
    ) -> Result<Vec<(ClientId, StreamId)>, Stopped> {
        let now = Instant::now();
        let expired_client_ids: Vec<(ClientId, StreamId)> = self
            .clients
            .iter()
            .filter_map(|(client_key, client)| {
                (!remote_control_client_is_alive(client, now)).then_some(client_key.clone())
            })
            .collect();
        for client_key in &expired_client_ids {
            self.close_client(client_key).await?;
        }
        Ok(expired_client_ids)
    }

    pub(super) async fn close_client(
        &mut self,
        client_key: &(ClientId, StreamId),
    ) -> Result<(), Stopped> {
        let Some(client) = self.remove_client(client_key) else {
            return Ok(());
        };
        client.disconnect_token.cancel();
        self.send_transport_event(TransportEvent::ConnectionClosed {
            connection_id: client.connection_id,
        })
        .await
    }

    fn remove_client(&mut self, client_key: &(ClientId, StreamId)) -> Option<ClientState> {
        let client = self.clients.remove(client_key)?;
        if self
            .legacy_stream_ids
            .get(&client_key.0)
            .is_some_and(|stream_id| stream_id == &client_key.1)
        {
            self.legacy_stream_ids.remove(&client_key.0);
        }
        Some(client)
    }

    async fn send_transport_event(&self, event: TransportEvent) -> Result<(), Stopped> {
        let event = match event {
            TransportEvent::ConnectionClosed { connection_id } => {
                return self.send_connection_closed(connection_id).await;
            }
            event => event,
        };

        let event_name = transport_event_name(&event);
        match timeout(
            REMOTE_CONTROL_TRANSPORT_EVENT_SEND_TIMEOUT,
            self.transport_event_tx.send(event),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => {
                warn!(
                    transport_event = event_name,
                    "remote control transport event receiver dropped"
                );
                Err(Stopped)
            }
            Err(_) => {
                warn!(
                    transport_event = event_name,
                    timeout = ?REMOTE_CONTROL_TRANSPORT_EVENT_SEND_TIMEOUT,
                    "timed out forwarding remote control transport event"
                );
                Err(Stopped)
            }
        }
    }

    fn record_inbound_message_delivery(
        &mut self,
        client_key: &(ClientId, StreamId),
        seq_id: Option<u64>,
    ) {
        // Timed forwarding can fail, so only dedupe retries after app-server receives it.
        if let Some(seq_id) = seq_id
            && let Some(client) = self.clients.get_mut(client_key)
        {
            client.last_inbound_seq_id = Some(seq_id);
        }
    }

    async fn send_connection_closed(&self, connection_id: ConnectionId) -> Result<(), Stopped> {
        // Worker shutdown can abort the caller; detach the cleanup event before awaiting it.
        match self.spawn_connection_closed(connection_id).await {
            Ok(result) => result,
            Err(err) => {
                warn!(
                    transport_event = "connection_closed",
                    ?err,
                    "remote control transport event forwarding task failed"
                );
                Err(Stopped)
            }
        }
    }

    fn spawn_connection_closed(
        &self,
        connection_id: ConnectionId,
    ) -> JoinHandle<Result<(), Stopped>> {
        info!(
            connection_id = ?connection_id,
            "forwarding remote control connection closed transport event"
        );
        let transport_event_tx = self.transport_event_tx.clone();
        tokio::spawn(async move {
            transport_event_tx
                .send(TransportEvent::ConnectionClosed { connection_id })
                .await
                .map_err(|_| {
                    warn!(
                        transport_event = "connection_closed",
                        "remote control transport event receiver dropped"
                    );
                    Stopped
                })
        })
    }
}

fn transport_event_name(event: &TransportEvent) -> &'static str {
    match event {
        TransportEvent::ConnectionOpened { .. } => "connection_opened",
        TransportEvent::ConnectionClosed { .. } => "connection_closed",
        TransportEvent::IncomingMessage { .. } => "incoming_message",
        TransportEvent::DaemonShutdown => "daemon_shutdown",
    }
}

fn remote_control_message_starts_connection(message: &JSONRPCMessage) -> bool {
    matches!(
        message,
        JSONRPCMessage::Request(farai_app_server_protocol::JSONRPCRequest { method, .. })
            if method == "initialize"
    )
}

fn is_live_controller(id: &ClientId, client: &ClientState, now: Instant) -> bool {
    // The relay also initializes its own client for each online host.
    !id.0.starts_with("backend_")
        && !client.disconnect_token.is_cancelled()
        && remote_control_client_is_alive(client, now)
}

fn remote_control_client_is_alive(client: &ClientState, now: Instant) -> bool {
    now.duration_since(client.last_activity_at) < REMOTE_CONTROL_CLIENT_IDLE_TIMEOUT
}

