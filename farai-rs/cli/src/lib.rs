pub mod connect;
pub mod platform_cmds;
pub mod runner_cmds;

#[cfg(feature = "local-harness")]
pub mod cloud_config;
#[cfg(feature = "local-harness")]
pub(crate) mod debug_sandbox;
#[cfg(feature = "local-harness")]
mod exit_status;
#[cfg(feature = "local-harness")]
pub(crate) mod login;
#[cfg(all(
    feature = "local-harness",
    any(target_os = "linux", target_os = "macos")
))]
pub mod shared_sandbox_launcher;

#[cfg(feature = "local-harness")]
use clap::Args;
#[cfg(feature = "local-harness")]
use clap::Parser;
#[cfg(feature = "local-harness")]
use farai_utils_absolute_path::AbsolutePathBuf;
#[cfg(feature = "local-harness")]
use farai_utils_cli::CliConfigOverrides;
#[cfg(feature = "local-harness")]
use farai_utils_cli::ProfileV2Name;
#[cfg(feature = "local-harness")]
use std::path::PathBuf;

#[cfg(feature = "local-harness")]
pub use debug_sandbox::run_command_under_linux_sandbox;
#[cfg(feature = "local-harness")]
pub use debug_sandbox::run_command_under_seatbelt;
#[cfg(feature = "local-harness")]
pub use debug_sandbox::run_command_under_windows_sandbox;
#[cfg(feature = "local-harness")]
pub use login::read_access_token_from_stdin;
#[cfg(feature = "local-harness")]
pub use login::read_api_key_from_stdin;
#[cfg(feature = "local-harness")]
pub use login::run_login_status;
#[cfg(feature = "local-harness")]
pub use login::run_login_with_access_token;
#[cfg(feature = "local-harness")]
pub use login::run_login_with_api_key;
#[cfg(feature = "local-harness")]
pub use login::run_login_with_browser;
#[cfg(feature = "local-harness")]
pub use login::run_login_with_device_code;
#[cfg(feature = "local-harness")]
pub use login::run_login_with_device_code_fallback_to_browser;
#[cfg(feature = "local-harness")]
pub use login::run_logout;

#[derive(Debug, Default, Args)]
#[cfg(feature = "local-harness")]
pub struct SandboxStateArgs {
    /// Opaque JSON value from `farai/sandbox-state` to apply directly.
    #[arg(
        long = "sandbox-state-json",
        value_name = "JSON",
        conflicts_with_all = ["permissions_profile", "cwd", "include_managed_config"]
    )]
    pub sandbox_state_json: Option<String>,

    /// Add a readable root to the supplied sandbox state. Repeat for multiple roots.
    #[arg(
        long,
        requires = "sandbox_state_json",
        value_parser = parse_absolute_path
    )]
    pub sandbox_state_readable_root: Vec<AbsolutePathBuf>,

    /// Disable direct network access in the supplied sandbox state.
    #[arg(long, requires = "sandbox_state_json", default_value_t = false)]
    pub sandbox_state_disable_network: bool,
}

// These command structs share common sandbox options, but remain separate
// because each host backend has a slightly different option surface.
#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
pub struct SeatbeltCommand {
    #[command(flatten)]
    pub sandbox_state: SandboxStateArgs,

    /// Named permissions profile to apply from the active configuration stack.
    #[arg(
        long = "permission-profile",
        alias = "permissions-profile",
        short = 'P',
        value_name = "NAME"
    )]
    pub permissions_profile: Option<String>,

    /// Layer $FARAI_HOME/<name>.config.toml on top of the base user config.
    #[arg(long = "profile", short = 'p')]
    pub config_profile: Option<ProfileV2Name>,

    /// Working directory used for profile resolution and command execution.
    #[arg(
        short = 'C',
        long = "cd",
        value_name = "DIR",
        requires = "permissions_profile"
    )]
    pub cwd: Option<PathBuf>,

    /// Include managed requirements while resolving an explicit permissions profile.
    #[arg(
        long = "include-managed-config",
        default_value_t = false,
        requires = "permissions_profile"
    )]
    pub include_managed_config: bool,

    /// Allow the sandboxed command to bind/connect AF_UNIX sockets rooted at this path. Relative paths are resolved against the current directory. Repeat to allow multiple paths.
    #[arg(long = "allow-unix-socket", value_parser = parse_absolute_path)]
    pub allow_unix_sockets: Vec<AbsolutePathBuf>,

    /// While the command runs, capture macOS sandbox denials via `log stream` and print them after exit
    #[arg(long = "log-denials", default_value_t = false)]
    pub log_denials: bool,

    #[clap(skip)]
    pub config_overrides: CliConfigOverrides,

    /// Full command args to run under seatbelt.
    #[arg(trailing_var_arg = true)]
    pub command: Vec<String>,
}

#[cfg(feature = "local-harness")]
fn parse_absolute_path(raw: &str) -> Result<AbsolutePathBuf, String> {
    AbsolutePathBuf::relative_to_current_dir(raw)
        .map_err(|err| format!("invalid path {raw}: {err}"))
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
pub struct LinuxSandboxCommand {
    /// Route outbound TCP through the managed SOCKS proxy.
    #[arg(long)]
    pub transparent_tcp: bool,

    #[command(flatten)]
    pub sandbox_state: SandboxStateArgs,

    /// Named permissions profile to apply from the active configuration stack.
    #[arg(
        long = "permission-profile",
        alias = "permissions-profile",
        short = 'P',
        value_name = "NAME"
    )]
    pub permissions_profile: Option<String>,

    /// Layer $FARAI_HOME/<name>.config.toml on top of the base user config.
    #[arg(long = "profile", short = 'p')]
    pub config_profile: Option<ProfileV2Name>,

    /// Working directory used for profile resolution and command execution.
    #[arg(
        short = 'C',
        long = "cd",
        value_name = "DIR",
        requires = "permissions_profile"
    )]
    pub cwd: Option<PathBuf>,

    /// Include managed requirements while resolving an explicit permissions profile.
    #[arg(
        long = "include-managed-config",
        default_value_t = false,
        requires = "permissions_profile"
    )]
    pub include_managed_config: bool,

    #[clap(skip)]
    pub config_overrides: CliConfigOverrides,

    /// Full command args to run under the Linux sandbox.
    #[arg(trailing_var_arg = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
pub struct WindowsCommand {
    #[command(flatten)]
    pub sandbox_state: SandboxStateArgs,

    /// Named permissions profile to apply from the active configuration stack.
    #[arg(
        long = "permission-profile",
        alias = "permissions-profile",
        short = 'P',
        value_name = "NAME"
    )]
    pub permissions_profile: Option<String>,

    /// Layer $FARAI_HOME/<name>.config.toml on top of the base user config.
    #[arg(long = "profile", short = 'p')]
    pub config_profile: Option<ProfileV2Name>,

    /// Working directory used for profile resolution and command execution.
    #[arg(
        short = 'C',
        long = "cd",
        value_name = "DIR",
        requires = "permissions_profile"
    )]
    pub cwd: Option<PathBuf>,

    /// Include managed requirements while resolving an explicit permissions profile.
    #[arg(
        long = "include-managed-config",
        default_value_t = false,
        requires = "permissions_profile"
    )]
    pub include_managed_config: bool,

    #[clap(skip)]
    pub config_overrides: CliConfigOverrides,

    /// Full command args to run under Windows restricted token sandbox.
    #[arg(trailing_var_arg = true)]
    pub command: Vec<String>,
}
