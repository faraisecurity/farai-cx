//! Tracks unresolved interactive requests in the thread replay buffer.

use crate::app_command::AppCommand;
use farai_app_server_protocol::RequestId as AppServerRequestId;
use farai_app_server_protocol::ServerNotification;
use farai_app_server_protocol::ServerRequest;
use farai_app_server_protocol::ThreadItemPayload;

#[derive(Debug, Default)]
pub(super) struct PendingInteractiveReplayState {
    requests: Vec<(AppServerRequestId, PendingInteractiveRequest)>,
}

#[derive(Debug, PartialEq, Eq)]
enum PendingInteractiveRequest {
    ExecApproval {
        turn_id: String,
        approval_id: String,
    },
    PatchApproval {
        turn_id: String,
        item_id: String,
    },
    Elicitation {
        server_name: String,
        request_id: AppServerRequestId,
    },
    RequestPermissions {
        turn_id: String,
        request_id: AppServerRequestId,
    },
    RequestUserInput {
        turn_id: String,
        request_id: AppServerRequestId,
    },
}

impl PendingInteractiveRequest {
    fn from_server_request(request: &ServerRequest) -> Option<Self> {
        Some(match request {
            ServerRequest::CommandExecutionRequestApproval { params, .. } => Self::ExecApproval {
                turn_id: params.turn_id.clone(),
                approval_id: params
                    .approval_id
                    .as_ref()
                    .unwrap_or(&params.item_id)
                    .clone(),
            },
            ServerRequest::FileChangeRequestApproval { params, .. } => Self::PatchApproval {
                turn_id: params.turn_id.clone(),
                item_id: params.item_id.clone(),
            },
            ServerRequest::McpServerElicitationRequest { request_id, params } => {
                Self::Elicitation {
                    server_name: params.server_name.clone(),
                    request_id: request_id.clone(),
                }
            }
            ServerRequest::PermissionsRequestApproval { request_id, params } => {
                Self::RequestPermissions {
                    turn_id: params.turn_id.clone(),
                    request_id: request_id.clone(),
                }
            }
            ServerRequest::ToolRequestUserInput { request_id, params } => Self::RequestUserInput {
                turn_id: params.turn_id.clone(),
                request_id: request_id.clone(),
            },
            _ => return None,
        })
    }

    fn turn_id(&self) -> Option<&str> {
        match self {
            Self::ExecApproval { turn_id, .. }
            | Self::PatchApproval { turn_id, .. }
            | Self::RequestPermissions { turn_id, .. }
            | Self::RequestUserInput { turn_id, .. } => Some(turn_id),
            Self::Elicitation { .. } => None,
        }
    }
}

impl PendingInteractiveReplayState {
    pub(super) fn op_can_change_state<T>(op: T) -> bool
    where
        T: Into<AppCommand>,
    {
        matches!(
            op.into(),
            AppCommand::ExecApproval { .. }
                | AppCommand::PatchApproval { .. }
                | AppCommand::ResolveElicitation { .. }
                | AppCommand::ResolveUserVerification { .. }
                | AppCommand::RequestPermissionsResponse { .. }
                | AppCommand::UserInputAnswer { .. }
        )
    }

    pub(super) fn note_outbound_op<T>(&mut self, op: T)
    where
        T: Into<AppCommand>,
    {
        use PendingInteractiveRequest as Request;

        let op = op.into();
        self.requests.retain(|(_, request)| match (&op, request) {
            (AppCommand::ExecApproval { id, .. }, Request::ExecApproval { approval_id, .. }) => {
                id != approval_id
            }
            (AppCommand::PatchApproval { id, .. }, Request::PatchApproval { item_id, .. }) => {
                id != item_id
            }
            (
                AppCommand::UserInputAnswer { id, .. },
                Request::RequestUserInput { request_id, .. },
            )
            | (
                AppCommand::RequestPermissionsResponse { id, .. },
                Request::RequestPermissions { request_id, .. },
            ) => id != request_id,
            (
                AppCommand::ResolveElicitation {
                    server_name,
                    request_id,
                    ..
                }
                | AppCommand::ResolveUserVerification {
                    server_name,
                    request_id,
                    ..
                },
                Request::Elicitation {
                    server_name: pending_server,
                    request_id: pending_id,
                },
            ) => server_name != pending_server || request_id != pending_id,
            _ => true,
        });
    }

    pub(super) fn note_server_request(&mut self, request: &ServerRequest) {
        if let Some(pending) = PendingInteractiveRequest::from_server_request(request)
            && !self
                .requests
                .iter()
                .any(|(id, existing)| id == request.id() && existing == &pending)
        {
            self.requests.push((request.id().clone(), pending));
        }
    }

    pub(super) fn note_server_notification(&mut self, notification: &ServerNotification) {
        use PendingInteractiveRequest as Request;

        match notification {
            ServerNotification::ItemStarted(notification) => {
                self.requests
                    .retain(|(_, request)| match (&notification.item.payload, request) {
                        (
                            ThreadItemPayload::CommandExecution { id, .. },
                            Request::ExecApproval { approval_id, .. },
                        ) => id != approval_id,
                        (
                            ThreadItemPayload::FileChange { id, .. },
                            Request::PatchApproval { item_id, .. },
                        ) => id != item_id,
                        _ => true,
                    });
            }
            ServerNotification::TurnCompleted(event) => self.forget_turn(&event.turn.id),
            ServerNotification::ServerRequestResolved(notification) => {
                if let Some(index) = self
                    .requests
                    .iter()
                    .rposition(|(id, _)| id == &notification.request_id)
                {
                    let (_, resolved) = self.requests.remove(index);
                    self.requests.retain(|(_, request)| request != &resolved);
                }
            }
            ServerNotification::ThreadClosed(_) => self.requests.clear(),
            _ => {}
        }
    }

    pub(super) fn forget_turn(&mut self, turn_id: &str) {
        self.requests
            .retain(|(_, request)| request.turn_id() != Some(turn_id));
    }

    pub(super) fn note_evicted_server_request(&mut self, request: &ServerRequest) {
        if let Some(evicted) = PendingInteractiveRequest::from_server_request(request) {
            self.requests.retain(|(_, request)| request != &evicted);
        }
    }

    pub(super) fn should_replay_snapshot_request(&self, request: &ServerRequest) -> bool {
        PendingInteractiveRequest::from_server_request(request)
            .is_none_or(|pending| self.requests.iter().any(|(_, request)| request == &pending))
    }

    pub(super) fn has_pending_thread_approvals(&self) -> bool {
        self.requests.iter().any(|(_, request)| {
            !matches!(request, PendingInteractiveRequest::RequestUserInput { .. })
        })
    }

    pub(super) fn has_pending_thread_user_input(&self) -> bool {
        self.requests.iter().any(|(_, request)| {
            matches!(request, PendingInteractiveRequest::RequestUserInput { .. })
        })
    }
}

