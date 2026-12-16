use clap::Args;
use clap::CommandFactory;
use clap::Parser;
use clap_complete::Shell;
use clap_complete::generate;
#[cfg(feature = "local-harness")]
use farai_app_server_daemon::BootstrapOptions as AppServerBootstrapOptions;
#[cfg(feature = "local-harness")]
use farai_app_server_daemon::LifecycleCommand as AppServerLifecycleCommand;
#[cfg(feature = "local-harness")]
use farai_app_server_daemon::RemoteControlMode as AppServerRemoteControlMode;
use farai_arg0::Arg0DispatchPaths;
use farai_arg0::arg0_dispatch_or_else;
#[cfg(feature = "local-harness")]
use farai_cli::cloud_config;
#[cfg(feature = "local-harness")]
use farai_cli::read_access_token_from_stdin;
#[cfg(feature = "local-harness")]
use farai_cli::read_api_key_from_stdin;
#[cfg(feature = "local-harness")]
use farai_cli::run_login_status;
#[cfg(feature = "local-harness")]
use farai_cli::run_login_with_access_token;
#[cfg(feature = "local-harness")]
use farai_cli::run_login_with_api_key;
#[cfg(feature = "local-harness")]
use farai_cli::run_login_with_browser;
#[cfg(feature = "local-harness")]
use farai_cli::run_login_with_device_code;
#[cfg(feature = "local-harness")]
use farai_cli::run_logout;
use farai_exec::Cli as ExecCli;
use farai_exec::Command as ExecCommand;
#[cfg(feature = "local-harness")]
use farai_exec::ReviewArgs;
use farai_execpolicy::ExecPolicyCheckCommand;
#[cfg(feature = "local-harness")]
use farai_responses_api_proxy::Args as ResponsesApiProxyArgs;
#[cfg(feature = "local-harness")]
use farai_rollout_trace::REDUCED_STATE_FILE_NAME;
#[cfg(feature = "local-harness")]
use farai_rollout_trace::replay_bundle;
#[cfg(feature = "local-harness")]
use farai_state::StateRuntime;
use farai_tui::AppExitInfo;
use farai_tui::Cli as TuiCli;
use farai_tui::ExitReason;
use farai_tui::UpdateAction;
use farai_tui::resolve_remote_endpoint;
use farai_utils_absolute_path::AbsolutePathBuf;
use farai_utils_cli::CliConfigOverrides;
use farai_utils_cli::ProfileV2Name;
use farai_utils_cli::SharedCliOptions;
#[cfg(feature = "local-harness")]
use std::collections::HashSet;
use std::io::IsTerminal;
use std::io::Write;
use std::path::PathBuf;
#[cfg(feature = "local-harness")]
use std::sync::Arc;

#[cfg(all(
    target_os = "linux",
    target_env = "musl",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(all(
    feature = "local-harness",
    any(target_os = "macos", target_os = "windows")
))]
mod app_cmd;
#[cfg(feature = "local-harness")]
mod app_server_proxy;
mod config_override_args;
#[cfg(feature = "local-harness")]
mod daemon_install;
#[cfg(feature = "local-harness")]
mod daemon_telemetry;
#[cfg(all(
    feature = "local-harness",
    any(target_os = "macos", target_os = "windows")
))]
mod desktop_app;
#[cfg(feature = "local-harness")]
mod doctor;
#[cfg(test)]
#[path = "exec_args_tests.rs"]
mod exec_args_tests;
#[cfg(all(test, feature = "local-harness"))]
#[path = "exec_server_args_tests.rs"]
mod exec_server_args_tests;
#[cfg(feature = "local-harness")]
mod mcp_cmd;
#[cfg(feature = "local-harness")]
mod mcp_login;
#[cfg(feature = "local-harness")]
mod migrate_nfs_db;
#[cfg(feature = "local-harness")]
mod migrate_rollouts;
mod queue_cmd;
#[cfg(feature = "local-harness")]
mod remote_control_cmd;
#[cfg(all(feature = "local-harness", target_os = "windows"))]
mod sandbox_setup;
#[cfg(feature = "local-harness")]
mod sandbox_uninstall;
#[cfg(feature = "local-harness")]
mod state_db_recovery;
#[cfg(not(windows))]
mod wsl_paths;

#[cfg(feature = "local-harness")]
use crate::mcp_cmd::McpCli;
use crate::queue_cmd::QueueCommand;
#[cfg(feature = "local-harness")]
use crate::remote_control_cmd::RemoteControlCommand;
#[cfg(feature = "local-harness")]
use doctor::DoctorCommand;
#[cfg(feature = "local-harness")]
use farai_exec_server_cli::ExecServerCommand;
#[cfg(feature = "local-harness")]
use state_db_recovery as local_state_db;

#[cfg(feature = "local-harness")]
use farai_config::LoaderOverrides;
#[cfg(feature = "local-harness")]
use farai_core::build_models_manager;
#[cfg(feature = "local-harness")]
use farai_core::config::Config;
#[cfg(feature = "local-harness")]
use farai_core::config::ConfigBuilder;
#[cfg(feature = "local-harness")]
use farai_core::config::ConfigOverrides;
#[cfg(feature = "local-harness")]
use farai_core::config::edit::ConfigEditsBuilder;
#[cfg(feature = "local-harness")]
use farai_core::config::find_codex_home;
#[cfg(feature = "local-harness")]
use farai_core::config::resolve_profile_v2_config_path;
#[cfg(feature = "local-harness")]
use farai_features::FEATURES;
#[cfg(feature = "local-harness")]
use farai_features::Stage;
use farai_features::is_known_feature_key;
#[cfg(feature = "local-harness")]
use farai_home::CodexHomeUserInstructionsProvider;
#[cfg(feature = "local-harness")]
use farai_login::AuthManager;
#[cfg(feature = "local-harness")]
use farai_memories_write::clear_memory_roots_contents;
#[cfg(feature = "local-harness")]
use farai_models_manager::bundled_models_response;
#[cfg(feature = "local-harness")]
use farai_models_manager::manager::RefreshStrategy;
#[cfg(feature = "local-harness")]
use farai_protocol::protocol::AskForApproval;
#[cfg(feature = "local-harness")]
use farai_protocol::user_input::UserInput;

/// farai
///
/// If no subcommand is specified, options will be forwarded to the interactive CLI.
#[derive(Debug, Parser)]
#[clap(
    name = "farai",
    author,
    version,
    // If a sub‑command is given, ignore requirements of the default args.
    subcommand_negates_reqs = true,
    // The executable is sometimes invoked via a platform‑specific name like
    // `farai-x86_64-unknown-linux-musl`, but the help output should always use
    // the generic `farai` command name that users run.
    bin_name = "farai",
    override_usage = "farai [OPTIONS] [PROMPT]\n       farai [OPTIONS] <COMMAND> [ARGS]"
)]
struct MultitoolCli {
    #[clap(flatten)]
    pub config_overrides: CliConfigOverrides,

    #[clap(flatten)]
    pub feature_toggles: FeatureToggles,

    #[clap(flatten)]
    remote: InteractiveRemoteOptions,

    #[clap(flatten)]
    interactive: TuiCli,

    #[clap(subcommand)]
    subcommand: Option<Subcommand>,
}

#[derive(Debug, clap::Subcommand)]
enum Subcommand {
    /// Open the agent command center to browse and switch sessions.
    #[clap(hide = true)]
    Agents(AgentsCommand),

    /// Run farai non-interactively.
    #[clap(visible_alias = "e")]
    Exec(ExecCli),

    /// Run a code review non-interactively.
    #[cfg(feature = "local-harness")]
    Review(ReviewCommand),

    /// Manage login.
    #[cfg(feature = "local-harness")]
    Login(LoginCommand),

    /// Remove stored authentication credentials.
    #[cfg(feature = "local-harness")]
    Logout(LogoutCommand),

    /// Manage the farai platform account, projects, and sessions.
    #[cfg(feature = "local-harness")]
    Platform(PlatformCommand),

    /// Log in to the farai platform.
    #[cfg(not(feature = "local-harness"))]
    Login(PlatformLoginCommand),

    /// Log out of the farai platform and revoke stored credentials.
    #[cfg(not(feature = "local-harness"))]
    Logout,

    /// Show the logged-in platform user and org memberships.
    #[cfg(not(feature = "local-harness"))]
    Whoami,

    /// Manage platform projects.
    #[cfg(not(feature = "local-harness"))]
    Projects(PlatformProjectsCommand),

    /// Manage platform sessions.
    #[cfg(not(feature = "local-harness"))]
    Sessions(PlatformSessionsCommand),

    /// Pair and run this machine as a local runner (ADR 0010).
    #[cfg(not(feature = "local-harness"))]
    Runner(RunnerCommand),

    /// Pair and run this machine as a local runner (ADR 0010).
    #[cfg(feature = "local-harness")]
    Runner(RunnerCommand),

    /// Manage external MCP servers for farai.
    #[cfg(feature = "local-harness")]
    Mcp(McpCli),

    /// [experimental] Run the app server or related tooling.
    #[cfg(feature = "local-harness")]
    AppServer(AppServerCommand),

    /// [experimental] Manage the app-server daemon with remote control enabled.
    #[clap(hide = true)]
    #[cfg(feature = "local-harness")]
    RemoteControl(RemoteControlCommand),

    /// Launch the Desktop app (opens the app installer if missing).
    #[cfg(all(
        feature = "local-harness",
        any(target_os = "macos", target_os = "windows")
    ))]
    #[clap(hide = true)]
    App(app_cmd::AppCommand),

    /// Generate shell completion scripts.
    Completion(CompletionCommand),

    /// Diagnose local farai installation, config, auth, and runtime health.
    #[cfg(feature = "local-harness")]
    Doctor(DoctorCommand),

    /// Run commands within a farai-provided sandbox.
    #[cfg(feature = "local-harness")]
    Sandbox(SandboxCommand),

    /// Debugging tools.
    #[cfg(feature = "local-harness")]
    Debug(DebugCommand),

    /// Execpolicy tooling.
    #[clap(hide = true)]
    Execpolicy(ExecpolicyCommand),

    /// Resume a previous interactive session (picker by default; use --last to continue the most recent).
    Resume(ResumeCommand),

    /// Queue a message for an existing session.
    Queue(QueueCommand),

    /// Archive a saved session by id or session name.
    Archive(SessionArchiveCommand),

    /// Permanently delete a saved session by id or session name.
    Delete(DeleteCommand),

    /// Inspect or migrate legacy local sessions to paginated thread history.
    #[cfg(feature = "local-harness")]
    MigrateRollouts(migrate_rollouts::MigrateRolloutsCommand),

    /// [experimental] Migrate configured SQLite databases to DELETE mode in place.
    #[cfg(feature = "local-harness")]
    MigrateNfsDb(migrate_nfs_db::MigrateNfsDbCommand),

    /// Unarchive a saved session by id or session name.
    Unarchive(SessionArchiveCommand),

    /// Fork a previous interactive session (picker by default; use --last to fork the most recent).
    Fork(ForkCommand),

    /// Internal: run the responses API proxy.
    #[clap(hide = true)]
    #[cfg(feature = "local-harness")]
    ResponsesApiProxy(ResponsesApiProxyArgs),

    /// [EXPERIMENTAL] Run the standalone exec-server service.
    #[cfg(feature = "local-harness")]
    ExecServer(ExecServerCommand),

    /// Inspect feature flags.
    #[cfg(feature = "local-harness")]
    Features(FeaturesCli),
}

#[derive(Debug, Parser)]
struct CompletionCommand {
    /// Shell to generate completions for
    #[clap(value_enum, default_value_t = Shell::Bash)]
    shell: Shell,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct DebugCommand {
    #[command(subcommand)]
    subcommand: DebugSubcommand,
}

#[derive(Debug, clap::Subcommand)]
#[cfg(feature = "local-harness")]
enum DebugSubcommand {
    /// Render the raw model catalog as JSON.
    Models(DebugModelsCommand),

    /// Render the model-visible prompt input list as JSON.
    PromptInput(DebugPromptInputCommand),

    /// Replay a rollout trace bundle and write reduced state JSON.
    #[clap(hide = true)]
    TraceReduce(DebugTraceReduceCommand),

    /// Internal: reset local memory state for a fresh start.
    #[clap(hide = true)]
    ClearMemories,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct DebugPromptInputCommand {
    /// Optional user prompt to append after session context.
    #[arg(value_name = "PROMPT")]
    prompt: Option<String>,

    /// Optional image(s) to attach to the user prompt.
    #[arg(long = "image", short = 'i', value_name = "FILE", value_delimiter = ',', num_args = 1..)]
    images: Vec<PathBuf>,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct DebugModelsCommand {
    /// Skip refresh and dump only the bundled catalog shipped with this binary.
    #[arg(long = "bundled", default_value_t = false)]
    bundled: bool,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct ReviewCommand {
    /// Error out when config.toml contains fields that are not recognized by this version of farai.
    #[arg(long = "strict-config", default_value_t = false)]
    strict_config: bool,

    /// Save trust for this project and future chats, including MCP commands outside the sandbox.
    /// Persists even with --ephemeral. Does not override an explicitly untrusted project.
    #[arg(long)]
    trust: bool,

    #[clap(flatten)]
    args: ReviewArgs,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct DebugTraceReduceCommand {
    /// Trace bundle directory containing manifest.json and trace.jsonl.
    #[arg(value_name = "TRACE_BUNDLE")]
    trace_bundle: PathBuf,

    /// Output path for reduced RolloutTrace JSON. Defaults to TRACE_BUNDLE/state.json.
    #[arg(long = "output", short = 'o', value_name = "FILE")]
    output: Option<PathBuf>,
}

#[derive(Debug, Parser)]
struct AgentsCommand {
    #[clap(flatten)]
    cloud: farai_utils_cli::CloudOptions,

    /// Run the agents overview with an embedded app server.
    #[arg(long)]
    no_daemon: bool,
    #[clap(flatten)]
    remote: InteractiveRemoteOptions,

    /// Use this directory for new tasks on a remote server.
    #[arg(long = "cd", short = 'C', value_name = "DIR")]
    cwd: Option<PathBuf>,

    /// Disable alternate screen mode.
    #[arg(long = "no-alt-screen", default_value_t = false)]
    no_alt_screen: bool,
}

#[derive(Debug, Parser)]
struct ResumeCommand {
    /// Session id (UUID) or session name. UUIDs take precedence if it parses.
    /// If omitted, use --last to pick the most recent recorded session.
    #[arg(value_name = "SESSION_ID")]
    session_id: Option<String>,

    /// Continue the most recent session without showing the picker.
    #[arg(long = "last", default_value_t = false)]
    last: bool,

    /// Show all sessions (disables cwd filtering and shows CWD column).
    #[arg(long = "all", default_value_t = false)]
    all: bool,

    /// Include non-interactive sessions in the resume picker and --last selection.
    #[arg(long = "include-non-interactive", default_value_t = false)]
    include_non_interactive: bool,

    #[clap(flatten)]
    remote: InteractiveRemoteOptions,

    #[clap(flatten)]
    config_overrides: SessionTuiCli,
}

#[derive(Debug, Parser)]
struct SessionArchiveCommand {
    /// Session id (UUID) or session name. UUIDs take precedence if it parses.
    #[arg(value_name = "SESSION")]
    target: String,

    #[clap(flatten)]
    remote: InteractiveRemoteOptions,

    #[clap(flatten)]
    config_overrides: SessionArchiveConfigOverrides,
}

#[derive(Debug, Args, Clone, Default)]
struct SessionArchiveConfigOverrides {
    #[clap(flatten)]
    shared: SharedCliOptions,

    /// Error out when config.toml contains fields that are not recognized by this version of farai.
    #[arg(long = "strict-config", default_value_t = false)]
    strict_config: bool,

    #[clap(flatten)]
    config_overrides: CliConfigOverrides,
}

#[derive(Debug, Args)]
struct DeleteCommand {
    #[clap(flatten)]
    session: SessionArchiveCommand,

    /// Delete without prompting. SESSION must be a UUID.
    #[arg(long, default_value_t = false)]
    force: bool,
}

#[derive(Debug, Parser)]
struct ForkCommand {
    /// Conversation/session id (UUID). When provided, forks this session.
    /// If omitted, use --last to pick the most recent recorded session.
    #[arg(value_name = "SESSION_ID")]
    session_id: Option<String>,

    /// Fork the most recent session without showing the picker.
    #[arg(long = "last", default_value_t = false)]
    last: bool,

    /// Show all sessions (disables cwd filtering and shows CWD column).
    #[arg(long = "all", default_value_t = false)]
    all: bool,

    #[clap(flatten)]
    remote: InteractiveRemoteOptions,

    #[clap(flatten)]
    config_overrides: SessionTuiCli,
}

/// TUI arguments for session commands where a parsed prompt implies an explicit session id.
///
/// This keeps `--last PROMPT` valid while rejecting `--last SESSION_ID PROMPT`.
#[derive(Debug)]
struct SessionTuiCli(TuiCli);

impl Args for SessionTuiCli {
    fn augment_args(cmd: clap::Command) -> clap::Command {
        TuiCli::augment_args(cmd).mut_arg("prompt", |arg| arg.conflicts_with("last"))
    }

    fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
        TuiCli::augment_args_for_update(cmd).mut_arg("prompt", |arg| arg.conflicts_with("last"))
    }
}

impl clap::FromArgMatches for SessionTuiCli {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        TuiCli::from_arg_matches(matches).map(Self)
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        self.0.update_from_arg_matches(matches)
    }
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct SandboxCommand {
    #[command(flatten)]
    host: HostSandboxArgs,

    #[command(subcommand)]
    subcommand: Option<SandboxSubcommand>,
}

#[derive(Debug, clap::Subcommand)]
#[cfg(feature = "local-harness")]
enum SandboxSubcommand {
    Uninstall(sandbox_uninstall::SandboxUninstallCommand),
}

#[cfg(all(feature = "local-harness", target_os = "macos"))]
type HostSandboxArgs = farai_cli::SeatbeltCommand;
#[cfg(all(feature = "local-harness", target_os = "linux"))]
type HostSandboxArgs = farai_cli::LinuxSandboxCommand;
#[cfg(all(feature = "local-harness", target_os = "windows"))]
type HostSandboxArgs = farai_cli::WindowsCommand;

#[cfg(all(
    feature = "local-harness",
    not(any(target_os = "macos", target_os = "linux", target_os = "windows"))
))]
type HostSandboxArgs = UnsupportedSandboxArgs;

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct UnsupportedSandboxArgs {
    /// Layer $FARAI_HOME/<name>.config.toml on top of the base user config.
    #[arg(long = "profile", short = 'p')]
    pub config_profile: Option<ProfileV2Name>,

    #[clap(skip)]
    pub config_overrides: CliConfigOverrides,

    /// Full command args to run under the host sandbox.
    #[arg(trailing_var_arg = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Parser)]
struct ExecpolicyCommand {
    #[command(subcommand)]
    sub: ExecpolicySubcommand,
}

#[derive(Debug, clap::Subcommand)]
enum ExecpolicySubcommand {
    /// Check execpolicy files against a command.
    #[clap(name = "check")]
    Check(ExecPolicyCheckCommand),
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct LoginCommand {
    #[clap(skip)]
    config_overrides: CliConfigOverrides,

    #[arg(
        long = "with-api-key",
        help = "Read the API key from stdin (e.g. `printenv OPENAI_API_KEY | farai login --with-api-key`)"
    )]
    with_api_key: bool,

    #[arg(
        long = "with-access-token",
        help = "Read the access token from stdin (e.g. `printenv CODEX_ACCESS_TOKEN | farai login --with-access-token`)"
    )]
    with_access_token: bool,

    #[arg(
        long = "api-key",
        num_args = 0..=1,
        default_missing_value = "",
        value_name = "API_KEY",
        help = "(deprecated) Previously accepted the API key directly; now exits with guidance to use --with-api-key",
        hide = true
    )]
    api_key: Option<String>,

    #[arg(long = "device-auth")]
    use_device_code: bool,

    /// EXPERIMENTAL: Use custom OAuth issuer base URL (advanced)
    /// Override the OAuth issuer base URL (advanced)
    #[arg(long = "experimental_issuer", value_name = "URL", hide = true)]
    issuer_base_url: Option<String>,

    /// EXPERIMENTAL: Use custom OAuth client ID (advanced)
    #[arg(long = "experimental_client-id", value_name = "CLIENT_ID", hide = true)]
    client_id: Option<String>,

    #[command(subcommand)]
    action: Option<LoginSubcommand>,
}

#[derive(Debug, clap::Subcommand)]
#[cfg(feature = "local-harness")]
enum LoginSubcommand {
    /// Show login status.
    Status,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct LogoutCommand {
    #[clap(skip)]
    config_overrides: CliConfigOverrides,
}

#[derive(Debug, Parser)]
struct PlatformLoginCommand {
    /// Control-api URL of the platform; only needed on first login (remembered afterwards).
    #[arg(long = "cloud-url", value_name = "URL")]
    cloud_url: Option<String>,

    /// Select this organization when you belong to several.
    #[arg(long = "org", value_name = "ORG_ID")]
    org: Option<String>,
}

#[derive(Debug, Parser)]
struct PlatformProjectsCommand {
    #[command(subcommand)]
    action: PlatformProjectsSubcommand,
}

#[derive(Debug, clap::Subcommand)]
enum PlatformProjectsSubcommand {
    /// List projects in the org.
    List,
    /// Create a project.
    Create {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Attest a project with your explicit authorization statement.
    Attest {
        #[arg(value_name = "PROJECT_ID")]
        id: String,
        #[arg(long = "statement", value_name = "TEXT")]
        statement: Option<String>,
    },
    /// Set the default project for new sessions.
    Use {
        #[arg(value_name = "PROJECT_ID")]
        id: String,
    },
}

#[derive(Debug, Parser)]
struct RunnerCommand {
    #[command(subcommand)]
    action: RunnerSubcommand,
}

#[derive(Debug, clap::Subcommand)]
enum RunnerSubcommand {
    /// Pair this machine as a local runner with a pairing code from
    /// Settings > Runners (ADR 0010). Independent of `farai login`.
    Pair {
        /// Pairing code, XXXX-XXXX.
        #[arg(value_name = "CODE")]
        code: String,
        /// Control-api URL, e.g. https://api.farai.red
        #[arg(long = "cloud-url", value_name = "URL")]
        cloud_url: Option<String>,
        /// Runner name (defaults to the hostname).
        #[arg(long = "name", value_name = "NAME")]
        name: Option<String>,
        /// Skip the interactive consent prompt.
        #[arg(long = "yes")]
        yes: bool,
    },
    /// Keep this runner online and serve workspace attachments.
    Start {
        /// Directory the per-workspace directories are created under.
        #[arg(long = "workdir", value_name = "DIR")]
        workdir: Option<PathBuf>,
        /// Isolate commands from this machine's network.
        #[arg(long = "no-network")]
        no_network: bool,
    },
    /// Show what this machine is paired as.
    Status,
    /// Revoke this runner and delete its local secret.
    Unpair,
    /// Internal: one attachment worker process. The runner daemon spawns one
    /// per workspace so the connector's working directory is the per-workspace
    /// directory even with many concurrent attachments.
    #[clap(hide = true)]
    AttachWorker {
        #[arg(value_name = "ENVIRONMENT_ID")]
        environment_id: String,
        #[arg(value_name = "SESSION_NAME")]
        session_name: String,
        #[arg(long = "no-network")]
        no_network: bool,
    },
}

#[derive(Debug, Parser)]
struct PlatformSessionsCommand {
    #[command(subcommand)]
    action: PlatformSessionsSubcommand,
}

#[derive(Debug, clap::Subcommand)]
enum PlatformSessionsSubcommand {
    /// List sessions in the org.
    List,
    /// Create a session in the default (or given) project.
    Create {
        #[arg(long = "project", value_name = "PROJECT_ID")]
        project: Option<String>,
    },
    /// Stop a session.
    Stop {
        #[arg(value_name = "SESSION_ID")]
        id: String,
    },
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct PlatformCommand {
    #[command(subcommand)]
    action: PlatformSubcommand,
}

#[derive(Debug, clap::Subcommand)]
#[cfg(feature = "local-harness")]
enum PlatformSubcommand {
    /// Log in to the farai platform.
    Login(PlatformLoginCommand),
    /// Log out of the farai platform and revoke stored credentials.
    Logout,
    /// Show the logged-in platform user and org memberships.
    Whoami,
    /// Manage platform projects.
    Projects(PlatformProjectsCommand),
    /// Manage platform sessions.
    Sessions(PlatformSessionsCommand),
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct AppServerCommand {
    #[command(flatten)]
    startup_config: farai_app_server::StartupConfigArgs,

    /// Load frozen cloud skills from a JSON snapshot instead of a live skill service.
    #[arg(long, value_name = "PATH")]
    cloud_skills_snapshot: Option<PathBuf>,
    /// Omit to run the app server; specify a subcommand for tooling.
    #[command(subcommand)]
    subcommand: Option<AppServerSubcommand>,

    #[command(flatten)]
    code_mode_host: farai_app_server::AppServerCodeModeHostArgs,

    /// Error out when config.toml contains fields that are not recognized by this version of farai.
    #[arg(long = "strict-config", default_value_t = false)]
    strict_config: bool,

    /// Transport endpoint URL. Supported values: `stdio://` (default),
    /// `unix://`, `unix://PATH`, `ws://IP:PORT`, `off`.
    #[arg(
        long = "listen",
        value_name = "URL",
        default_value = farai_app_server::AppServerTransport::DEFAULT_LISTEN_URL
    )]
    listen: farai_app_server::AppServerTransport,

    /// Use stdio as the transport (equivalent to `--listen stdio://`).
    #[arg(long = "stdio", conflicts_with = "listen")]
    stdio: bool,

    /// Enable remote control for this app-server process without changing persistence.
    #[arg(long = "remote-control", hide = true)]
    remote_control: bool,

    /// Save loaded threads during managed daemon shutdown.
    #[arg(long, hide = true)]
    managed_daemon: bool,

    #[command(flatten)]
    plugin_mcp_launch: farai_app_server::PluginMcpLaunchArgs,

    /// Controls whether analytics are enabled by default.
    ///
    /// Analytics are disabled by default for app-server. Users have to explicitly opt in
    /// via the `analytics` section in the config.toml file.
    ///
    /// However, for first-party use cases like the VSCode IDE extension, we default analytics
    /// to be enabled by default by setting this flag. Users can still opt out by setting this
    /// in their config.toml:
    ///
    /// ```toml
    /// [analytics]
    /// enabled = false
    /// ```
    ///
    /// See https://developers.openai.com/farai/config-advanced/#metrics for more details.
    #[arg(long = "analytics-default-enabled")]
    analytics_default_enabled: bool,

    #[command(flatten)]
    auth: farai_websocket_auth::WebsocketAuthArgs,
}

#[derive(Debug, clap::Subcommand)]
#[allow(clippy::enum_variant_names)]
#[cfg(feature = "local-harness")]
enum AppServerSubcommand {
    /// Manage the local app-server daemon.
    Daemon(AppServerDaemonCommand),

    /// Proxy stdio bytes to the running app-server control socket.
    Proxy(AppServerProxyCommand),

    /// [experimental] Generate TypeScript bindings for the app server protocol.
    GenerateTs(GenerateTsCommand),

    /// [experimental] Generate JSON Schema for the app server protocol.
    GenerateJsonSchema(GenerateJsonSchemaCommand),

    /// [internal] Generate internal JSON Schema artifacts for farai tooling.
    #[clap(hide = true)]
    GenerateInternalJsonSchema(GenerateInternalJsonSchemaCommand),
}

#[derive(Debug, Args)]
#[cfg(feature = "local-harness")]
struct AppServerDaemonCommand {
    #[command(subcommand)]
    subcommand: AppServerDaemonSubcommand,
}

#[derive(Debug, clap::Subcommand)]
#[cfg(feature = "local-harness")]
enum AppServerDaemonSubcommand {
    /// Install durable local app-server management for SSH-driven use.
    Bootstrap(AppServerBootstrapCommand),

    /// Start the local app server daemon if it is not already running.
    Start,

    /// Restart the local app server daemon.
    Restart,

    /// Update the daemon package (may interrupt running work).
    Update {
        /// Copy and pin this CLI package.
        #[arg(long)]
        from_cli: bool,
        /// Confirm replacing the daemon package without an interactive prompt.
        #[arg(short = 'y', long, requires = "from_cli")]
        yes: bool,
    },

    /// Enable remote control for future starts and a currently running managed daemon.
    EnableRemoteControl,

    /// Disable remote control for future starts and a currently running managed daemon.
    DisableRemoteControl,

    /// Stop the local app server daemon.
    Stop,

    /// Print local CLI and running app-server versions as JSON.
    Version,

    /// [internal] Run the detached pid-backed standalone updater loop.
    #[clap(hide = true)]
    PidUpdateLoop {
        /// Check support for daemon-owned packages without starting the updater.
        #[arg(long, hide = true)]
        check_package_ownership: bool,
        /// Authorize one production restoration of this selected release.
        #[arg(long, hide = true)]
        restore_release: Option<String>,
    },
}

#[derive(Debug, Args)]
#[cfg(feature = "local-harness")]
struct AppServerProxyCommand {
    /// Path to the app-server Unix domain socket to connect to.
    #[arg(long = "sock", value_name = "SOCKET_PATH", value_parser = parse_socket_path)]
    socket_path: Option<AbsolutePathBuf>,
}

#[derive(Debug, Args)]
#[cfg(feature = "local-harness")]
struct AppServerBootstrapCommand {
    /// Launch the managed app-server with remote control enabled.
    #[arg(long = "remote-control")]
    remote_control: bool,
}

#[derive(Debug, Args)]
#[cfg(feature = "local-harness")]
struct GenerateTsCommand {
    /// Output directory where .ts files will be written
    #[arg(short = 'o', long = "out", value_name = "DIR")]
    out_dir: PathBuf,

    /// Optional path to the Prettier executable to format generated files
    #[arg(short = 'p', long = "prettier", value_name = "PRETTIER_BIN")]
    prettier: Option<PathBuf>,

    /// Include experimental methods and fields in the generated output
    #[arg(long = "experimental", default_value_t = false)]
    experimental: bool,
}

#[derive(Debug, Args)]
#[cfg(feature = "local-harness")]
struct GenerateJsonSchemaCommand {
    /// Output directory where the schema bundle will be written
    #[arg(short = 'o', long = "out", value_name = "DIR")]
    out_dir: PathBuf,

    /// Include experimental methods and fields in the generated output
    #[arg(long = "experimental", default_value_t = false)]
    experimental: bool,
}

#[derive(Debug, Args)]
#[cfg(feature = "local-harness")]
struct GenerateInternalJsonSchemaCommand {
    /// Output directory where internal JSON Schema artifacts will be written
    #[arg(short = 'o', long = "out", value_name = "DIR")]
    out_dir: PathBuf,
}

#[cfg(feature = "local-harness")]
fn parse_socket_path(raw: &str) -> Result<AbsolutePathBuf, String> {
    AbsolutePathBuf::relative_to_current_dir(raw)
        .map_err(|err| format!("failed to resolve socket path `{raw}`: {err}"))
}

/// Handle the app exit and print the results. Optionally run the update action.
fn handle_app_exit(
    exit_info: AppExitInfo,
    cli_executable: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    let is_fatal = match &exit_info.exit_reason {
        ExitReason::Fatal(message) => {
            eprintln!("ERROR: {message}");
            true
        }
        ExitReason::UserRequested | ExitReason::TurnInterrupted => false,
    };

    let update_action = exit_info.update_action;
    if matches!(update_action, Some(UpdateAction::Daemon(_))) {
        for warning in exit_info.archive_warnings {
            eprintln!("{warning}");
        }
    } else {
        exit_info.print_exit_messages();
    }
    if is_fatal {
        std::io::stdout().flush()?;
        std::process::exit(1);
    }
    if let Some(action) = update_action {
        run_update_action(action, cli_executable)?;
    }
    Ok(())
}

/// Run the update action and print the result.
fn run_update_action(
    action: UpdateAction,
    cli_executable: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    if let UpdateAction::Daemon(source) = action {
        let executable = cli_executable
            .ok_or_else(|| anyhow::anyhow!("Cannot locate the launching farai binary"))?;
        println!("Updating the local background server...");
        let status = std::process::Command::new(executable)
            .args(source.command_args())
            .env(farai_app_server_daemon::telemetry::HANDOFF_ENV, "1")
            .status()?;
        anyhow::ensure!(
            status.success(),
            "Daemon update failed with status {status}"
        );
        println!("Relaunch farai to reconnect.");
        return Ok(());
    }
    println!();
    let cmd_str = action.command_str();
    println!("Updating farai via `{cmd_str}`...");
    let status = {
        #[cfg(windows)]
        {
            let (cmd, args) = action.command_args();
            let cmd = if action == UpdateAction::StandaloneWindows {
                // These args contain PowerShell metacharacters, so do not let
                // PATHEXT select a batch shim for this action.
                "powershell.exe"
            } else {
                cmd
            };
            let path_env =
                std::env::var_os("PATH").ok_or_else(|| anyhow::anyhow!("PATH is not set"))?;
            let command_path = resolve_windows_update_command_from_path(cmd, &path_env)?;
            // Do not let a project-local command or package-manager config
            // influence the updater after the user accepts the update prompt.
            let update_cwd = tempfile::tempdir()?;
            // Resolve through PATH without consulting the project cwd. When
            // this returns a .cmd/.bat shim, std::process::Command routes the
            // absolute path through the system command processor.
            std::process::Command::new(command_path)
                .args(args)
                .current_dir(update_cwd.path())
                .status()?
        }
        #[cfg(not(windows))]
        {
            let (cmd, args) = action.command_args();
            let command_path = crate::wsl_paths::normalize_for_wsl(cmd);
            let normalized_args: Vec<String> = args
                .iter()
                .map(crate::wsl_paths::normalize_for_wsl)
                .collect();
            std::process::Command::new(&command_path)
                .args(&normalized_args)
                // Package managers search parent directories for project config and hooks.
                .current_dir("/")
                .status()?
        }
    };
    if !status.success() {
        anyhow::bail!("`{cmd_str}` failed with status {status}");
    }
    println!("\n🎉 Update ran successfully! Please restart farai.");
    Ok(())
}

#[cfg(windows)]
fn resolve_windows_update_command_from_path(
    command: &str,
    path_env: &std::ffi::OsStr,
) -> anyhow::Result<PathBuf> {
    let path_env =
        std::env::join_paths(std::env::split_paths(path_env).filter(|path| path.is_absolute()))?;
    if path_env.is_empty() {
        anyhow::bail!(
            "Could not find an absolute update command `{command}` on PATH. Please update manually: https://github.com/faraisecurity/farai-cx"
        );
    }
    which::which_in_global(command, Some(&path_env))?
        .next()
        .ok_or_else(|| anyhow::anyhow!("could not find update command `{command}` on PATH"))
}

fn run_execpolicycheck(cmd: ExecPolicyCheckCommand) -> anyhow::Result<()> {
    cmd.run()
}

async fn run_session_archive_cli_command(
    action: farai_tui::SessionArchiveAction,
    cmd: SessionArchiveCommand,
    mut interactive: TuiCli,
    root_config_overrides: CliConfigOverrides,
    root_remote: Option<String>,
    root_remote_auth_token_env: Option<String>,
    arg0_paths: Arg0DispatchPaths,
) -> anyhow::Result<String> {
    let SessionArchiveCommand {
        target,
        remote,
        config_overrides,
    } = cmd;
    interactive =
        finalize_session_archive_interactive(interactive, root_config_overrides, config_overrides);
    let explicit_remote_endpoint = resolve_remote_endpoint(
        remote.remote.or(root_remote),
        remote.remote_auth_token_env.or(root_remote_auth_token_env),
    )?;
    farai_tui::run_session_archive_command(
        action,
        target,
        farai_tui::SessionArchiveCommandOptions {
            cli: interactive,
            arg0_paths,
            explicit_remote_endpoint,
        },
    )
    .await
    .map_err(|err| anyhow::anyhow!("{err}"))
}

fn delete_action(target: &str, force: bool) -> anyhow::Result<farai_tui::SessionArchiveAction> {
    if force && farai_protocol::ThreadId::from_string(target).is_err() {
        anyhow::bail!("--force requires a session UUID; names must be confirmed interactively");
    }
    let confirmation = match force {
        true => farai_tui::DeleteConfirmation::Skip,
        false => farai_tui::DeleteConfirmation::Prompt,
    };
    Ok(farai_tui::SessionArchiveAction::Delete(confirmation))
}

#[derive(Debug, Default, Parser, Clone)]
struct FeatureToggles {
    /// Enable a feature (repeatable).
    #[arg(long = "enable", value_name = "FEATURE", action = clap::ArgAction::Append, global = true)]
    enable: Vec<String>,

    /// Disable a feature (repeatable).
    #[arg(long = "disable", value_name = "FEATURE", action = clap::ArgAction::Append, global = true)]
    disable: Vec<String>,
}

#[derive(Debug, Default, Parser, Clone)]
struct InteractiveRemoteOptions {
    /// Connect the TUI to a remote app server endpoint.
    ///
    /// Accepted forms: `ws://host:port`, `wss://host:port`, `unix://`, or `unix://PATH`.
    #[arg(long = "remote", value_name = "ADDR")]
    remote: Option<String>,

    /// Name of the environment variable containing the bearer token to send to
    /// a remote app server websocket.
    #[arg(long = "remote-auth-token-env", value_name = "ENV_VAR")]
    remote_auth_token_env: Option<String>,
}

impl FeatureToggles {
    fn to_overrides(&self) -> anyhow::Result<Vec<String>> {
        let mut v = Vec::new();
        for feature in &self.enable {
            Self::validate_feature(feature)?;
            v.push(format!("features.{feature}=true"));
        }
        for feature in &self.disable {
            Self::validate_feature(feature)?;
            v.push(format!("features.{feature}=false"));
        }
        Ok(v)
    }

    fn validate_feature(feature: &str) -> anyhow::Result<()> {
        if is_known_feature_key(feature) {
            Ok(())
        } else {
            anyhow::bail!("Unknown feature flag: {feature}")
        }
    }
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct FeaturesCli {
    #[command(subcommand)]
    sub: FeaturesSubcommand,
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
enum FeaturesSubcommand {
    /// List known features with their stage and effective state.
    List,
    /// Enable a feature in config.toml.
    Enable(FeatureSetArgs),
    /// Disable a feature in config.toml.
    Disable(FeatureSetArgs),
}

#[derive(Debug, Parser)]
#[cfg(feature = "local-harness")]
struct FeatureSetArgs {
    /// Feature key to update (for example: unified_exec).
    feature: String,
}

#[cfg(feature = "local-harness")]
fn stage_str(stage: Stage) -> &'static str {
    match stage {
        Stage::UnderDevelopment => "under development",
        Stage::Experimental { .. } => "experimental",
        Stage::Stable => "stable",
        Stage::Deprecated => "deprecated",
        Stage::Removed => "removed",
    }
}

fn main() -> anyhow::Result<()> {
    farai_build_info::initialize!();
    // arg0_dispatch strips the credential before any helpers or threads start.
    let resume_token = std::env::var(farai_arg0::TERMINAL_RESUME_TOKEN_ENV).ok();
    #[cfg(feature = "local-harness")]
    let remote_control_disabled = farai_app_server::take_remote_control_disabled_env();
    #[cfg(not(feature = "local-harness"))]
    let remote_control_disabled = false;
    arg0_dispatch_or_else(move |arg0_paths: Arg0DispatchPaths| async move {
        #[cfg(all(
            feature = "local-harness",
            any(target_os = "linux", target_os = "macos")
        ))]
        if std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new("--farai-run-as-sandbox-launcher"))
        {
            anyhow::ensure!(
                std::env::args_os().len() == 2,
                "--farai-run-as-sandbox-launcher does not accept additional arguments"
            );
            return farai_cli::shared_sandbox_launcher::run(arg0_paths.farai_linux_sandbox_exe)
                .await;
        }
        // Finish polling the large subcommand dispatcher before polling interactive TUI events.
        let dispatch = dispatch_cli(arg0_paths, remote_control_disabled, resume_token);
        if let Some(tui) = Box::pin(dispatch).await? {
            tui.await?;
        }
        Ok(())
    })
}

async fn dispatch_cli(
    arg0_paths: Arg0DispatchPaths,
    remote_control_disabled: bool,
    resume_token: Option<String>,
) -> anyhow::Result<Option<impl Future<Output = anyhow::Result<()>>>> {
    let mut cli = config_override_args::try_parse_from(std::env::args_os())
        .unwrap_or_else(|error| error.exit());
    if (cli.interactive.cloud.enabled || cli.interactive.cloud.environment.is_some())
        && !matches!(
            cli.subcommand,
            None | Some(Subcommand::Agents(_) | Subcommand::Resume(_) | Subcommand::Exec(_))
        )
    {
        anyhow::bail!("--cloud supports interactive sessions, agents, resume, and exec");
    }
    if let Some(Subcommand::Fork(command)) = &cli.subcommand
        && (command.config_overrides.0.cloud.enabled
            || command.config_overrides.0.cloud.environment.is_some())
    {
        anyhow::bail!("Cloud does not support fork");
    }
    reject_unsupported_worktree_for_subcommand(cli.interactive.shared.worktree, &cli.subcommand)?;
    #[cfg(feature = "local-harness")]
    let server_validation = if let Some(Subcommand::AppServer(server)) = &cli.subcommand {
        config_override_args::validate_server_overrides(server, &cli.config_overrides)
    } else {
        cli.interactive.shared.override_usage =
            farai_utils_cli::OverrideUsage::capture(&cli.config_overrides)
                .map_err(anyhow::Error::msg)?;
        Ok(())
    };
    #[cfg(not(feature = "local-harness"))]
    {
        cli.interactive.shared.override_usage =
            farai_utils_cli::OverrideUsage::capture(&cli.config_overrides)
                .map_err(anyhow::Error::msg)?;
    }
    config_override_args::expand_flags(&mut cli)?;
    let MultitoolCli {
        config_overrides: root_config_overrides,
        feature_toggles: _,
        remote,
        mut interactive,
        subcommand,
    } = cli;
    #[cfg(feature = "local-harness")]
    let mut root_config_overrides = root_config_overrides;
    #[cfg(not(feature = "local-harness"))]
    let _ = remote_control_disabled;
    // Retain the launch target through TUI exit, even if a launcher changes selection.
    let daemon_cli_executable = arg0_paths
        .farai_self_exe
        .as_ref()
        .and_then(|path| path.canonicalize().ok());
    interactive.daemon_cli_executable = daemon_cli_executable
        .clone()
        .and_then(|path| AbsolutePathBuf::from_absolute_path(path).ok());
    let agents_options = match &subcommand {
        Some(Subcommand::Agents(options)) => Some(options),
        _ => None,
    };
    let session_remote = match &subcommand {
        Some(Subcommand::Agents(options)) => Some(("agents", &options.remote)),
        Some(Subcommand::Resume(options)) => Some(("resume", &options.remote)),
        Some(Subcommand::Fork(options)) => Some(("fork", &options.remote)),
        _ => None,
    };
    if let Some((command, options)) = session_remote
        && let Some(root_endpoint) = &remote.remote
        && let Some(command_endpoint) = &options.remote
        && root_endpoint != command_endpoint
    {
        anyhow::bail!("`farai {command}` received conflicting remote server endpoints");
    }
    let root_remote = agents_options
        .and_then(|options| options.remote.remote.clone())
        .or(remote.remote);
    let root_remote_auth_token_env = agents_options
        .and_then(|options| options.remote.remote_auth_token_env.clone())
        .or(remote.remote_auth_token_env);
    if let Some(options) = agents_options {
        let mut cloud = options.cloud.clone();
        cloud.inherit(interactive.cloud);
        interactive.cloud = cloud;
        interactive.cwd = options.cwd.clone().or(interactive.cwd.take());
        interactive.no_alt_screen |= options.no_alt_screen;
        interactive.no_daemon |= options.no_daemon;
    }
    let root_strict_config = interactive.strict_config;
    reject_root_strict_config_for_subcommand(root_strict_config, &subcommand)?;
    if let Some(subcommand) = subcommand.as_ref() {
        profile_v2_for_subcommand(&interactive, subcommand)?;
    }

    let launch_tui = move |mut interactive: TuiCli, remote, auth_token_env, arg0_paths| async move {
        interactive.configure_terminal_resume(resume_token);
        let exit_info =
            run_interactive_tui(interactive, remote, auth_token_env, arg0_paths).await?;
        handle_app_exit(exit_info, daemon_cli_executable.as_deref())
    };
    let open_agents_overview = matches!(&subcommand, Some(Subcommand::Agents(_)));
    match subcommand {
        None | Some(Subcommand::Agents(_)) => {
            prepend_config_flags(
                &mut interactive.config_overrides,
                root_config_overrides.clone(),
            );
            if open_agents_overview {
                if interactive.prompt.is_some() || !interactive.images.is_empty() {
                    anyhow::bail!("`farai agents` does not accept an initial prompt or images");
                }
                if root_remote.is_some()
                    && (interactive.oss
                        || interactive.oss_provider.is_some()
                        || !interactive.add_dir.is_empty()
                        || interactive
                            .config_overrides
                            .parse_overrides()
                            .map_err(anyhow::Error::msg)?
                            .iter()
                            .any(|(key, value)| {
                                key == "sandbox_workspace_write.writable_roots"
                                    || (key == "sandbox_workspace_write"
                                        && value.get("writable_roots").is_some())
                            }))
                {
                    anyhow::bail!(
                        "`farai agents` cannot apply local provider or additional-directory overrides to a remote server"
                    );
                }
                interactive.agents_overview = true;
            }
            return Ok(Some(launch_tui(
                interactive,
                root_remote,
                root_remote_auth_token_env,
                arg0_paths,
            )));
        }
        Some(Subcommand::Exec(mut exec_cli)) => {
            exec_cli.cloud.inherit(interactive.cloud);
            if exec_cli.cloud.enabled
                && (interactive.approval_policy.is_some() || interactive.web_search)
            {
                anyhow::bail!("--cloud uses server-managed permissions and web search");
            }
            if let Some(root_endpoint) = &root_remote
                && let Some(exec_endpoint) = &exec_cli.remote
                && root_endpoint != exec_endpoint
            {
                anyhow::bail!("`farai exec` received conflicting remote server endpoints");
            }
            exec_cli.remote = exec_cli.remote.or(root_remote);
            exec_cli.remote_auth_token_env = exec_cli
                .remote_auth_token_env
                .or(root_remote_auth_token_env);
            exec_cli
                .shared
                .inherit_exec_root_options(&interactive.shared);
            exec_cli.strict_config |= root_strict_config;
            prepend_config_flags(
                &mut exec_cli.config_overrides,
                root_config_overrides.clone(),
            );
            // Keep the exec future out of the shared dispatcher's stack frame.
            if let Err(err) = Box::pin(farai_exec::run_main(exec_cli, arg0_paths.clone())).await {
                // Dropping the runtime can wait forever for a timed-out filesystem read.
                let _ = writeln!(std::io::stderr(), "Error: {err:?}");
                std::process::exit(1);
            }
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Review(ReviewCommand {
            strict_config,
            trust,
            args: review_args,
        })) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "review",
            )?;
            let mut exec_cli = ExecCli::try_parse_from(["farai", "exec"])?;
            exec_cli
                .shared
                .inherit_exec_root_options(&interactive.shared);
            exec_cli.command = Some(ExecCommand::Review(review_args));
            exec_cli.trust = trust;
            exec_cli.strict_config = strict_config || root_strict_config;
            prepend_config_flags(
                &mut exec_cli.config_overrides,
                root_config_overrides.clone(),
            );
            Box::pin(farai_exec::run_main(exec_cli, arg0_paths.clone())).await?;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Runner(cmd)) => {
            dispatch_runner(cmd, arg0_paths).await?;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Mcp(mut mcp_cli)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "mcp",
            )?;
            // Propagate any root-level config overrides (e.g. `-c key=value`).
            prepend_config_flags(&mut mcp_cli.config_overrides, root_config_overrides.clone());
            let loader_overrides =
                loader_overrides_for_profile(interactive.config_profile_v2.as_ref())?;
            mcp_cli.run(loader_overrides).await?;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::AppServer(app_server_cli)) => {
            let AppServerCommand {
                startup_config,
                cloud_skills_snapshot,
                subcommand,
                code_mode_host,
                strict_config: app_server_strict_config,
                listen,
                stdio,
                remote_control,
                managed_daemon,
                plugin_mcp_launch,
                analytics_default_enabled,
                auth,
            } = app_server_cli;
            let strict_config = app_server_strict_config || root_strict_config;
            reject_strict_config_for_app_server_subcommand(strict_config, subcommand.as_ref())?;
            reject_remote_mode_for_app_server_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                subcommand.as_ref(),
            )?;
            if startup_config.print_startup_config || startup_config.startup_oauth {
                anyhow::ensure!(
                    subcommand.is_none(),
                    "startup configuration modes cannot run a subcommand"
                );
                farai_app_server::print_startup_config(
                    arg0_paths,
                    server_validation.map(|()| root_config_overrides),
                    LoaderOverrides::default(),
                    strict_config,
                    startup_config,
                )
                .await?;
                return Ok(None);
            }
            server_validation.map_err(anyhow::Error::msg)?;
            match subcommand {
                None => {
                    let transport = if stdio {
                        farai_app_server::AppServerTransport::Stdio
                    } else {
                        listen
                    };
                    let auth = auth.try_into_settings()?;
                    if managed_daemon
                        && matches!(
                            &transport,
                            farai_app_server::AppServerTransport::UnixSocket { .. }
                        )
                    {
                        let _ = farai_app_server_daemon::maintain_stderr_log();
                    }
                    let runtime_options = farai_app_server::AppServerRuntimeOptions {
                        cloud_skills_snapshot,
                        code_mode_host_transport: code_mode_host.into(),
                        managed_daemon,
                        plugin_mcp_launch,
                        remote_control_startup_mode: match (remote_control, remote_control_disabled)
                        {
                            (true, _) => {
                                farai_app_server::RemoteControlStartupMode::EnabledEphemeral
                            }
                            (false, true) => {
                                farai_app_server::RemoteControlStartupMode::DisabledEphemeral
                            }
                            (false, false) => {
                                farai_app_server::RemoteControlStartupMode::ResolvePersisted
                            }
                        },
                        ..Default::default()
                    };
                    let exit = farai_app_server::run_main_with_transport_options(
                        arg0_paths.clone(),
                        root_config_overrides,
                        LoaderOverrides::default(),
                        strict_config,
                        analytics_default_enabled,
                        transport,
                        farai_protocol::protocol::SessionSource::VSCode,
                        auth,
                        runtime_options,
                    )
                    .await?;
                    if exit == farai_app_server::AppServerExit::Forced {
                        // Runtime teardown can wait forever for blocked rollout I/O.
                        std::process::exit(0);
                    }
                }
                Some(AppServerSubcommand::Daemon(daemon_cli)) => match daemon_cli.subcommand {
                    AppServerDaemonSubcommand::Bootstrap(bootstrap_cli) => {
                        let output =
                            farai_app_server_daemon::bootstrap(AppServerBootstrapOptions {
                                remote_control_enabled: bootstrap_cli.remote_control,
                            })
                            .await?;
                        println!("{}", serde_json::to_string(&output)?);
                    }
                    command @ (AppServerDaemonSubcommand::Start
                    | AppServerDaemonSubcommand::Restart) => {
                        let start = matches!(command, AppServerDaemonSubcommand::Start);
                        let action = if start { "start" } else { "restart" };
                        let overrides = root_config_overrides
                            .parse_overrides()
                            .map_err(anyhow::Error::msg)?;
                        let layer = farai_config::build_cli_overrides_layer(&overrides);
                        let features = layer
                            .get("features")
                            .and_then(toml::Value::as_table)
                            .into_iter()
                            .flatten()
                            .map(|(name, value)| (name.as_str(), value))
                            .collect::<std::collections::BTreeMap<_, _>>();
                        let mut feature_overrides = std::collections::BTreeMap::new();
                        // Match Features::apply_map's alias precedence.
                        for (&name, &value) in &features {
                            if name == "imagegenext" && features.contains_key("image_generation") {
                                continue;
                            }
                            let value = if let Some(table) = value.as_table() {
                                let Some(enabled) =
                                    table.get(farai_features::feature_toggle_field(name))
                                else {
                                    continue;
                                };
                                enabled
                            } else {
                                value
                            };
                            let feature =
                                farai_features::feature_for_key(name).ok_or_else(|| {
                                    anyhow::anyhow!(
                                        "daemon {action} requires a boolean feature toggle: {name}"
                                    )
                                })?;
                            let enabled = value.as_bool().ok_or_else(|| {
                                anyhow::anyhow!("daemon {action} requires a boolean enablement for features.{name}")
                            })?;
                            feature_overrides.insert(feature.key().to_string(), enabled);
                        }
                        let command = if start {
                            AppServerLifecycleCommand::Start { feature_overrides }
                        } else {
                            AppServerLifecycleCommand::Restart { feature_overrides }
                        };
                        print_app_server_daemon_output(command).await?;
                    }
                    AppServerDaemonSubcommand::Update {
                        from_cli: true,
                        yes,
                    } => {
                        let result = farai_app_server_daemon::update_from_cli(|request| {
                            daemon_install::confirm_install(request, yes)
                        })
                        .await;
                        daemon_telemetry::record_command(
                            &root_config_overrides,
                            analytics_default_enabled,
                            "this_cli",
                            &result,
                        )
                        .await;
                        if let Some(output) = result? {
                            println!("{}", serde_json::to_string(&output)?);
                        }
                    }
                    AppServerDaemonSubcommand::EnableRemoteControl => {
                        print_app_server_remote_control_output(AppServerRemoteControlMode::Enabled)
                            .await?;
                    }
                    AppServerDaemonSubcommand::DisableRemoteControl => {
                        print_app_server_remote_control_output(
                            AppServerRemoteControlMode::Disabled,
                        )
                        .await?;
                    }
                    AppServerDaemonSubcommand::Stop => {
                        print_app_server_daemon_output(AppServerLifecycleCommand::Stop).await?;
                    }
                    AppServerDaemonSubcommand::Version => {
                        print_app_server_daemon_output(AppServerLifecycleCommand::Version).await?;
                    }
                    AppServerDaemonSubcommand::PidUpdateLoop {
                        check_package_ownership: true,
                        ..
                    } => return Ok(None),
                    AppServerDaemonSubcommand::Update {
                        from_cli: false, ..
                    }
                    | AppServerDaemonSubcommand::PidUpdateLoop {
                        check_package_ownership: false,
                        ..
                    } => {
                        let cli_overrides = root_config_overrides
                            .parse_overrides()
                            .map_err(anyhow::Error::msg)?;
                        let config = ConfigBuilder::default()
                            .cli_overrides(cli_overrides)
                            .build()
                            .await
                            .map_err(anyhow::Error::from);
                        let http_client_factory = updater_http_client_factory(config)?;
                        if matches!(
                            daemon_cli.subcommand,
                            AppServerDaemonSubcommand::Update { .. }
                        ) {
                            let result = farai_app_server_daemon::update(http_client_factory)
                                .await
                                .map(Some);
                            daemon_telemetry::record_command(
                                &root_config_overrides,
                                analytics_default_enabled,
                                "public_stable",
                                &result,
                            )
                            .await;
                            if let Some(output) = result? {
                                println!("{}", serde_json::to_string(&output)?);
                            }
                        } else {
                            let AppServerDaemonSubcommand::PidUpdateLoop {
                                restore_release, ..
                            } = daemon_cli.subcommand
                            else {
                                unreachable!()
                            };
                            farai_app_server_daemon::run_pid_update_loop(
                                http_client_factory,
                                restore_release,
                            )
                            .await?;
                        }
                    }
                },
                Some(AppServerSubcommand::Proxy(proxy_cli)) => {
                    let socket_path = match proxy_cli.socket_path {
                        Some(socket_path) => socket_path,
                        None => {
                            let farai_home = find_codex_home()?;
                            farai_app_server::app_server_control_socket_path(&farai_home)?
                        }
                    };
                    app_server_proxy::run(socket_path.as_path()).await?;
                }
                Some(AppServerSubcommand::GenerateTs(gen_cli)) => {
                    let options = farai_app_server_protocol::GenerateTsOptions {
                        experimental_api: gen_cli.experimental,
                        ..Default::default()
                    };
                    farai_app_server_protocol::generate_ts_with_options(
                        &gen_cli.out_dir,
                        gen_cli.prettier.as_deref(),
                        options,
                    )?;
                }
                Some(AppServerSubcommand::GenerateJsonSchema(gen_cli)) => {
                    farai_app_server_protocol::generate_json_with_experimental(
                        &gen_cli.out_dir,
                        gen_cli.experimental,
                    )?;
                }
                Some(AppServerSubcommand::GenerateInternalJsonSchema(gen_cli)) => {
                    farai_app_server_protocol::generate_internal_json_schema(&gen_cli.out_dir)?;
                }
            }
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::RemoteControl(mut remote_control_cli)) => {
            remote_control_cli.no_daemon |= interactive.no_daemon;
            let subcommand_name = remote_control_cli.subcommand_name();
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                subcommand_name,
            )?;
            remote_control_cmd::run(
                remote_control_cli,
                arg0_paths.clone(),
                root_config_overrides,
            )
            .await?;
        }
        #[cfg(all(
            feature = "local-harness",
            any(target_os = "macos", target_os = "windows")
        ))]
        Some(Subcommand::App(app_cli)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "app",
            )?;
            app_cmd::run_app(app_cli).await?;
        }
        Some(Subcommand::Resume(ResumeCommand {
            session_id,
            last,
            all,
            include_non_interactive,
            remote,
            config_overrides,
        })) => {
            let SessionTuiCli(config_overrides) = config_overrides;
            interactive = finalize_resume_interactive(
                interactive,
                root_config_overrides.clone(),
                session_id,
                last,
                all,
                include_non_interactive,
                config_overrides,
            );
            return Ok(Some(launch_tui(
                interactive,
                remote.remote.or(root_remote),
                remote.remote_auth_token_env.or(root_remote_auth_token_env),
                arg0_paths,
            )));
        }
        Some(Subcommand::Archive(cmd)) => {
            let output = run_session_archive_cli_command(
                farai_tui::SessionArchiveAction::Archive,
                cmd,
                interactive,
                root_config_overrides.clone(),
                root_remote.clone(),
                root_remote_auth_token_env.clone(),
                arg0_paths.clone(),
            )
            .await?;
            println!("{output}");
        }
        Some(Subcommand::Queue(cmd)) => {
            let output = queue_cmd::run_queue_command(
                cmd,
                interactive,
                root_config_overrides.clone(),
                root_remote.clone(),
                root_remote_auth_token_env.clone(),
                arg0_paths.clone(),
            )
            .await?;
            println!("{output}");
        }
        Some(Subcommand::Delete(DeleteCommand { session, force })) => {
            let action = delete_action(&session.target, force)?;
            let output = run_session_archive_cli_command(
                action,
                session,
                interactive,
                root_config_overrides.clone(),
                root_remote.clone(),
                root_remote_auth_token_env.clone(),
                arg0_paths.clone(),
            )
            .await?;
            println!("{output}");
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::MigrateRollouts(command)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "migrate-rollouts",
            )?;
            migrate_rollouts::run(command, root_config_overrides).await?;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::MigrateNfsDb(command)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "migrate-nfs-db",
            )?;
            migrate_nfs_db::run(
                command,
                root_config_overrides,
                loader_overrides_for_profile(interactive.config_profile_v2.as_ref())?,
            )
            .await?;
        }
        Some(Subcommand::Unarchive(cmd)) => {
            let output = run_session_archive_cli_command(
                farai_tui::SessionArchiveAction::Unarchive,
                cmd,
                interactive,
                root_config_overrides.clone(),
                root_remote.clone(),
                root_remote_auth_token_env.clone(),
                arg0_paths.clone(),
            )
            .await?;
            println!("{output}");
        }
        Some(Subcommand::Fork(ForkCommand {
            session_id,
            last,
            all,
            remote,
            config_overrides,
        })) => {
            let SessionTuiCli(config_overrides) = config_overrides;
            interactive = finalize_fork_interactive(
                interactive,
                root_config_overrides.clone(),
                session_id,
                last,
                all,
                config_overrides,
            );
            return Ok(Some(launch_tui(
                interactive,
                remote.remote.or(root_remote),
                remote.remote_auth_token_env.or(root_remote_auth_token_env),
                arg0_paths,
            )));
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Login(mut login_cli)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "login",
            )?;
            prepend_config_flags(
                &mut login_cli.config_overrides,
                root_config_overrides.clone(),
            );
            match login_cli.action {
                Some(LoginSubcommand::Status) => {
                    run_login_status(login_cli.config_overrides).await;
                }
                None => {
                    if login_cli.with_api_key && login_cli.with_access_token {
                        eprintln!(
                            "Choose one login credential source: --with-api-key or --with-access-token."
                        );
                        std::process::exit(1);
                    } else if login_cli.use_device_code {
                        run_login_with_device_code(
                            login_cli.config_overrides,
                            login_cli.issuer_base_url,
                            login_cli.client_id,
                        )
                        .await;
                    } else if login_cli.api_key.is_some() {
                        eprintln!(
                            "The --api-key flag is no longer supported. Pipe the key instead, e.g. `printenv OPENAI_API_KEY | farai login --with-api-key`."
                        );
                        std::process::exit(1);
                    } else if login_cli.with_api_key {
                        let api_key = read_api_key_from_stdin();
                        run_login_with_api_key(login_cli.config_overrides, api_key).await;
                    } else if login_cli.with_access_token {
                        let access_token = read_access_token_from_stdin();
                        run_login_with_access_token(login_cli.config_overrides, access_token).await;
                    } else {
                        run_login_with_browser(login_cli.config_overrides).await;
                    }
                }
            }
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Logout(mut logout_cli)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "logout",
            )?;
            prepend_config_flags(
                &mut logout_cli.config_overrides,
                root_config_overrides.clone(),
            );
            run_logout(logout_cli.config_overrides).await;
        }
        Some(Subcommand::Completion(completion_cli)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "completion",
            )?;
            print_completion(completion_cli);
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Doctor(doctor_cli)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "doctor",
            )?;
            doctor::run_doctor(
                doctor_cli,
                root_config_overrides.clone(),
                &interactive,
                &arg0_paths,
            )
            .await?;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Sandbox(SandboxCommand {
            host: mut sandbox_cli,
            subcommand,
        })) => {
            let config_profile = sandbox_cli
                .config_profile
                .as_ref()
                .or(interactive.config_profile_v2.as_ref());
            prepend_config_flags(
                &mut sandbox_cli.config_overrides,
                root_config_overrides.clone(),
            );
            #[cfg(target_os = "windows")]
            if let Some(setup_cli) = sandbox_setup::parse_setup_command(&sandbox_cli.command)? {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "sandbox setup",
                )?;
                let cli_overrides = sandbox_cli
                    .config_overrides
                    .parse_overrides()
                    .map_err(anyhow::Error::msg)?;
                sandbox_setup::run(setup_cli, config_profile.cloned(), cli_overrides).await?;
                return Ok(None);
            }
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "sandbox",
            )?;
            if let Some(SandboxSubcommand::Uninstall(command)) = subcommand {
                command.run()?;
                return Ok(None);
            }
            let loader_overrides = loader_overrides_for_profile(config_profile)?;
            #[cfg(target_os = "macos")]
            farai_cli::run_command_under_seatbelt(
                sandbox_cli,
                arg0_paths.farai_linux_sandbox_exe.clone(),
                loader_overrides,
            )
            .await?;
            #[cfg(target_os = "linux")]
            farai_cli::run_command_under_linux_sandbox(
                sandbox_cli,
                arg0_paths.farai_linux_sandbox_exe.clone(),
                loader_overrides,
            )
            .await?;
            #[cfg(target_os = "windows")]
            farai_cli::run_command_under_windows_sandbox(
                sandbox_cli,
                arg0_paths.farai_linux_sandbox_exe.clone(),
                loader_overrides,
            )
            .await?;
            #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
            {
                let _ = loader_overrides;
                anyhow::bail!("`farai sandbox` is not supported on this operating system");
            }
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Debug(DebugCommand { subcommand })) => match subcommand {
            DebugSubcommand::Models(cmd) => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "debug models",
                )?;
                run_debug_models_command(cmd, root_config_overrides).await?;
            }
            DebugSubcommand::PromptInput(cmd) => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "debug prompt-input",
                )?;
                run_debug_prompt_input_command(
                    cmd,
                    root_config_overrides,
                    interactive,
                    arg0_paths.clone(),
                )
                .await?;
            }
            DebugSubcommand::TraceReduce(cmd) => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "debug trace-reduce",
                )?;
                run_debug_trace_reduce_command(cmd).await?;
            }
            DebugSubcommand::ClearMemories => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "debug clear-memories",
                )?;
                run_debug_clear_memories_command(&root_config_overrides).await?;
            }
        },
        Some(Subcommand::Execpolicy(ExecpolicyCommand { sub })) => match sub {
            ExecpolicySubcommand::Check(cmd) => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "execpolicy check",
                )?;
                run_execpolicycheck(cmd)?
            }
        },
        #[cfg(feature = "local-harness")]
        Some(Subcommand::ResponsesApiProxy(args)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "responses-api-proxy",
            )?;
            tokio::task::spawn_blocking(move || farai_responses_api_proxy::run_main(args))
                .await??;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::ExecServer(mut cmd)) => {
            reject_remote_mode_for_subcommand(
                root_remote.as_deref(),
                root_remote_auth_token_env.as_deref(),
                "exec-server",
            )?;
            cmd.strict_config |= root_strict_config;
            cmd.run(&arg0_paths, &root_config_overrides).await?;
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Features(FeaturesCli { sub })) => match sub {
            FeaturesSubcommand::List => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "features list",
                )?;
                // Honor `--search` via the canonical web_search mode.
                if interactive.web_search {
                    root_config_overrides
                        .raw_overrides
                        .push("web_search=\"live\"".to_string());
                }

                let config =
                    cloud_config::load_config(&root_config_overrides, LoaderOverrides::default())
                        .await?;
                let mut rows = Vec::with_capacity(FEATURES.len());
                let mut name_width = 0;
                let mut stage_width = 0;
                for def in FEATURES {
                    let name = def.key;
                    let stage = stage_str(def.stage);
                    let enabled = config.features.enabled(def.id);
                    name_width = name_width.max(name.len());
                    stage_width = stage_width.max(stage.len());
                    rows.push((name, stage, enabled));
                }
                rows.sort_unstable_by_key(|(name, _, _)| *name);

                for (name, stage, enabled) in rows {
                    println!("{name:<name_width$}  {stage:<stage_width$}  {enabled}");
                }
            }
            FeaturesSubcommand::Enable(FeatureSetArgs { feature }) => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "features enable",
                )?;
                enable_feature_in_config(&feature).await?;
            }
            FeaturesSubcommand::Disable(FeatureSetArgs { feature }) => {
                reject_remote_mode_for_subcommand(
                    root_remote.as_deref(),
                    root_remote_auth_token_env.as_deref(),
                    "features disable",
                )?;
                disable_feature_in_config(&feature).await?;
            }
        },
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Platform(command)) => match command.action {
            PlatformSubcommand::Login(cmd) => {
                farai_cli::platform_cmds::platform_login(cmd.cloud_url, cmd.org).await?;
            }
            PlatformSubcommand::Logout => {
                farai_cli::platform_cmds::platform_logout().await?;
            }
            PlatformSubcommand::Whoami => {
                farai_cli::platform_cmds::platform_whoami().await?;
            }
            PlatformSubcommand::Projects(cmd) => {
                dispatch_platform_projects(cmd).await?;
            }
            PlatformSubcommand::Sessions(cmd) => {
                dispatch_platform_sessions(cmd).await?;
            }
        },
        #[cfg(not(feature = "local-harness"))]
        Some(Subcommand::Login(cmd)) => {
            farai_cli::platform_cmds::platform_login(cmd.cloud_url, cmd.org).await?;
        }
        #[cfg(not(feature = "local-harness"))]
        Some(Subcommand::Logout) => {
            farai_cli::platform_cmds::platform_logout().await?;
        }
        #[cfg(not(feature = "local-harness"))]
        Some(Subcommand::Whoami) => {
            farai_cli::platform_cmds::platform_whoami().await?;
        }
        #[cfg(not(feature = "local-harness"))]
        Some(Subcommand::Projects(cmd)) => {
            dispatch_platform_projects(cmd).await?;
        }
        #[cfg(not(feature = "local-harness"))]
        Some(Subcommand::Sessions(cmd)) => {
            dispatch_platform_sessions(cmd).await?;
        }
        #[cfg(not(feature = "local-harness"))]
        Some(Subcommand::Runner(cmd)) => {
            dispatch_runner(cmd, arg0_paths).await?;
        }
    }

    Ok(None)
}

async fn dispatch_runner(
    cmd: RunnerCommand,
    arg0_paths: farai_arg0::Arg0DispatchPaths,
) -> anyhow::Result<()> {
    match cmd.action {
        RunnerSubcommand::Pair {
            code,
            cloud_url,
            name,
            yes,
        } => farai_cli::runner_cmds::runner_pair(&code, cloud_url, name, yes).await,
        RunnerSubcommand::Start {
            workdir,
            no_network,
        } => farai_cli::runner_cmds::runner_start(workdir, no_network).await,
        RunnerSubcommand::Status => farai_cli::runner_cmds::runner_status().await,
        RunnerSubcommand::Unpair => farai_cli::runner_cmds::runner_unpair().await,
        RunnerSubcommand::AttachWorker {
            environment_id,
            session_name,
            no_network,
        } => {
            farai_cli::runner_cmds::runner_attach_worker(
                &environment_id,
                &session_name,
                no_network,
                arg0_paths,
            )
            .await
        }
    }
}

async fn dispatch_platform_projects(cmd: PlatformProjectsCommand) -> anyhow::Result<()> {
    match cmd.action {
        PlatformProjectsSubcommand::List => {
            farai_cli::platform_cmds::platform_projects_list().await
        }
        PlatformProjectsSubcommand::Create { name } => {
            farai_cli::platform_cmds::platform_projects_create(&name).await
        }
        PlatformProjectsSubcommand::Attest { id, statement } => {
            farai_cli::platform_cmds::platform_projects_attest(&id, statement).await
        }
        PlatformProjectsSubcommand::Use { id } => {
            farai_cli::platform_cmds::platform_projects_use(&id).await
        }
    }
}

async fn dispatch_platform_sessions(cmd: PlatformSessionsCommand) -> anyhow::Result<()> {
    match cmd.action {
        PlatformSessionsSubcommand::List => {
            farai_cli::platform_cmds::platform_sessions_list().await
        }
        PlatformSessionsSubcommand::Create { project } => {
            farai_cli::platform_cmds::platform_sessions_create(project).await
        }
        PlatformSessionsSubcommand::Stop { id } => {
            farai_cli::platform_cmds::platform_sessions_stop(&id).await
        }
    }
}

fn profile_v2_for_subcommand<'a>(
    interactive: &'a TuiCli,
    subcommand: &Subcommand,
) -> anyhow::Result<Option<&'a ProfileV2Name>> {
    let Some(profile_v2) = interactive.config_profile_v2.as_ref() else {
        return Ok(None);
    };

    match subcommand {
        Subcommand::Agents(_)
        | Subcommand::Exec(_)
        | Subcommand::Resume(_)
        | Subcommand::Queue(_)
        | Subcommand::Archive(_)
        | Subcommand::Delete(_)
        | Subcommand::Unarchive(_)
        | Subcommand::Fork(_) => Ok(Some(profile_v2)),
        #[cfg(feature = "local-harness")]
        Subcommand::Review(_)
        | Subcommand::Mcp(_)
        | Subcommand::MigrateNfsDb(_)
        | Subcommand::Sandbox(_)
        | Subcommand::Debug(DebugCommand {
            subcommand: DebugSubcommand::PromptInput(_),
        }) => Ok(Some(profile_v2)),
        _ => anyhow::bail!(
            "--profile only applies to runtime commands, `farai mcp`, and `farai migrate-nfs-db`: `farai`, `farai exec`, `farai review`, `farai resume`, `farai queue`, `farai archive`, `farai delete`, `farai unarchive`, `farai fork`, `farai mcp`, `farai migrate-nfs-db`, `farai sandbox`, and `farai debug prompt-input`."
        ),
    }
}

#[cfg(feature = "local-harness")]
async fn enable_feature_in_config(feature: &str) -> anyhow::Result<()> {
    FeatureToggles::validate_feature(feature)?;
    let farai_home = find_codex_home()?;
    ConfigEditsBuilder::new(&farai_home)
        .set_feature_enabled(feature, /*enabled*/ true)
        .apply()
        .await?;
    println!("Enabled feature `{feature}` in config.toml.");
    maybe_print_under_development_feature_warning(&farai_home, feature);
    Ok(())
}

#[cfg(feature = "local-harness")]
async fn disable_feature_in_config(feature: &str) -> anyhow::Result<()> {
    FeatureToggles::validate_feature(feature)?;
    let farai_home = find_codex_home()?;
    ConfigEditsBuilder::new(&farai_home)
        .set_feature_enabled(feature, /*enabled*/ false)
        .apply()
        .await?;
    println!("Disabled feature `{feature}` in config.toml.");
    Ok(())
}

#[cfg(feature = "local-harness")]
fn loader_overrides_for_profile(
    profile_v2: Option<&ProfileV2Name>,
) -> anyhow::Result<LoaderOverrides> {
    match profile_v2 {
        Some(profile_v2) => {
            let farai_home = find_codex_home()?;
            Ok(loader_overrides_for_profile_at_codex_home(
                Some(profile_v2),
                &farai_home,
            ))
        }
        None => Ok(LoaderOverrides::default()),
    }
}

#[cfg(feature = "local-harness")]
fn loader_overrides_for_profile_at_codex_home(
    profile_v2: Option<&ProfileV2Name>,
    farai_home: &std::path::Path,
) -> LoaderOverrides {
    match profile_v2 {
        Some(profile_v2) => LoaderOverrides {
            user_config_path: Some(resolve_profile_v2_config_path(farai_home, profile_v2)),
            user_config_profile: Some(profile_v2.clone()),
            ..Default::default()
        },
        None => LoaderOverrides::default(),
    }
}

#[cfg(feature = "local-harness")]
fn maybe_print_under_development_feature_warning(farai_home: &std::path::Path, feature: &str) {
    let Some(spec) = FEATURES.iter().find(|spec| spec.key == feature) else {
        return;
    };
    if !matches!(spec.stage, Stage::UnderDevelopment) {
        return;
    }

    let config_path = farai_home.join(farai_config::CONFIG_TOML_FILE);
    eprintln!(
        "Under-development features enabled: {feature}. Under-development features are incomplete and may behave unpredictably. To suppress this warning, set `suppress_unstable_features_warning = true` in {}.",
        config_path.display()
    );
}

#[cfg(feature = "local-harness")]
async fn run_debug_trace_reduce_command(cmd: DebugTraceReduceCommand) -> anyhow::Result<()> {
    let output = cmd
        .output
        .unwrap_or_else(|| cmd.trace_bundle.join(REDUCED_STATE_FILE_NAME));

    let trace = replay_bundle(&cmd.trace_bundle)?;
    let reduced_json = serde_json::to_vec_pretty(&trace)?;
    tokio::fs::write(&output, reduced_json).await?;
    println!("{}", output.display());

    Ok(())
}

#[cfg(feature = "local-harness")]
async fn run_debug_prompt_input_command(
    cmd: DebugPromptInputCommand,
    root_config_overrides: CliConfigOverrides,
    interactive: TuiCli,
    arg0_paths: Arg0DispatchPaths,
) -> anyhow::Result<()> {
    let loader_overrides = loader_overrides_for_profile(interactive.config_profile_v2.as_ref())?;
    let shared = interactive.shared.into_inner();
    let mut cli_kv_overrides = root_config_overrides
        .parse_overrides()
        .map_err(anyhow::Error::msg)?;
    if interactive.web_search {
        cli_kv_overrides.push((
            "web_search".to_string(),
            toml::Value::String("live".to_string()),
        ));
    }

    let approval_policy = if shared.dangerously_bypass_approvals_and_sandbox {
        Some(AskForApproval::Never)
    } else {
        interactive.approval_policy.map(Into::into)
    };
    let sandbox_mode = if shared.dangerously_bypass_approvals_and_sandbox {
        Some(farai_protocol::config_types::SandboxMode::DangerFullAccess)
    } else {
        shared.sandbox_mode.map(Into::into)
    };
    let overrides = ConfigOverrides {
        model: shared.model,
        approval_policy,
        sandbox_mode,
        cwd: shared.cwd,
        farai_self_exe: arg0_paths.farai_self_exe,
        farai_linux_sandbox_exe: arg0_paths.farai_linux_sandbox_exe,
        show_raw_agent_reasoning: shared.oss.then_some(true),
        ephemeral: Some(true),
        bypass_hook_trust: shared.bypass_hook_trust.then_some(true),
        additional_writable_roots: shared.add_dir,
        ..Default::default()
    };
    let config = ConfigBuilder::default()
        .cli_overrides(cli_kv_overrides)
        .harness_overrides(overrides)
        .loader_overrides(loader_overrides)
        .build()
        .await?;

    let mut input = shared
        .images
        .into_iter()
        .chain(cmd.images)
        .map(|path| UserInput::LocalImage { path, detail: None })
        .collect::<Vec<_>>();
    if let Some(prompt) = cmd.prompt.or(interactive.prompt) {
        input.push(UserInput::Text {
            text: prompt.replace("\r\n", "\n").replace('\r', "\n"),
            text_elements: Vec::new(),
        });
    }

    let user_instructions_provider = Arc::new(CodexHomeUserInstructionsProvider::new(
        config.farai_home.clone(),
    ));
    let mut extensions = farai_extension_api::ExtensionRegistryBuilder::new();
    // Debug prompt construction bypasses app-server and needs its own extension registry.
    if config
        .features
        .enabled(farai_features::Feature::MultiEnvCopyFile)
    {
        farai_multi_env_copy_file::install(&mut extensions);
    }
    farai_skills_extension::install(&mut extensions, |config: &Config| {
        farai_skills_extension::SkillsExtensionConfig {
            include_instructions: config.include_skill_instructions,
            catalog_layout: config.skill_catalog_layout,
            catalog_deltas_enabled: config
                .features
                .enabled(farai_features::Feature::SkillCatalogDeltas),
            omit_descriptions: config
                .features
                .enabled(farai_features::Feature::OmitSkillDescriptions),
            max_context_tokens: config.skill_max_context_tokens,
            bundled_skills_enabled: config.bundled_skills_enabled(),
            cloud_skill_enabled: config.cloud_skill_enabled,
        }
    });
    let prompt_input = farai_core::build_prompt_input(
        config,
        input,
        /*state_db*/ None,
        Arc::new(extensions.build()),
        user_instructions_provider,
    )
    .await?;
    println!("{}", serde_json::to_string_pretty(&prompt_input)?);

    Ok(())
}

#[cfg(feature = "local-harness")]
async fn run_debug_models_command(
    cmd: DebugModelsCommand,
    root_config_overrides: CliConfigOverrides,
) -> anyhow::Result<()> {
    let catalog = if cmd.bundled {
        bundled_models_response()?
    } else {
        let cli_overrides = root_config_overrides
            .parse_overrides()
            .map_err(anyhow::Error::msg)?;
        let config = ConfigBuilder::default()
            .cli_overrides(cli_overrides)
            .build()
            .await?;
        let auth_manager =
            AuthManager::shared_from_config(&config, /*enable_codex_api_key_env*/ true).await?;
        let runtime_auth = if config.model_catalog.is_none()
            && config
                .features
                .enabled(farai_features::Feature::RuntimeAgentInstances)
        {
            let installation_id = farai_core::resolve_installation_id(&config.farai_home).await?;
            farai_core::build_runtime_auth_manager(
                &config,
                Arc::clone(&auth_manager),
                &installation_id,
            )
        } else {
            None
        };
        let models_manager = build_models_manager(&config, auth_manager, runtime_auth);
        models_manager
            .raw_model_catalog(
                RefreshStrategy::OnlineIfUncached,
                config.http_client_factory(),
            )
            .await
    };

    serde_json::to_writer(std::io::stdout(), &catalog)?;
    println!();
    Ok(())
}

#[cfg(feature = "local-harness")]
async fn run_debug_clear_memories_command(
    root_config_overrides: &CliConfigOverrides,
) -> anyhow::Result<()> {
    let cli_kv_overrides = root_config_overrides
        .parse_overrides()
        .map_err(anyhow::Error::msg)?;
    let config = ConfigBuilder::default()
        .cli_overrides(cli_kv_overrides)
        .build()
        .await?;

    let memories_path = config.sqlite_config().memories_db_path();
    let cleared_memories_db =
        StateRuntime::clear_memory_data_in_sqlite_home(config.sqlite_config()).await?;

    clear_memory_roots_contents(&config.farai_home).await?;

    let mut message = if cleared_memories_db {
        format!("Cleared memory state from {}.", memories_path.display())
    } else {
        format!("No memories db found at {}.", memories_path.display())
    };
    message.push_str(&format!(
        " Cleared memory directories under {}.",
        config.farai_home.display()
    ));

    println!("{message}");

    Ok(())
}

/// Prepend root-level overrides so they have lower precedence than
/// CLI-specific ones specified after the subcommand (if any).
fn prepend_config_flags(
    subcommand_config_overrides: &mut CliConfigOverrides,
    cli_config_overrides: CliConfigOverrides,
) {
    subcommand_config_overrides.prepend_root_overrides(cli_config_overrides);
}

fn reject_remote_mode_for_subcommand(
    remote: Option<&str>,
    remote_auth_token_env: Option<&str>,
    subcommand: &str,
) -> anyhow::Result<()> {
    if let Some(remote) = remote {
        anyhow::bail!(
            "`--remote {remote}` is only supported for interactive TUI commands, not `farai {subcommand}`"
        );
    }
    if remote_auth_token_env.is_some() {
        anyhow::bail!(
            "`--remote-auth-token-env` is only supported for interactive TUI commands, not `farai {subcommand}`"
        );
    }
    Ok(())
}

fn reject_unsupported_worktree_for_subcommand(
    root_worktree: bool,
    subcommand: &Option<Subcommand>,
) -> anyhow::Result<()> {
    let subcommand_worktree = match subcommand {
        Some(Subcommand::Exec(command)) => command.shared.worktree,
        Some(Subcommand::Resume(command)) => command.config_overrides.0.shared.worktree,
        Some(Subcommand::Fork(command)) => command.config_overrides.0.shared.worktree,
        Some(Subcommand::Archive(command)) | Some(Subcommand::Unarchive(command)) => {
            command.config_overrides.shared.worktree
        }
        Some(Subcommand::Delete(command)) => command.session.config_overrides.shared.worktree,
        Some(Subcommand::Queue(command)) => command.config_overrides.shared.worktree,
        _ => false,
    };

    if !root_worktree && !subcommand_worktree {
        return Ok(());
    }

    match subcommand {
        None => Ok(()),
        Some(Subcommand::Fork(command)) if command.session_id.is_some() && !command.last => Ok(()),
        Some(Subcommand::Fork(_)) => {
            anyhow::bail!("`farai fork --worktree` requires an explicit session ID")
        }
        Some(Subcommand::Exec(command)) => match &command.command {
            None | Some(ExecCommand::Fork(_)) => Ok(()),
            Some(ExecCommand::Resume(_)) => anyhow::bail!(
                "`--worktree` cannot resume an existing session; use `farai exec fork --worktree`"
            ),
            Some(ExecCommand::Review(_)) => {
                anyhow::bail!("`--worktree` is not supported for code review")
            }
        },
        _ => {
            anyhow::bail!(
                "`--worktree` supports new interactive sessions, `farai fork`, `farai exec`, and `farai exec fork`"
            )
        }
    }
}

fn reject_root_strict_config_for_subcommand(
    strict_config: bool,
    subcommand: &Option<Subcommand>,
) -> anyhow::Result<()> {
    if !strict_config {
        return Ok(());
    }

    match unsupported_subcommand_name_for_strict_config(subcommand) {
        Some(subcommand_name) => {
            reject_strict_config_for_unsupported_subcommand(strict_config, subcommand_name)
        }
        None => Ok(()),
    }
}

/// Return the selected subcommand name when a root-level `--strict-config`
/// flag should be rejected after parsing.
///
/// `--strict-config` is parsed on the root interactive CLI so commands like
/// `farai --strict-config` continue to work for the TUI and for wrappers that
/// forward root options into another command shape. Clap will still accept that
/// root flag before the dispatcher knows which subcommand the user selected, so
/// unsupported subcommands need an explicit post-parse reject path.
///
/// `Some(...)` returns the user-facing command name fragment to embed in the
/// rejection error, such as `mcp` or `app-server proxy`. `None` means the
/// selected command is allowed to inherit root `--strict-config`.
fn unsupported_subcommand_name_for_strict_config(
    subcommand: &Option<Subcommand>,
) -> Option<&'static str> {
    match subcommand {
        None
        | Some(Subcommand::Agents(_))
        | Some(Subcommand::Exec(_))
        | Some(Subcommand::Resume(_))
        | Some(Subcommand::Queue(_))
        | Some(Subcommand::Archive(_))
        | Some(Subcommand::Delete(_))
        | Some(Subcommand::Unarchive(_))
        | Some(Subcommand::Fork(_)) => None,
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Review(_) | Subcommand::ExecServer(_) | Subcommand::Doctor(_)) => None,
        #[cfg(feature = "local-harness")]
        Some(Subcommand::AppServer(app_server)) if app_server.subcommand.is_none() => None,
        #[cfg(feature = "local-harness")]
        Some(Subcommand::AppServer(app_server)) => {
            Some(app_server_subcommand_name(app_server.subcommand.as_ref()))
        }
        #[cfg(feature = "local-harness")]
        Some(Subcommand::RemoteControl(remote_control)) => Some(remote_control.subcommand_name()),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Runner(_)) => Some("runner"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Mcp(_)) => Some("mcp"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::MigrateRollouts(_)) => Some("migrate-rollouts"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::MigrateNfsDb(_)) => Some("migrate-nfs-db"),
        #[cfg(all(
            feature = "local-harness",
            any(target_os = "macos", target_os = "windows")
        ))]
        Some(Subcommand::App(_)) => Some("app"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Login(_)) => Some("login"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Platform(_)) => Some("platform"),
        #[cfg(not(feature = "local-harness"))]
        Some(
            Subcommand::Login(_)
            | Subcommand::Logout
            | Subcommand::Whoami
            | Subcommand::Projects(_)
            | Subcommand::Sessions(_)
            | Subcommand::Runner(_),
        ) => None,
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Logout(_)) => Some("logout"),
        Some(Subcommand::Completion(_)) => Some("completion"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Sandbox(_)) => Some("sandbox"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Debug(_)) => Some("debug"),
        Some(Subcommand::Execpolicy(_)) => Some("execpolicy"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::ResponsesApiProxy(_)) => Some("responses-api-proxy"),
        #[cfg(feature = "local-harness")]
        Some(Subcommand::Features(_)) => Some("features"),
    }
}

#[cfg(feature = "local-harness")]
fn reject_strict_config_for_app_server_subcommand(
    strict_config: bool,
    subcommand: Option<&AppServerSubcommand>,
) -> anyhow::Result<()> {
    if subcommand.is_none() {
        return Ok(());
    }
    reject_strict_config_for_unsupported_subcommand(
        strict_config,
        app_server_subcommand_name(subcommand),
    )
}

fn reject_strict_config_for_unsupported_subcommand(
    strict_config: bool,
    subcommand: &str,
) -> anyhow::Result<()> {
    if strict_config {
        anyhow::bail!("`--strict-config` is not supported for `farai {subcommand}`");
    }
    Ok(())
}

#[cfg(feature = "local-harness")]
fn reject_remote_mode_for_app_server_subcommand(
    remote: Option<&str>,
    remote_auth_token_env: Option<&str>,
    subcommand: Option<&AppServerSubcommand>,
) -> anyhow::Result<()> {
    let subcommand_name = app_server_subcommand_name(subcommand);
    reject_remote_mode_for_subcommand(remote, remote_auth_token_env, subcommand_name)
}

#[cfg(feature = "local-harness")]
fn app_server_subcommand_name(subcommand: Option<&AppServerSubcommand>) -> &'static str {
    match subcommand {
        None => "app-server",
        Some(AppServerSubcommand::Daemon(daemon)) => match daemon.subcommand {
            AppServerDaemonSubcommand::Bootstrap(_) => "app-server daemon bootstrap",
            AppServerDaemonSubcommand::Start => "app-server daemon start",
            AppServerDaemonSubcommand::Restart => "app-server daemon restart",
            AppServerDaemonSubcommand::Update { .. } => "app-server daemon update",
            AppServerDaemonSubcommand::EnableRemoteControl => {
                "app-server daemon enable-remote-control"
            }
            AppServerDaemonSubcommand::DisableRemoteControl => {
                "app-server daemon disable-remote-control"
            }
            AppServerDaemonSubcommand::Stop => "app-server daemon stop",
            AppServerDaemonSubcommand::Version => "app-server daemon version",
            AppServerDaemonSubcommand::PidUpdateLoop { .. } => "app-server daemon pid-update-loop",
        },
        Some(AppServerSubcommand::Proxy(_)) => "app-server proxy",
        Some(AppServerSubcommand::GenerateTs(_)) => "app-server generate-ts",
        Some(AppServerSubcommand::GenerateJsonSchema(_)) => "app-server generate-json-schema",
        Some(AppServerSubcommand::GenerateInternalJsonSchema(_)) => {
            "app-server generate-internal-json-schema"
        }
    }
}

#[cfg(feature = "local-harness")]
async fn print_app_server_daemon_output(command: AppServerLifecycleCommand) -> anyhow::Result<()> {
    let output = farai_app_server_daemon::run(command).await?;
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}

#[cfg(feature = "local-harness")]
fn updater_http_client_factory(
    config: anyhow::Result<farai_core::config::Config>,
) -> anyhow::Result<farai_http_client::HttpClientFactory> {
    let mut config = config?;
    farai_app_server::in_process::EmbeddedNetworkPolicy::default().activate(&mut config);
    Ok(config.http_client_factory())
}

#[cfg(feature = "local-harness")]
async fn print_app_server_remote_control_output(
    mode: AppServerRemoteControlMode,
) -> anyhow::Result<()> {
    let output = farai_app_server_daemon::set_remote_control(mode).await?;
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}

/// Resolve the platform cloud session a TUI should attach to into a remote
/// app-server endpoint carrying the platform token as its bearer. Also
/// resolves the session's execution environment selection (`--env` or every
/// paired environment) through a short-lived probe connection, since the
/// TUI only establishes its own connection afterwards.
async fn resolve_cloud_tui_endpoint(
    session: Option<String>,
    requested_envs: &[String],
) -> anyhow::Result<farai_tui::RemoteAppServerEndpoint> {
    let resolved = farai_platform_client::cloud::resolve_cloud_session(
        &farai_platform_client::credential_store::platform_credential_store()?,
        session.as_deref(),
    )
    .await?;
    let endpoint = farai_tui::RemoteAppServerEndpoint::WebSocket {
        websocket_url: resolved.endpoint.websocket_url.clone(),
        auth_token: Some(resolved.endpoint.access_token.clone()),
        wake_on_connect: true,
    };
    let session_id = resolved.endpoint.session_id.clone();
    let mut available = resolved.client.list_environments(&session_id).await?;
    farai_app_server_client::session_environments::attach_requested_runners(
        &resolved.client,
        &session_id,
        &mut available,
        requested_envs,
    )
    .await
    .map_err(|message| anyhow::anyhow!(message))?;
    let probe = farai_app_server_client::RemoteAppServerClient::connect(
        farai_app_server_client::RemoteAppServerConnectArgs {
            required_human_approval: false,
            endpoint: farai_app_server_client::RemoteAppServerEndpoint::WebSocket {
                websocket_url: resolved.endpoint.websocket_url,
                auth_token: Some(resolved.endpoint.access_token),
                wake_on_connect: true,
            },
            client_name: "farai_tui_env_probe".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            experimental_api: true,
            mcp_server_openai_form_elicitation: false,
            opt_out_notification_methods: Vec::new(),
            channel_capacity: farai_app_server_client::DEFAULT_REMOTE_CHANNEL_CAPACITY,
        },
    )
    .await?;
    let probe = farai_app_server_client::AppServerClient::Remote(probe);
    let selection = farai_app_server_client::session_environments::resolve_session_environments(
        &probe,
        &available,
        requested_envs,
    )
    .await
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    drop(probe);
    if let Some(hint) = &selection.hint {
        eprintln!("{hint}");
    }
    farai_tui::set_cloud_thread_environments(
        (!selection.environments.is_empty()).then_some(selection.environments),
    );
    Ok(endpoint)
}

async fn run_interactive_tui(
    mut interactive: TuiCli,
    remote: Option<String>,
    remote_auth_token_env: Option<String>,
    arg0_paths: Arg0DispatchPaths,
) -> std::io::Result<AppExitInfo> {
    if interactive.no_daemon && remote.is_some() {
        return Ok(AppExitInfo::fatal(
            "--no-daemon cannot be used with --remote.",
        ));
    }
    if let Some(prompt) = interactive.prompt.take() {
        // Normalize CRLF/CR to LF so CLI-provided text can't leak `\r` into TUI state.
        interactive.prompt = Some(prompt.replace("\r\n", "\n").replace('\r', "\n"));
    }

    if let Some(reason) = farai_tui::interactive_terminal_warning() {
        if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
            return Ok(AppExitInfo::fatal(format!(
                "{reason}. Refusing to start the interactive TUI because no terminal is available for a confirmation prompt (stdin/stderr is not a TTY). Run in a supported terminal or unset TERM."
            )));
        }

        eprintln!("WARNING: {reason}. farai's interactive TUI may not work in this terminal.");
        if !confirm("Continue anyway? [y/N]: ")? {
            return Ok(AppExitInfo::fatal(format!(
                "Refusing to start the interactive TUI because {reason}. Run in a supported terminal or unset TERM."
            )));
        }
    }

    let remote_endpoint = match resolve_remote_endpoint(remote, remote_auth_token_env.clone()) {
        Ok(remote_endpoint) => remote_endpoint,
        Err(err) if is_remote_auth_usage_error(&err) => {
            return Ok(AppExitInfo::fatal(err.to_string()));
        }
        Err(err) => return Err(err),
    };
    let remote_endpoint = match remote_endpoint {
        Some(endpoint) => Some(endpoint),
        None => {
            // Cloud target (ADR 0009): `--session` always picks a cloud
            // session; the cloud is the default target in the public build
            // and in any build once the machine has logged in to a platform.
            let cloud_is_default = (cfg!(not(feature = "local-harness"))
                || farai_platform_client::config::platform_logged_in())
                && !interactive.cloud.enabled;
            if interactive.session.is_some() || cloud_is_default {
                match resolve_cloud_tui_endpoint(interactive.session.clone(), &interactive.env)
                    .await
                {
                    Ok(endpoint) => Some(endpoint),
                    Err(err) => {
                        return Ok(AppExitInfo::fatal(format!("{err:#}")));
                    }
                }
            } else {
                None
            }
        }
    };
    if interactive.agents_overview && remote_endpoint.is_none() {
        if !std::io::stdin().is_terminal() {
            return Ok(AppExitInfo::fatal("stdin is not a terminal"));
        }
        if !std::io::stdout().is_terminal() {
            return Ok(AppExitInfo::fatal("stdout is not a terminal"));
        }
    }
    let start_tui = || {
        farai_tui::run_main(
            interactive.clone(),
            arg0_paths.clone(),
            farai_config::LoaderOverrides::default(),
            remote_endpoint.clone(),
        )
    };
    run_tui_with_recovery(start_tui, remote_auth_token_env.as_deref()).await
}

async fn run_tui_with_recovery<F, Fut>(
    mut start_tui: F,
    remote_auth_token_env: Option<&str>,
) -> std::io::Result<AppExitInfo>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<AppExitInfo>>,
{
    #[cfg(not(feature = "local-harness"))]
    {
        return run_tui_once(&mut start_tui, remote_auth_token_env).await;
    }
    #[cfg(feature = "local-harness")]
    {
        let mut attempted_backups = HashSet::new();
        loop {
            let err = match run_tui_once(&mut start_tui, remote_auth_token_env).await {
                Ok(exit_info) => return Ok(exit_info),
                Err(err) => err,
            };
            #[cfg(feature = "local-harness")]
            let Some(startup_error) = local_state_db::startup_error(&err) else {
                return Err(err);
            };
            #[cfg(feature = "local-harness")]
            if local_state_db::is_locked(startup_error.detail()) {
                local_state_db::print_locked_guidance(startup_error);
                return Ok(AppExitInfo::fatal(startup_error.to_string()));
            }
            #[cfg(feature = "local-harness")]
            if !local_state_db::is_auto_backup_recoverable(startup_error) {
                local_state_db::print_diagnostic_guidance(startup_error);
                return Ok(AppExitInfo::fatal(startup_error.to_string()));
            }
            #[cfg(feature = "local-harness")]
            if !attempted_backups.insert(startup_error.database_path().to_path_buf()) {
                local_state_db::print_diagnostic_guidance(startup_error);
                return Ok(AppExitInfo::fatal(startup_error.to_string()));
            }

            #[cfg(feature = "local-harness")]
            local_state_db::print_auto_backup_start(startup_error);
            #[cfg(feature = "local-harness")]
            match local_state_db::backup_files_for_fresh_start(startup_error).await {
                Ok(backups) => {
                    local_state_db::confirm_fresh_start_rebuild(startup_error, &backups)?
                }
                Err(backup_err) => {
                    local_state_db::print_diagnostic_guidance(startup_error);
                    return Ok(AppExitInfo::fatal(format!(
                        "failed to move damaged farai local database files into a backup folder automatically: {backup_err}"
                    )));
                }
            }
        }
    }
}

// Keep the large TUI future out of the CLI dispatcher's stack frame.
async fn run_tui_once<F, Fut>(
    start_tui: &mut F,
    remote_auth_token_env: Option<&str>,
) -> std::io::Result<AppExitInfo>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<AppExitInfo>>,
{
    match Box::pin(start_tui()).await {
        Ok(mut exit_info) => {
            if let Some(disconnect) = &mut exit_info.disconnect_info
                && let Some(env_var) = remote_auth_token_env
            {
                disconnect
                    .command
                    .extend(["--remote-auth-token-env".to_string(), env_var.to_string()]);
            }
            Ok(exit_info)
        }
        Err(err) => Err(err),
    }
}

fn is_remote_auth_usage_error(err: &std::io::Error) -> bool {
    err.to_string()
        .starts_with("`--remote-auth-token-env` requires")
}

fn confirm(prompt: &str) -> std::io::Result<bool> {
    eprintln!("{prompt}");

    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    let answer = input.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

/// Build the final `TuiCli` for a `farai resume` invocation.
fn finalize_resume_interactive(
    mut interactive: TuiCli,
    root_config_overrides: CliConfigOverrides,
    session_id: Option<String>,
    last: bool,
    show_all: bool,
    include_non_interactive: bool,
    mut resume_cli: TuiCli,
) -> TuiCli {
    // Start with the parsed interactive CLI so resume shares the same
    // configuration surface area as `farai` without additional flags.
    // Clap assigns the first positional to `session_id`. With `--last`, reinterpret it as the
    // prompt when no second positional prompt was provided.
    let resume_session_id = if last && resume_cli.prompt.is_none() {
        resume_cli.prompt = session_id;
        None
    } else {
        session_id
    };
    interactive.resume_picker = resume_session_id.is_none() && !last;
    interactive.resume_last = last;
    interactive.resume_session_id = resume_session_id;
    interactive.resume_show_all = show_all;
    interactive.resume_include_non_interactive = include_non_interactive;

    prepend_config_flags(&mut interactive.config_overrides, root_config_overrides);
    merge_interactive_cli_flags(&mut interactive, resume_cli);

    interactive
}

/// Build the final `TuiCli` for a `farai fork` invocation.
fn finalize_fork_interactive(
    mut interactive: TuiCli,
    root_config_overrides: CliConfigOverrides,
    session_id: Option<String>,
    last: bool,
    show_all: bool,
    mut fork_cli: TuiCli,
) -> TuiCli {
    // Start with the parsed interactive CLI so fork shares the same
    // configuration surface area as `farai` without additional flags.
    // Clap assigns the first positional to `session_id`. With `--last`, reinterpret it as the
    // prompt when no second positional prompt was provided.
    let fork_session_id = if last && fork_cli.prompt.is_none() {
        fork_cli.prompt = session_id;
        None
    } else {
        session_id
    };
    interactive.fork_picker = fork_session_id.is_none() && !last;
    interactive.fork_last = last;
    interactive.fork_session_id = fork_session_id;
    interactive.fork_show_all = show_all;

    prepend_config_flags(&mut interactive.config_overrides, root_config_overrides);
    merge_interactive_cli_flags(&mut interactive, fork_cli);

    interactive
}

fn finalize_session_archive_interactive(
    mut interactive: TuiCli,
    root_config_overrides: CliConfigOverrides,
    archive_cli: SessionArchiveConfigOverrides,
) -> TuiCli {
    let SessionArchiveConfigOverrides {
        shared,
        strict_config,
        config_overrides,
    } = archive_cli;
    interactive.shared.apply_subcommand_overrides(shared);
    if strict_config {
        interactive.strict_config = true;
    }
    interactive
        .config_overrides
        .raw_overrides
        .extend(config_overrides.raw_overrides);
    prepend_config_flags(&mut interactive.config_overrides, root_config_overrides);
    interactive
}

/// Merge flags provided to runtime wrapper commands so they take precedence over any root-level
/// flags. Only overrides fields explicitly set on the subcommand-scoped CLI. Also appends
/// `-c key=value` overrides with highest precedence.
fn merge_interactive_cli_flags(interactive: &mut TuiCli, mut subcommand_cli: TuiCli) {
    // Extract the preset before merging launch flags so it cannot erase root permissions
    // or force an embedded server. Keep its position relative to explicit -c overrides.
    if interactive.auto_review || subcommand_cli.auto_review {
        let overrides_root_permissions = subcommand_cli.auto_review;
        let mut config = interactive.config_overrides.clone();
        interactive
            .shared
            .take_auto_review_config_overrides(&mut config);
        config.raw_overrides.extend(
            subcommand_cli
                .config_overrides
                .raw_overrides
                .iter()
                .cloned(),
        );
        subcommand_cli
            .shared
            .take_auto_review_config_overrides(&mut config);
        interactive.initial_approval_preset = Some(farai_tui::InitialApprovalPreset {
            config,
            overrides_root_permissions,
        });
    }

    let TuiCli {
        mut cloud,
        shared,
        strict_config,
        approval_policy,
        web_search,
        no_alt_screen,
        no_daemon,
        prompt,
        config_overrides,
        ..
    } = subcommand_cli;
    cloud.inherit(std::mem::take(&mut interactive.cloud));
    interactive.cloud = cloud;
    interactive
        .shared
        .apply_subcommand_overrides(shared.into_inner());
    if let Some(approval) = approval_policy {
        interactive.approval_policy = Some(approval);
    }
    if web_search {
        interactive.web_search = true;
    }
    interactive.no_alt_screen |= no_alt_screen;
    interactive.no_daemon |= no_daemon;
    if strict_config {
        interactive.strict_config = true;
    }
    if let Some(prompt) = prompt {
        // Normalize CRLF/CR to LF so CLI-provided text can't leak `\r` into TUI state.
        interactive.prompt = Some(prompt.replace("\r\n", "\n").replace('\r', "\n"));
    }

    interactive
        .config_overrides
        .raw_overrides
        .extend(config_overrides.raw_overrides);
}

fn print_completion(cmd: CompletionCommand) {
    let mut app = MultitoolCli::command();
    let name = "farai";
    generate(cmd.shell, &mut app, name, &mut std::io::stdout());
}


#[cfg(all(test, unix))]
#[path = "daemon_update_tests.rs"]
mod daemon_update_tests;
