//! Execute noninteractive turns via an external app server or native Cloud connection.

use super::*;
use anyhow::Context;
use farai_app_server_client::EnvironmentSelection;
use farai_app_server_client::RemoteAppServerClient;
use farai_app_server_client::RemoteAppServerConnectArgs;
use farai_app_server_client::RemoteAppServerEndpoint;
#[cfg(feature = "local-harness")]
use farai_app_server_client::cloud_backend;

pub(super) async fn run(
    cli: Cli,
    endpoint: RemoteAppServerEndpoint,
    cloud: Option<(farai_platform_client::client::PlatformClient, String)>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !cli.trust
            && !cli.ignore_user_config
            && !cli.ignore_rules
            && !cli.strict_config
            && !cli.ephemeral
            && cli.thread_source.is_none()
            && cli.cyber_access_program.is_none()
            && cli.output_schema.is_none()
            && cli.images.is_empty()
            && !matches!(&cli.command, Some(ExecCommand::Resume(args)) if !args.images.is_empty())
            && !cli.oss
            && cli.oss_provider.is_none()
            && cli.config_profile_v2.is_none()
            && cli.sandbox_mode.is_none()
            && !cli.auto_review
            && !cli.dangerously_bypass_approvals_and_sandbox
            && !cli.bypass_hook_trust
            && cli.cwd.is_none()
            && !cli.worktree
            && cli.add_dir.is_empty(),
        "--remote supports prompt, resume by UUID, model, reasoning effort, and output options; configure other agent settings on the server"
    );
    let mut model = None;
    let mut effort = None;
    for (key, value) in cli
        .config_overrides
        .parse_overrides()
        .map_err(anyhow::Error::msg)?
    {
        match key.as_str() {
            "model" => {
                model = Some(
                    serde_json::from_value::<String>(serde_json::to_value(value)?)
                        .context("invalid model override: expected a string")?,
                );
            }
            "model_reasoning_effort" => {
                effort = Some(
                    serde_json::from_value::<farai_protocol::openai_models::ReasoningEffort>(
                        serde_json::to_value(value)?,
                    )
                    .context("invalid model_reasoning_effort override")?,
                );
            }
            _ => anyhow::bail!(
                "--remote does not support config override `{key}`; configure it on the server"
            ),
        }
    }
    // Match local exec precedence: --model wins over -c model=... .
    let model = cli.model.clone().or(model);
    let turn = prepare(
        cli.command,
        cli.prompt,
        Vec::new(),
        cli.color,
        cli.last_message_file,
        cli.json,
    )?;
    let client = AppServerClient::Remote(
        RemoteAppServerClient::connect(RemoteAppServerConnectArgs {
            required_human_approval: false,
            endpoint,
            client_name: "farai_exec".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            experimental_api: true,
            mcp_server_openai_form_elicitation: false,
            opt_out_notification_methods: Vec::new(),
            channel_capacity: farai_app_server_client::DEFAULT_REMOTE_CHANNEL_CAPACITY,
        })
        .await?,
    );
    let environments = resolve_execution_environments(&client, &cloud, &cli.env).await?;
    run_turn(client, turn, model, effort, /*environment*/ None, environments).await
}

/// Resolves the `thread/start`/`turn/start` environment selection for remote
/// runs. Cloud sessions select every paired environment by default (runners
/// first) or the `--env` names given; explicit `--remote` endpoints only
/// resolve `--env` values as bare environment ids, since no control-api
/// session is known. Prints the one-line hint when nothing was selected.
async fn resolve_execution_environments(
    client: &AppServerClient,
    cloud: &Option<(farai_platform_client::client::PlatformClient, String)>,
    requested: &[String],
) -> anyhow::Result<Option<Vec<farai_app_server_protocol::TurnEnvironmentParams>>> {
    use farai_app_server_client::session_environments::resolve_session_environments;
    use farai_platform_client::client::EnvironmentInfo;

    let selection = match cloud {
        Some((platform, session_id)) => {
            let available = platform.list_environments(session_id).await?;
            resolve_session_environments(client, &available, requested, session_id).await.map_err(|error| anyhow::anyhow!("{error}"))?
        }
        None if !requested.is_empty() => {
            let bare: Vec<EnvironmentInfo> = requested
                .iter()
                .map(|id| EnvironmentInfo {
                    id: id.clone(),
                    name: id.clone(),
                    kind: String::new(),
                    status: "paired".to_string(),
                })
                .collect();
            resolve_session_environments(client, &bare, requested, /*session_id*/ "").await.map_err(|error| anyhow::anyhow!("{error}"))?
        }
        None => return Ok(None),
    };
    if let Some(hint) = &selection.hint {
        eprintln!("{hint}");
    }
    if selection.environments.is_empty() {
        return Ok(None);
    }
    Ok(Some(selection.environments))
}

pub(super) fn validate_cloud(cli: &Cli) -> anyhow::Result<()> {
    cli.cloud
        .validate(
            &cli.shared,
            &cli.config_overrides,
            matches!(cli.command, Some(ExecCommand::Resume(_))),
        )
        .map_err(anyhow::Error::msg)?;
    if !cli.cloud.enabled {
        return Ok(());
    }
    anyhow::ensure!(
        cli.remote.is_none() && cli.remote_auth_token_env.is_none(),
        "--cloud cannot be combined with --remote"
    );
    anyhow::ensure!(
        !cli.trust
            && !cli.ephemeral
            && !cli.ignore_rules
            && cli.thread_source.is_none()
            && cli.cyber_access_program.is_none()
            && cli.output_schema.is_none(),
        "--cloud does not support --trust, --ephemeral, --ignore-rules, --thread-source, --cyber-access-program or --output-schema"
    );
    anyhow::ensure!(
        !matches!(
            cli.command,
            Some(ExecCommand::Fork(_) | ExecCommand::Review(_))
        ),
        "Cloud does not support exec fork or review"
    );
    anyhow::ensure!(
        cli.env.is_empty(),
        "--cloud cannot be combined with --env; session environments belong to cloud sessions, not the Cloud backend"
    );
    Ok(())
}

#[cfg(feature = "local-harness")]
pub(super) async fn run_cloud(
    turn: PreparedTurn,
    config: &Config,
    model: Option<String>,
    saved_environment: Option<String>,
    loader_overrides: LoaderOverrides,
    strict_config: bool,
) -> anyhow::Result<()> {
    let client = cloud_backend::connect_cli(
        config,
        loader_overrides,
        strict_config,
    )
    .await
    .map_err(|err| anyhow::anyhow!("{err}"))?;
    let environment = match saved_environment {
        Some(id) => Some(EnvironmentSelection::Saved(id)),
        None if turn.session_id.is_none() => {
            cloud_backend::project_from_local_cwd(config.cwd.as_path())
                .await
                .map(EnvironmentSelection::Project)
        }
        None => None,
    };
    run_turn(client, turn, model, /*effort*/ None, environment, /*environments*/ None).await
}

pub(super) struct PreparedTurn {
    session_id: Option<String>,
    input: Vec<farai_app_server_protocol::UserInput>,
    processor: Box<dyn EventProcessor>,
    bound_output: Option<farai_exec_server::BoundOutput>,
}

pub(super) fn prepare(
    command: Option<ExecCommand>,
    prompt: Option<String>,
    mut images: Vec<PathBuf>,
    color: cli::Color,
    last_message_file: Option<PathBuf>,
    json: bool,
) -> anyhow::Result<PreparedTurn> {
    let (session_id, prompt) = match command {
        None => (None, prompt),
        Some(ExecCommand::Resume(args)) => {
            anyhow::ensure!(
                !args.last && !args.all,
                "remote resume requires a thread UUID"
            );
            let id = args
                .session_id
                .filter(|id| Uuid::parse_str(id).is_ok())
                .ok_or_else(|| anyhow::anyhow!("remote resume requires a thread UUID"))?;
            images.extend(args.images);
            (Some(id), args.prompt.or(prompt))
        }
        _ => anyhow::bail!("--remote supports exec and exec resume"),
    };
    let prompt = resolve_prompt_with_stdin_context(prompt);
    let mut input = Vec::new();
    // Bound aggregate memory while preparing inline images. The Cloud client
    // enforces the tighter encoded request limit before submitting the turn.
    let mut image_bytes = 0;
    for path in images {
        let mut image = UserInput::LocalImage { path, detail: None };
        farai_user_input::snapshot_local_user_input(&mut image)?;
        if let UserInput::Image {
            image: farai_protocol::models::ImageReference::Inline { image_url },
            ..
        } = &image
        {
            image_bytes += image_url.len();
            anyhow::ensure!(
                image_bytes <= 4 * 1024 * 1024,
                "Cloud image attachments exceed 4 MiB"
            );
        }
        input.push(image.into());
    }
    input.push(farai_app_server_protocol::UserInput::Text {
        text: prompt,
        text_elements: Vec::new(),
    });
    let bound_output = last_message_file
        .as_deref()
        .map(farai_exec_server::BoundOutput::open)
        .transpose()?;
    let processor: Box<dyn EventProcessor> = if json {
        Box::new(EventProcessorWithJsonOutput::new(last_message_file))
    } else {
        let ansi = match color {
            cli::Color::Always => true,
            cli::Color::Never => false,
            cli::Color::Auto => supports_color::on_cached(Stream::Stderr).is_some(),
        };
        Box::new(EventProcessorWithHumanOutput::create_with_ansi(
            ansi,
            /*config*/ None,
            last_message_file,
        ))
    };
    Ok(PreparedTurn {
        session_id,
        input,
        processor,
        bound_output,
    })
}

async fn run_turn(
    client: AppServerClient,
    turn: PreparedTurn,
    model: Option<String>,
    effort: Option<farai_protocol::openai_models::ReasoningEffort>,
    environment: Option<EnvironmentSelection>,
    environments: Option<Vec<farai_app_server_protocol::TurnEnvironmentParams>>,
) -> anyhow::Result<()> {
    let PreparedTurn {
        session_id,
        input,
        mut processor,
        bound_output,
    } = turn;
    let is_cloud = matches!(client, AppServerClient::Cloud(_));
    let mut ids = RequestIdSequencer::new();
    let is_resume = session_id.is_some();
    let (thread, policy, reviewer) = if let Some(thread_id) = session_id {
        let response = client
            .request_typed::<ThreadResumeResponse>(ClientRequest::ThreadResume {
                request_id: ids.next(),
                params: ThreadResumeParams {
                    thread_id,
                    exclude_turns: true,
                    ..Default::default()
                },
            })
            .await?;
        (
            response.thread,
            response.approval_policy,
            response.approvals_reviewer,
        )
    } else {
        let request_id = ids.next();
        let params = ThreadStartParams {
            model: model.clone(),
            environments: environments.clone(),
            ..Default::default()
        };
        let started: ThreadStartResponse = match environment {
            Some(environment) => {
                client
                    .request_handle()
                    .start_cloud_thread_with_environment(request_id, params, environment)
                    .await?
            }
            None => {
                client
                    .request_typed(ClientRequest::ThreadStart { request_id, params })
                    .await?
            }
        };
        (
            started.thread,
            started.approval_policy,
            started.approvals_reviewer,
        )
    };
    anyhow::ensure!(
        !matches!(
            thread.status,
            farai_app_server_protocol::ThreadStatus::Active { .. }
        ),
        "remote thread already has an active turn"
    );
    #[cfg(unix)]
    let interrupt_output = processor.output().enable_interrupts()?;
    processor.print_thread_started(&thread.id);
    approval_warning::warn_if_human_approval(policy, reviewer, /*flags_supported*/ false);
    let (interrupt_tx, interrupt_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = interrupt_tx.send(());
            #[cfg(unix)]
            let _ = interrupt_output.send(event_processor::WriteStatus::Interrupted);
        }
    });
    let message_id = is_cloud.then(|| ThreadId::new().to_string());
    let response = client
        .request_typed(ClientRequest::TurnStart {
            request_id: ids.next(),
            params: TurnStartParams {
                thread_id: thread.id.clone(),
                turn_trigger: Some("exec".into()),
                client_user_message_id: message_id.clone(),
                environments: if is_resume {
                    environments.clone()
                } else {
                    None
                },
                input,
                // Cloud exec selects its model at thread creation. Remote overrides
                // apply to the submitted turn, including on resume.
                model: if is_cloud { None } else { model },
                effort,
                ..Default::default()
            },
        })
        .await;
    // Cloud reports local preflight rejections as JSON-RPC invalid params.
    let response: TurnStartResponse = match message_id {
        Some(_) if matches!(&response, Err(TypedRequestError::Server { source, .. }) if source.code == -32602) => {
            response?
        }
        Some(id) => response.with_context(|| {
            format!(
                "Check Cloud thread {} (message {id}) before retrying submission",
                thread.id
            )
        })?,
        None => response?,
    };
    finish_turn(
        client,
        ids,
        ExecTurn {
            // Another client can start a turn on a shared thread.
            follow_goals: false,
            thread_id: thread.id,
            turn_id: response.turn.id,
            pending_review: None,
            ephemeral: thread.ephemeral,
            history_mode: thread.history_mode,
        },
        processor,
        bound_output,
        interrupt_rx,
    )
    .await
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
