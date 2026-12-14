//! Plugin mention capability enrichment for the TUI.
//!
//! Mention inventory comes from app-server `plugin/installed` so loading
//! mentions does not fetch the browsable plugin catalog. The API exposes
//! plugin-level mention metadata, but not effective per-session capability summaries.

use super::*;
use farai_app_server_protocol::PluginAvailability;
use farai_app_server_protocol::PluginInstalledParams;
use farai_app_server_protocol::PluginInstalledResponse;
use farai_app_server_protocol::PluginSource;
use farai_app_server_protocol::PluginSummary;
use farai_app_server_protocol::RequestId;
use farai_plugin::PluginCapabilitySummary;

pub(super) async fn fetch_plugin_mentions(
    request_handle: AppServerRequestHandle,
    request_id: Uuid,
    cwd: PathBuf,
    mode: crate::ThreadParamsMode,
) -> Result<Vec<PluginCapabilitySummary>> {
    let cwds = if mode == crate::ThreadParamsMode::Cloud {
        None
    } else {
        let cwd =
            AbsolutePathBuf::try_from(cwd).wrap_err("plugin installed cwd must be absolute")?;
        Some(vec![cwd])
    };
    let request_id = RequestId::String(format!("plugin-installed-{request_id}"));
    let response = request_handle
        .request_typed(ClientRequest::PluginInstalled {
            request_id,
            params: PluginInstalledParams {
                cwds,
                install_suggestion_plugin_names: None,
            },
        })
        .await
        .wrap_err("plugin/installed failed in TUI")?;
    Ok(plugin_mentions_from_installed_response(response, mode))
}

fn plugin_mentions_from_installed_response(
    response: PluginInstalledResponse,
    mode: crate::ThreadParamsMode,
) -> Vec<PluginCapabilitySummary> {
    response
        .marketplaces
        .into_iter()
        .flat_map(|marketplace| {
            let marketplace_name = marketplace.name;
            marketplace.plugins.into_iter().filter_map(move |plugin| {
                plugin_mention_from_summary(&marketplace_name, plugin, mode)
            })
        })
        .collect()
}

fn plugin_is_eligible_for_mentions(plugin: &PluginSummary) -> bool {
    plugin.installed && plugin.enabled && plugin.availability != PluginAvailability::DisabledByAdmin
}

fn plugin_mention_from_summary(
    marketplace_name: &str,
    plugin: PluginSummary,
    mode: crate::ThreadParamsMode,
) -> Option<PluginCapabilitySummary> {
    if !plugin_is_eligible_for_mentions(&plugin) {
        return None;
    }

    let (config_name, namespace) = if mode == crate::ThreadParamsMode::Cloud {
        if plugin.source != PluginSource::Remote || plugin.disabled_reason.is_some() {
            return None;
        }
        (
            plugin
                .remote_plugin_id
                .clone()
                .filter(|id| !id.is_empty())?,
            // Plugin names may contain dots, which delimit composer mentions.
            plugin.name.replace('.', "-"),
        )
    } else {
        (plugin.id.clone(), plugin.name.clone())
    };

    Some(PluginCapabilitySummary {
        config_name,
        display_name: plugin_mention_display_name(&plugin),
        plugin_namespace: Some(namespace),
        description: plugin_mention_description(marketplace_name, &plugin),
        has_skills: false,
        mcp_server_names: Vec::new(),
        app_connector_ids: Vec::new(),
    })
}

fn plugin_mention_display_name(plugin: &PluginSummary) -> String {
    plugin
        .interface
        .as_ref()
        .and_then(|interface| interface.display_name.as_deref())
        .map(str::trim)
        .filter(|display_name| !display_name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| plugin.name.clone())
}

fn plugin_mention_description(marketplace_name: &str, plugin: &PluginSummary) -> Option<String> {
    plugin
        .interface
        .as_ref()
        .and_then(|interface| interface.short_description.as_deref())
        .map(str::trim)
        .filter(|description| !description.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let marketplace_name = marketplace_name.trim();
            (!marketplace_name.is_empty()).then(|| marketplace_name.to_string())
        })
}

