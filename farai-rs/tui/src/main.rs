// Release builds exceed rustc's default query depth when laying out the async
// MessageProcessor::handle_initialized_client_request future.
#![recursion_limit = "256"]

use clap::Parser;
use farai_arg0::Arg0DispatchPaths;
use farai_arg0::arg0_dispatch_or_else;
use farai_config::LoaderOverrides;
use farai_tui::Cli;
use farai_tui::ExitReason;
use farai_tui::run_main;
use farai_utils_cli::CliConfigOverrides;
use std::io::Write;

#[derive(Parser, Debug)]
struct TopCli {
    #[clap(flatten)]
    config_overrides: CliConfigOverrides,

    /// Connect the TUI to a remote app server endpoint.
    ///
    /// Accepted forms: `ws://host:port`, `wss://host:port`, `unix://`, or `unix://PATH`.
    #[arg(long = "remote", value_name = "ADDR")]
    remote: Option<String>,

    /// Name of the environment variable containing the bearer token to send to
    /// a remote app server websocket.
    #[arg(long = "remote-auth-token-env", value_name = "ENV_VAR")]
    remote_auth_token_env: Option<String>,

    #[clap(flatten)]
    inner: Cli,
}

fn main() -> anyhow::Result<()> {
    farai_build_info::initialize!();
    arg0_dispatch_or_else(|arg0_paths: Arg0DispatchPaths| async move {
        let top_cli = TopCli::parse();
        let explicit_remote_endpoint = farai_tui::resolve_remote_endpoint(
            top_cli.remote.clone(),
            top_cli.remote_auth_token_env.clone(),
        )?;
        let mut inner = top_cli.inner;
        inner.shared.override_usage =
            farai_utils_cli::OverrideUsage::capture(&top_cli.config_overrides)
                .map_err(anyhow::Error::msg)?;
        inner
            .config_overrides
            .raw_overrides
            .splice(0..0, top_cli.config_overrides.raw_overrides);
        let exit_info = run_main(
            inner,
            arg0_paths,
            LoaderOverrides::default(),
            explicit_remote_endpoint,
        )
        .await?;
        let is_fatal = match &exit_info.exit_reason {
            ExitReason::Fatal(message) => {
                eprintln!("ERROR: {message}");
                true
            }
            ExitReason::UserRequested | ExitReason::TurnInterrupted => false,
        };

        exit_info.print_exit_messages();
        if is_fatal {
            std::io::stdout().flush()?;
            std::process::exit(1);
        }
        Ok(())
    })
}
