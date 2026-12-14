use anyhow::Context;
use anyhow::Result;
use farai_app_server::in_process::EmbeddedNetworkPolicy;
use farai_config::CloudConfigBundleLoader;
use farai_core::config::Config;
use farai_core::config::ConfigBuilder;
use farai_core::config::ConfigOverrides;
use farai_core::config::LoaderOverrides;
use farai_core::config::find_codex_home;
use farai_utils_absolute_path::AbsolutePathBuf;
use farai_utils_cli::CliConfigOverrides;

pub async fn load_config(
    config_overrides: &CliConfigOverrides,
    loader_overrides: LoaderOverrides,
) -> Result<Config> {
    load_config_with_resolution(config_overrides, loader_overrides, /*resolution*/ None).await
}

pub(crate) async fn load_config_with_resolution(
    config_overrides: &CliConfigOverrides,
    loader_overrides: LoaderOverrides,
    resolution: Option<&farai_config::ConfigServerResolution>,
) -> Result<Config> {
    let mut config = config_builder(
        config_overrides,
        loader_overrides,
        ConfigOverrides::default(),
        resolution,
    )
    .await?
    .build()
    .await
    .context("failed to load configuration")?;
    config.config_layer_stack.ensure_config_server_applied()?;
    EmbeddedNetworkPolicy::default().activate(&mut config);
    Ok(config)
}

pub async fn config_builder(
    config_overrides: &CliConfigOverrides,
    loader_overrides: LoaderOverrides,
    harness_overrides: ConfigOverrides,
    _resolution: Option<&farai_config::ConfigServerResolution>,
) -> Result<ConfigBuilder> {
    let cli_overrides = config_overrides
        .parse_overrides()
        .map_err(anyhow::Error::msg)?;
    let farai_home = find_codex_home().context("failed to resolve FARAI_HOME")?;
    let cwd = match harness_overrides.cwd.as_deref() {
        Some(cwd) => AbsolutePathBuf::relative_to_current_dir(cwd),
        None => AbsolutePathBuf::current_dir(),
    }
    .context("failed to resolve current directory")?;
    let cloud_config_bundle = CloudConfigBundleLoader::default();

    Ok(ConfigBuilder::default()
        .farai_home(farai_home.to_path_buf())
        .cli_overrides(cli_overrides)
        .loader_overrides(loader_overrides)
        .harness_overrides(harness_overrides)
        .cloud_config_bundle(cloud_config_bundle)
        .fallback_cwd(Some(cwd.to_path_buf())))
}
