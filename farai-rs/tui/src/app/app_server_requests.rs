//! Tracks pending approvals and questions on their originating connections.
//! A question or permission reply consumes only the matching thread and RPC ID.

use std::collections::HashMap;

use crate::app_command::AppCommand;
use crate::app_server_approval_conversions::granted_permission_profile_from_request;
use crate::history_cell;
use farai_app_server_client::AppServerReplyHandle;
use farai_app_server_client::AppServerRequestHandle;
use farai_app_server_protocol::CommandExecutionRequestApprovalResponse;
use farai_app_server_protocol::FileChangeRequestApprovalResponse;
use farai_app_server_protocol::McpServerElicitationRequestResponse;
use farai_app_server_protocol::PermissionsRequestApprovalResponse;
use farai_app_server_protocol::RequestId as AppServerRequestId;
use farai_app_server_protocol::ServerRequest;
use farai_app_server_protocol::ToolRequestUserInputQuestion;
use farai_protocol::request_permissions::PermissionGrantScope;
use farai_protocol::request_permissions::RequestPermissionProfile as CoreRequestPermissionProfile;

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AppServerRequestResolution {
    pub(super) request_id: AppServerRequestId,
    pub(super) result: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UnsupportedAppServerRequest {
    pub(super) request_id: AppServerRequestId,
    pub(super) message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolvedAppServerRequest {
    ExecApproval {
        thread_id: String,
        id: String,
    },
    FileChangeApproval {
        thread_id: String,
        id: String,
    },
    PermissionsApproval {
        thread_id: String,
        request_id: AppServerRequestId,
    },
    UserInput {
        request_id: AppServerRequestId,
    },
    McpElicitation {
        server_name: String,
        request_id: AppServerRequestId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedThreadAppServerRequest {
    pub(crate) thread_id: String,
    pub(crate) request: ResolvedAppServerRequest,
}

pub(in crate::app) struct BufferedServerRequest {
    pub(in crate::app) request: ServerRequest,
    pub(in crate::app) reply: AppServerReplyHandle,
}

impl BufferedServerRequest {
    pub(in crate::app) fn new(request: ServerRequest, origin: &AppServerRequestHandle) -> Self {
        Self {
            reply: origin.server_request_reply_handle(request.id().clone()),
            request,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct PendingAppServerRequests {
    exec_approvals: HashMap<(String, String), PendingServerRequest>,
    file_change_approvals: HashMap<(String, String), PendingServerRequest>,
    permissions_approvals: HashMap<(String, AppServerRequestId), PendingServerRequest>,
    user_inputs: HashMap<(String, AppServerRequestId), PendingUserInputRequest>,
    mcp_requests: HashMap<McpRequestKey, PendingServerRequest>,
    pub(super) user_verification: super::user_verification_requests::UserVerificationRequests,
}

impl PendingAppServerRequests {
    fn canonical_thread_id(thread_id: &str) -> String {
        farai_protocol::ThreadId::from_string(thread_id)
            .map(|thread_id| thread_id.to_string())
            .unwrap_or_else(|_| thread_id.to_string())
    }

    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.retain_threads(|_| false);
    }

    pub(super) fn retain_threads(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.user_verification.retain_threads(&mut keep);
        self.retain_replayable_requests(keep);
    }

    /// A verification belongs to its original connection. The server excludes it
    /// from thread/resume replay, so it lives until resolved or its owner disconnects.
    pub(super) fn retain_replayable_requests(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.exec_approvals.retain(|(thread, _), _| keep(thread));
        self.file_change_approvals
            .retain(|(thread, _), _| keep(thread));
        self.permissions_approvals
            .retain(|(thread, _), _| keep(thread));
        self.user_inputs.retain(|(thread, _), _| keep(thread));
        self.mcp_requests.retain(|key, _| {
            keep(&key.thread_id)
                || self.user_verification.contains(
                    &key.thread_id,
                    &key.server_name,
                    &key.request_id,
                )
        });
    }

    pub(super) fn cancel_thread_verification(&mut self, thread_id: &str) {
        for (server_name, request_id) in self.user_verification.cancel_thread(thread_id) {
            self.mcp_requests.remove(&McpRequestKey {
                thread_id: Self::canonical_thread_id(thread_id),
                server_name,
                request_id,
            });
        }
    }

    #[cfg(test)]
    pub(super) fn note_server_request(
        &mut self,
        request: &ServerRequest,
    ) -> Option<UnsupportedAppServerRequest> {
        self.note_server_request_owned(request, /*reply*/ None)
    }

    fn note_server_request_owned(
        &mut self,
        request: &ServerRequest,
        reply: Option<AppServerReplyHandle>,
    ) -> Option<UnsupportedAppServerRequest> {
        let pending = |request_id: &AppServerRequestId| PendingServerRequest {
            request_id: request_id.clone(),
            reply: reply.clone(),
        };
        match request {
            ServerRequest::CommandExecutionRequestApproval { request_id, params } => {
                let approval_id = params
                    .approval_id
                    .clone()
                    .unwrap_or_else(|| params.item_id.clone());
                self.exec_approvals.insert(
                    (Self::canonical_thread_id(&params.thread_id), approval_id),
                    pending(request_id),
                );
                None
            }
            ServerRequest::FileChangeRequestApproval { request_id, params } => {
                self.file_change_approvals.insert(
                    (
                        Self::canonical_thread_id(&params.thread_id),
                        params.item_id.clone(),
                    ),
                    pending(request_id),
                );
                None
            }
            ServerRequest::PermissionsRequestApproval { request_id, params } => {
                // TODO(anp): Remove this duplicate validation once core permission paths remain
                // PathUri after crossing the app-server boundary. Native permission paths do not
                // yet have an ingress validation step, so validate them here before recording the
                // request as pending. Discovering an invalid path later in a UI delivery path
                // would leave the app-server RPC waiting without a clean rejection path.
                if let Err(err) = CoreRequestPermissionProfile::try_from(params.permissions.clone())
                {
                    return Some(UnsupportedAppServerRequest {
                        request_id: request_id.clone(),
                        message: format!("failed to localize requested filesystem paths: {err}"),
                    });
                }
                self.permissions_approvals.insert(
                    (
                        Self::canonical_thread_id(&params.thread_id),
                        request_id.clone(),
                    ),
                    pending(request_id),
                );
                None
            }
            ServerRequest::ToolRequestUserInput { request_id, params } => {
                self.user_inputs.insert(
                    (
                        Self::canonical_thread_id(&params.thread_id),
                        request_id.clone(),
                    ),
                    PendingUserInputRequest {
                        request: pending(request_id),
                        questions: params.questions.clone(),
                    },
                );
                None
            }
            ServerRequest::McpServerElicitationRequest { request_id, params } => {
                let thread_id = Self::canonical_thread_id(&params.thread_id);
                self.user_verification
                    .note_request(&thread_id, request_id, params);
                self.mcp_requests.insert(
                    McpRequestKey {
                        thread_id,
                        server_name: params.server_name.clone(),
                        request_id: request_id.clone(),
                    },
                    pending(request_id),
                );
                None
            }
            ServerRequest::DynamicToolCall { .. } => None,
            ServerRequest::ChatgptAuthTokensRefresh { .. } => None,
            ServerRequest::AttestationGenerate { request_id, .. } => {
                Some(UnsupportedAppServerRequest {
                    request_id: request_id.clone(),
                    message: "Attestation generation is not available in TUI.".to_string(),
                })
            }
            ServerRequest::ApplyPatchApproval { request_id, .. } => {
                Some(UnsupportedAppServerRequest {
                    request_id: request_id.clone(),
                    message: "Legacy patch approval requests are not available in TUI yet."
                        .to_string(),
                })
            }
            ServerRequest::ExecCommandApproval { request_id, .. } => {
                Some(UnsupportedAppServerRequest {
                    request_id: request_id.clone(),
                    message: "Legacy command approval requests are not available in TUI yet."
                        .to_string(),
                })
            }
        }
    }

    pub(in crate::app) fn note_buffered_request(
        &mut self,
        request: &BufferedServerRequest,
    ) -> Option<UnsupportedAppServerRequest> {
        self.note_server_request_owned(&request.request, Some(request.reply.clone()))
    }

    #[cfg(test)]
    pub(super) fn take_resolution<T>(
        &mut self,
        thread_id: &str,
        op: T,
    ) -> Result<Option<AppServerRequestResolution>, String>
    where
        T: Into<AppCommand>,
    {
        Ok(self
            .take_resolution_record(thread_id, op)?
            .map(|resolution| AppServerRequestResolution {
                request_id: resolution.request.request_id,
                result: resolution.result,
            }))
    }

    pub(in crate::app) fn take_resolution_record<T>(
        &mut self,
        thread_id: &str,
        op: T,
    ) -> Result<Option<PendingResolution>, String>
    where
        T: Into<AppCommand>,
    {
        let thread_id = Self::canonical_thread_id(thread_id);
        let op: AppCommand = match op.into() {
            AppCommand::ResolveUserVerification {
                server_name,
                request_id,
                response,
            } => {
                let (decision, content, meta) = match response {
                    crate::app_command::UserVerificationResponse::Accept { proof } => (
                        farai_app_server_protocol::McpServerElicitationAction::Accept,
                        Some(
                            serde_json::to_value(proof)
                                .map_err(|_| "Invalid verification proof".to_string())?,
                        ),
                        None,
                    ),
                    crate::app_command::UserVerificationResponse::Cancel => (
                        farai_app_server_protocol::McpServerElicitationAction::Cancel,
                        None,
                        Some(serde_json::json!({"openai/userVerificationReason": "userCancelled"})),
                    ),
                    crate::app_command::UserVerificationResponse::Failed { error } => {
                        // Serialize only the closed protocol reason, never the display message.
                        let error = serde_json::to_value(error)
                            .map_err(|_| "Invalid verification error".to_string())?;
                        (
                            farai_app_server_protocol::McpServerElicitationAction::Cancel,
                            None,
                            Some(
                                serde_json::json!({"openai/userVerificationReason": error["reason"]}),
                            ),
                        )
                    }
                };
                AppCommand::ResolveElicitation {
                    server_name,
                    request_id,
                    decision,
                    content,
                    meta,
                }
            }
            op => op,
        };
        if let AppCommand::ResolveElicitation {
            server_name,
            request_id,
            ..
        } = &op
        {
            self.user_verification
                .remove(&thread_id, server_name, request_id);
        }
        let resolution = match &op {
            AppCommand::ExecApproval { id, decision, .. } => self
                .exec_approvals
                .remove(&(thread_id.clone(), id.clone()))
                .map(|request| {
                    Ok::<PendingResolution, String>(PendingResolution {
                        request,
                        history: None,
                        result: serde_json::to_value(CommandExecutionRequestApprovalResponse {
                            decision: decision.clone(),
                        })
                        .map_err(|err| {
                            format!(
                                "failed to serialize command execution approval response: {err}"
                            )
                        })?,
                    })
                })
                .transpose()?,
            AppCommand::PatchApproval { id, decision } => self
                .file_change_approvals
                .remove(&(thread_id.clone(), id.clone()))
                .map(|request| {
                    Ok::<PendingResolution, String>(PendingResolution {
                        request,
                        history: None,
                        result: serde_json::to_value(FileChangeRequestApprovalResponse {
                            decision: decision.clone(),
                        })
                        .map_err(|err| {
                            format!("failed to serialize file change approval response: {err}")
                        })?,
                    })
                })
                .transpose()?,
            AppCommand::RequestPermissionsResponse { id, response } => self
                .permissions_approvals
                .remove(&(thread_id.clone(), id.clone()))
                .map(|request| {
                    let message = if response.permissions.is_empty() {
                        "You did not grant additional permissions"
                    } else if response.strict_auto_review {
                        "You granted additional permissions with strict auto review"
                    } else if response.scope == PermissionGrantScope::Session {
                        "You granted additional permissions for this session"
                    } else {
                        "You granted additional permissions"
                    };
                    Ok::<PendingResolution, String>(PendingResolution {
                        request,
                        history: Some(Box::new(history_cell::PlainHistoryCell::new(vec![
                            message.into(),
                        ]))),
                        result: serde_json::to_value(PermissionsRequestApprovalResponse {
                            permissions: granted_permission_profile_from_request(
                                response.permissions.clone(),
                            ),
                            scope: response.scope.into(),
                            strict_auto_review: response.strict_auto_review.then_some(true),
                        })
                        .map_err(|err| {
                            format!("failed to serialize permissions approval response: {err}")
                        })?,
                    })
                })
                .transpose()?,
            AppCommand::UserInputAnswer { id, response } => self
                .user_inputs
                .remove(&(thread_id.clone(), id.clone()))
                .map(|pending| {
                    Ok::<PendingResolution, String>(PendingResolution {
                        request: pending.request,
                        history: Some(Box::new(history_cell::RequestUserInputResultCell {
                            questions: pending.questions,
                            answers: response.answers.clone(),
                            interrupted: false,
                        })),
                        result: serde_json::to_value(response).map_err(|err| {
                            format!("failed to serialize request_user_input response: {err}")
                        })?,
                    })
                })
                .transpose()?,
            AppCommand::ResolveElicitation {
                server_name,
                request_id,
                decision,
                content,
                meta,
            } => self
                .mcp_requests
                .remove(&McpRequestKey {
                    thread_id: thread_id.clone(),
                    server_name: server_name.to_string(),
                    request_id: request_id.clone(),
                })
                .map(|request| {
                    Ok::<PendingResolution, String>(PendingResolution {
                        request,
                        history: None,
                        result: serde_json::to_value(McpServerElicitationRequestResponse {
                            action: *decision,
                            content: content.clone(),
                            meta: meta.clone(),
                        })
                        .map_err(|err| {
                            format!("failed to serialize MCP elicitation response: {err}")
                        })?,
                    })
                })
                .transpose()?,
            _ => None,
        };
        Ok(resolution)
    }

    pub(super) fn resolve_notification(
        &mut self,
        thread_id: &str,
        request_id: &AppServerRequestId,
    ) -> Option<ResolvedThreadAppServerRequest> {
        let thread_id = Self::canonical_thread_id(thread_id);
        if let Some(key) = self.exec_approvals.iter().find_map(|(key, value)| {
            (key.0 == thread_id && &value.request_id == request_id).then(|| key.clone())
        }) {
            self.exec_approvals.remove(&key);
            return Some(ResolvedThreadAppServerRequest {
                thread_id: key.0.clone(),
                request: ResolvedAppServerRequest::ExecApproval {
                    thread_id: key.0,
                    id: key.1,
                },
            });
        }

        if let Some(key) = self.file_change_approvals.iter().find_map(|(key, value)| {
            (key.0 == thread_id && &value.request_id == request_id).then(|| key.clone())
        }) {
            self.file_change_approvals.remove(&key);
            return Some(ResolvedThreadAppServerRequest {
                thread_id: key.0.clone(),
                request: ResolvedAppServerRequest::FileChangeApproval {
                    thread_id: key.0,
                    id: key.1,
                },
            });
        }

        let key = (thread_id.clone(), request_id.clone());
        if self.permissions_approvals.remove(&key).is_some() {
            return Some(ResolvedThreadAppServerRequest {
                thread_id: thread_id.clone(),
                request: ResolvedAppServerRequest::PermissionsApproval {
                    thread_id,
                    request_id: request_id.clone(),
                },
            });
        }

        if self.user_inputs.remove(&key).is_some() {
            return Some(ResolvedThreadAppServerRequest {
                thread_id,
                request: ResolvedAppServerRequest::UserInput {
                    request_id: request_id.clone(),
                },
            });
        }

        if let Some(key) = self.mcp_requests.iter().find_map(|(key, value)| {
            (key.thread_id == thread_id && &value.request_id == request_id).then(|| key.clone())
        }) {
            self.mcp_requests.remove(&key);
            self.user_verification
                .remove(&key.thread_id, &key.server_name, &key.request_id);
            return Some(ResolvedThreadAppServerRequest {
                thread_id: key.thread_id,
                request: ResolvedAppServerRequest::McpElicitation {
                    server_name: key.server_name,
                    request_id: key.request_id,
                },
            });
        }

        None
    }

    pub(super) fn contains_server_request(&self, request: &ServerRequest) -> bool {
        matches!(request, ServerRequest::ChatgptAuthTokensRefresh { .. })
            || self.pending_request(request).is_some()
    }

    fn pending_request(&self, request: &ServerRequest) -> Option<&PendingServerRequest> {
        match request {
            ServerRequest::CommandExecutionRequestApproval { request_id, params } => {
                let approval_id = params.approval_id.as_ref().unwrap_or(&params.item_id);
                self.exec_approvals
                    .get(&(
                        Self::canonical_thread_id(&params.thread_id),
                        approval_id.clone(),
                    ))
                    .filter(|pending| &pending.request_id == request_id)
            }
            ServerRequest::FileChangeRequestApproval { request_id, params } => self
                .file_change_approvals
                .get(&(
                    Self::canonical_thread_id(&params.thread_id),
                    params.item_id.clone(),
                ))
                .filter(|pending| &pending.request_id == request_id),
            ServerRequest::PermissionsRequestApproval { request_id, params } => {
                self.permissions_approvals.get(&(
                    Self::canonical_thread_id(&params.thread_id),
                    request_id.clone(),
                ))
            }
            ServerRequest::ToolRequestUserInput { request_id, params } => self
                .user_inputs
                .get(&(
                    Self::canonical_thread_id(&params.thread_id),
                    request_id.clone(),
                ))
                .map(|pending| &pending.request),
            ServerRequest::McpServerElicitationRequest { request_id, params } => {
                self.mcp_requests.get(&McpRequestKey {
                    thread_id: Self::canonical_thread_id(&params.thread_id),
                    server_name: params.server_name.clone(),
                    request_id: request_id.clone(),
                })
            }
            ServerRequest::ChatgptAuthTokensRefresh { .. } => None,
            ServerRequest::DynamicToolCall { .. }
            | ServerRequest::AttestationGenerate { .. }
            | ServerRequest::ApplyPatchApproval { .. }
            | ServerRequest::ExecCommandApproval { .. } => None,
        }
    }

    pub(in crate::app) fn buffered_request(
        &self,
        request: ServerRequest,
    ) -> Option<BufferedServerRequest> {
        let reply = self.pending_request(&request)?.reply.clone()?;
        Some(BufferedServerRequest { request, reply })
    }
}

#[derive(Debug)]
struct PendingUserInputRequest {
    questions: Vec<ToolRequestUserInputQuestion>,
    request: PendingServerRequest,
}

#[derive(Debug)]
pub(in crate::app) struct PendingServerRequest {
    pub(in crate::app) request_id: AppServerRequestId,
    pub(in crate::app) reply: Option<AppServerReplyHandle>,
}

pub(in crate::app) struct PendingResolution {
    pub(in crate::app) request: PendingServerRequest,
    pub(in crate::app) result: serde_json::Value,
    /// Only publish the decision after the original connection accepts the reply.
    pub(in crate::app) history: Option<Box<dyn history_cell::HistoryCell>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct McpRequestKey {
    thread_id: String,
    server_name: String,
    request_id: AppServerRequestId,
}


#[cfg(test)]
#[path = "retained_reply_tests.rs"]
mod retained_reply_tests;
