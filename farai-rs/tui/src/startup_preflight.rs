//! Conservative authentication checks that run before the provisional composer appears.
//!
//! Existing configuration, daemon, or authentication state keeps the composer visible.

use std::ffi::OsString;
use std::io;
use std::path::Path;

use farai_utils_absolute_path::AbsolutePathBuf;

/// Hide the composer when the default file-backed account cannot already be authenticated.
#[cfg(not(feature = "local-harness"))]
pub(super) fn should_delay_startup_composer_for_first_login(
    farai_home: &Path,
    system_config_path: io::Result<AbsolutePathBuf>,
    managed_configuration: impl FnOnce() -> io::Result<bool>,
    environment_variable: impl Fn(&str) -> Option<OsString>,
) -> bool {
    // There is no OpenAI login onboarding in this build, so the composer never waits for it.
    let _ = (
        farai_home,
        system_config_path,
        managed_configuration,
        environment_variable,
    );
    false
}

/// Hide the composer when the default file-backed account cannot already be authenticated.
#[cfg(feature = "local-harness")]
pub(super) fn should_delay_startup_composer_for_first_login(
    farai_home: &Path,
    system_config_path: io::Result<AbsolutePathBuf>,
    managed_configuration: impl FnOnce() -> io::Result<bool>,
    environment_variable: impl Fn(&str) -> Option<OsString>,
) -> bool {
    if environment_variable(farai_login::CODEX_ACCESS_TOKEN_ENV_VAR).is_some_and(|credential| {
        credential
            .to_str()
            .is_some_and(|value| !value.trim().is_empty())
    }) {
        return false;
    }

    let Ok(system_config_path) = system_config_path else {
        return false;
    };
    if !matches!(system_config_path.as_path().try_exists(), Ok(false)) {
        return false;
    }

    match std::fs::metadata(farai_home) {
        Ok(metadata) if !metadata.is_dir() => return false,
        Ok(_) => {
            // With file auth as the default, auth.json is a hint of existing credentials.
            // An existing config.toml may select keyring storage, which need not create
            // auth.json. Keep the composer visible when any of these files exists;
            // the normal account lookup decides whether sign-in is required.
            for state_file in ["auth.json", "config.toml", "environments.toml"] {
                if !matches!(farai_home.join(state_file).try_exists(), Ok(false)) {
                    return false;
                }
            }

            let Ok(daemon_socket) =
                farai_app_server_client::app_server_control_socket_path(farai_home)
            else {
                return false;
            };
            if !matches!(daemon_socket.as_path().try_exists(), Ok(false)) {
                return false;
            }
        }
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && matches!(farai_home.try_exists(), Ok(false)) => {}
        Err(_) => return false,
    }

    matches!(managed_configuration(), Ok(false))
}

#[cfg(test)]
#[path = "startup_preflight_tests.rs"]
mod tests;
