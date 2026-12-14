use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;

#[cfg(windows)]
use anyhow::Context;
use anyhow::Result;
use farai_protocol::config_types::WindowsSandboxLevel;
use farai_protocol::models::PermissionProfile;
use farai_utils_absolute_path::AbsolutePathBuf;
use farai_utils_pty::SpawnedProcess;
use farai_utils_pty::TerminalSize;

use crate::SandboxType;
use crate::WindowsSandboxFilesystemOverrides;
use crate::WindowsSandboxProxySettingsMode;
use crate::terminal_queries::respond_to_terminal_queries;

/// Terminal and standard I/O options for a prepared command.
pub struct SpawnOptions<'a> {
    pub tty: bool,
    pub stdin_open: bool,
    pub inherited_fds: farai_utils_pty::ChildFds<'a>,
}

/// Windows-specific inputs for an executor-native process spawn.
// TODO(anp): Reconcile the Windows backend copy with the supplied sandbox
// context (TurnEnvironment::sandbox_context for turns), preserving this launch snapshot.
pub struct WindowsSandboxSpawnRequest<'a> {
    pub permission_profile: &'a PermissionProfile,
    pub workspace_roots: &'a [AbsolutePathBuf],
    pub windows_sandbox_level: WindowsSandboxLevel,
    pub proxy_enforced: bool,
    pub network_proxy_restricting_sid: Option<&'a str>,
    pub proxy_settings_mode: WindowsSandboxProxySettingsMode,
    pub filesystem_overrides: Option<&'a WindowsSandboxFilesystemOverrides>,
}

/// Executor-native process launch request shared by local and exec-server execution.
pub struct SpawnRequest<'a> {
    pub program: &'a OsStr,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a HashMap<String, String>,
    pub arg0: &'a Option<String>,
    pub sandbox: SandboxType,
    pub windows_sandbox: Option<WindowsSandboxSpawnRequest<'a>>,
    pub tty: bool,
    pub stdin_open: bool,
    pub inherited_fds: farai_utils_pty::ChildFds<'a>,
}

/// Spawn a process using the backend selected by the prepared sandbox request.
#[tracing::instrument(name = "farai.process.spawn", skip_all)]
pub async fn spawn_process(request: SpawnRequest<'_>) -> Result<SpawnedProcess> {
    let tty = request.tty;
    let finish_spawn = |spawned| {
        if tty {
            respond_to_terminal_queries(spawned)
        } else {
            spawned
        }
    };

    if request.sandbox == SandboxType::WindowsRestrictedToken {
        #[cfg(target_os = "windows")]
        {
            let windows = request
                .windows_sandbox
                .context("missing Windows sandbox spawn request")?;
            let farai_home = farai_utils_home_dir::find_codex_home()
                .context("windows sandbox: failed to resolve farai_home")?;
            let empty_paths = &[];
            let overrides = windows.filesystem_overrides;

            return farai_windows_sandbox::spawn_windows_sandbox_session_for_level(
                farai_windows_sandbox::WindowsSandboxSessionRequest {
                    permission_profile: windows.permission_profile,
                    workspace_roots: windows.workspace_roots,
                    farai_home: farai_home.as_path(),
                    command: std::iter::once(
                        request
                            .program
                            .to_str()
                            .context("Windows sandbox program path is not UTF-8")?
                            .to_owned(),
                    )
                    .chain(request.args.iter().cloned())
                    .collect(),
                    cwd: request.cwd,
                    env_map: request.env.clone(),
                    windows_sandbox_level: windows.windows_sandbox_level,
                    proxy_enforced: windows.proxy_enforced,
                    network_proxy_restricting_sid: windows
                        .network_proxy_restricting_sid
                        .map(str::to_owned),
                    proxy_settings_mode: windows.proxy_settings_mode,
                    timeout_ms: None,
                    read_roots_override: overrides
                        .and_then(|value| value.read_roots_override.as_deref()),
                    read_roots_include_platform_defaults: overrides
                        .is_some_and(|value| value.read_roots_include_platform_defaults),
                    write_roots_override: overrides
                        .and_then(|value| value.write_roots_override.as_deref()),
                    deny_read_paths_override: overrides.map_or(empty_paths, |value| {
                        value.additional_deny_read_paths.as_slice()
                    }),
                    deny_write_paths_override: overrides.map_or(empty_paths, |value| {
                        value.additional_deny_write_paths.as_slice()
                    }),
                    tty: request.tty,
                    stdin_open: request.stdin_open,
                },
            )
            .await
            .map(finish_spawn);
        }

        #[cfg(not(target_os = "windows"))]
        anyhow::bail!("Windows sandbox process spawn is unavailable on this platform");
    }

    let spawned = if tty {
        farai_utils_pty::pty::spawn_process(
            request.program,
            request.args,
            request.cwd,
            request.env,
            request.arg0,
            TerminalSize::default(),
            request.inherited_fds,
        )
        .await
    } else if request.stdin_open {
        farai_utils_pty::pipe::spawn_process(
            request.program,
            request.args,
            request.cwd,
            request.env,
            request.arg0,
            request.inherited_fds.as_slice(),
        )
        .await
    } else {
        farai_utils_pty::pipe::spawn_process_no_stdin(
            request.program,
            request.args,
            request.cwd,
            request.env,
            request.arg0,
            request.inherited_fds.as_slice(),
        )
        .await
    };
    spawned.map(finish_spawn)
}
