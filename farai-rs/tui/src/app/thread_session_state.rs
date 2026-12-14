use super::App;
use crate::session_state::ThreadSessionState;
use farai_app_server_protocol::AskForApproval;
use farai_app_server_protocol::Thread;
use farai_protocol::ThreadId;
use farai_protocol::models::ActivePermissionProfile;
use farai_protocol::models::PermissionProfile;

impl App {
    pub(super) fn root_channel(&self) -> Option<&super::ThreadEventChannel> {
        let root = self.task_root?;
        self.check_thread_owner(root).ok()?;
        self.threads.thread_event_channels.get(&root.thread_id)
    }

    pub(super) async fn root_session(&self) -> Option<ThreadSessionState> {
        self.root_channel()?.store.lock().await.session.clone()
    }

    pub(super) async fn sync_active_thread_service_tier_to_cached_session(&mut self) {
        if let Some(channel) = self.active_thread_channel()
            && let Some(session) = channel.store.lock().await.session.as_mut()
        {
            session.service_tier = self.chat_widget.current_service_tier().map(str::to_string);
        }
    }

    pub(super) async fn sync_active_thread_permission_settings_to_cached_session(&mut self) {
        if let Some(channel) = self.active_thread_channel()
            && let Some(session) = channel.store.lock().await.session.as_mut()
        {
            let permissions = &self.chat_widget.config_ref().permissions;
            session.approval_policy =
                AskForApproval::from(self.config.permissions.approval_policy.value());
            session.approvals_reviewer = self.config.approvals_reviewer;
            session.permission_profile = permissions.permission_profile().clone();
            session.active_permission_profile = permissions.active_permission_profile();
        }
    }

    pub(super) async fn session_state_for_thread_read(
        &self,
        thread_id: ThreadId,
        thread: &Thread,
        cwd: Option<farai_utils_path_uri::PathUri>,
    ) -> ThreadSessionState {
        let permission_profile = self.current_permission_profile();
        let active_permission_profile = self.current_active_permission_profile();
        let mut session = if let Some(mut session) = self.root_session().await {
            session.read_only_history = true;
            if session.thread_id != thread_id {
                // `thread/read` does not include all thread settings, so do not carry
                // thread-scoped state from the currently active session.
                session.thread_settings_confirmed = false;
                session.confirmed_permissions = None;
                session.default_environment_cwd = None;
                session.collaboration_mode = None;
                session.daybreak_enabled = false;
            }
            session
        } else {
            ThreadSessionState {
                read_only_history: true,
                thread_settings_confirmed: false,
                confirmed_permissions: None,
                default_environment_cwd: None,
                daybreak_enabled: false,
                windows_sandbox_host: crate::app::WindowsSandboxHost::Local,
                thread_id,
                forked_from_id: None,
                fork_parent_title: None,
                thread_name: None,
                model: self.chat_widget.current_model().to_string(),
                model_provider_id: self.config.model_provider_id.clone(),
                service_tier: self.chat_widget.current_service_tier().map(str::to_string),
                approval_policy: AskForApproval::from(
                    self.config.permissions.approval_policy.value(),
                ),
                approvals_reviewer: self.config.approvals_reviewer,
                permission_profile: permission_profile.clone(),
                active_permission_profile: active_permission_profile.clone(),
                cwd: cwd
                    .clone()
                    .unwrap_or_else(|| self.config.cwd.clone().into()),
                runtime_workspace_roots: self
                    .config
                    .workspace_roots
                    .iter()
                    .map(farai_utils_path_uri::PathUri::from_abs_path)
                    .collect(),
                instruction_source_paths: Vec::new(),
                reasoning_effort: self.chat_widget.current_reasoning_effort(),
                collaboration_mode: None,
                message_history: None,
                network_proxy: None,
                rollout_path: thread.path.clone(),
            }
        };
        if let Some(environments) = &thread.environments {
            session.default_environment_cwd =
                crate::session_state::default_environment_cwd(environments);
        }
        session.windows_sandbox_host =
            crate::windows_sandbox::host_from_environments(thread.environments.as_deref());
        session.thread_id = thread_id;
        session.set_fork_parent(thread.forked_from_id.as_deref());
        session.daybreak_enabled = thread.daybreak_enabled.unwrap_or(false);
        session.thread_name = thread.name.clone();
        session.model_provider_id = thread.model_provider.clone();
        if let Some(cwd) = cwd {
            session.set_cwd_retargeting_implicit_runtime_workspace_root(cwd);
        }
        session.permission_profile = permission_profile;
        session.active_permission_profile = active_permission_profile;
        session.instruction_source_paths = Vec::new();
        session.rollout_path = thread.path.clone();
        if let Some(model) = &thread.model {
            session.model = model.clone();
        } else if thread.path.is_some() {
            session.model.clear();
        }
        session.message_history = None;
        session
    }

    fn current_permission_profile(&self) -> PermissionProfile {
        self.chat_widget
            .config_ref()
            .permissions
            .permission_profile()
            .clone()
    }

    fn current_active_permission_profile(&self) -> Option<ActivePermissionProfile> {
        self.chat_widget
            .config_ref()
            .permissions
            .active_permission_profile()
    }
}

