//! Narrow conversion helpers for approval-related app-server payloads.
//!
//! The TUI mostly keeps app-server approval types intact. These helpers cover
//! the remaining cases where the UI consumes a private file-change display
//! model or needs to translate a granted permission response for outbound
//! submission. Server labels include registration scope without changing routing names.

use crate::diff_model::FileChange;
use farai_app_server_protocol::AdditionalNetworkPermissions;
use farai_app_server_protocol::FileUpdateChange;
use farai_app_server_protocol::GrantedPermissionProfile;
use farai_app_server_protocol::PatchChangeKind;
use farai_protocol::request_permissions::RequestPermissionProfile as CoreRequestPermissionProfile;
use std::collections::HashMap;
use std::path::PathBuf;

pub(crate) fn mcp_server_label(server_name: &str, environment_id: Option<&str>) -> String {
    match environment_id {
        Some(environment_id) => format!("{server_name} (environment {environment_id})"),
        None => server_name.to_string(),
    }
}

pub(crate) fn granted_permission_profile_from_request(
    value: CoreRequestPermissionProfile,
) -> GrantedPermissionProfile {
    GrantedPermissionProfile {
        network: value.network.map(|network| AdditionalNetworkPermissions {
            enabled: network.enabled,
        }),
        file_system: value.file_system.map(Into::into),
    }
}

pub(crate) fn file_update_changes_to_display(
    changes: Vec<FileUpdateChange>,
) -> HashMap<PathBuf, FileChange> {
    changes
        .into_iter()
        .map(|mut change| {
            let path = PathBuf::from(change.path);
            let file_change = match change.kind {
                PatchChangeKind::Add => FileChange::Add {
                    content: change.diff,
                },
                PatchChangeKind::Delete => FileChange::Delete {
                    content: change.diff,
                },
                PatchChangeKind::Update { move_path } => {
                    if let Some(path) = &move_path
                        && let Some(diff) = change
                            .diff
                            .strip_suffix(&format!("\n\nMoved to: {}", path.display()))
                    {
                        change.diff.truncate(diff.len());
                    }
                    FileChange::Update {
                        unified_diff: change.diff,
                        move_path,
                    }
                }
            };
            (path, file_change)
        })
        .collect()
}

