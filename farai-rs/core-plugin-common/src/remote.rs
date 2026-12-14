//! Source-neutral remote plugin and Cloud skill identifiers.

use url::Url;

pub const FARAI_CURATED_MARKETPLACE_NAME: &str = "farai-curated";
pub const OPENAI_API_CURATED_MARKETPLACE_NAME: &str = "openai-api-curated";
pub const REMOTE_GLOBAL_MARKETPLACE_NAME: &str = "farai-curated-remote";
pub const REMOTE_CREATED_BY_ME_MARKETPLACE_NAME: &str = "created-by-me-remote";
pub const REMOTE_WORKSPACE_MARKETPLACE_NAME: &str = "workspace-directory";
pub const REMOTE_WORKSPACE_SHARED_WITH_ME_MARKETPLACE_NAME: &str = "workspace-shared-with-me";
pub const REMOTE_WORKSPACE_SHARED_WITH_ME_PRIVATE_MARKETPLACE_NAME: &str =
    "workspace-shared-with-me-private";
pub const REMOTE_WORKSPACE_SHARED_WITH_ME_UNLISTED_MARKETPLACE_NAME: &str =
    "workspace-shared-with-me-unlisted";

pub fn is_openai_curated_marketplace_name(marketplace_name: &str) -> bool {
    marketplace_name == FARAI_CURATED_MARKETPLACE_NAME
        || marketplace_name == OPENAI_API_CURATED_MARKETPLACE_NAME
}

pub fn is_valid_remote_plugin_id(plugin_id: &str) -> bool {
    !plugin_id.is_empty()
        && plugin_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '~')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSkill {
    /// Canonical Cloud reference, when one is available.
    pub uri: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub plugin_name: Option<String>,
}

pub fn is_cloud_skill_uri(uri: &str) -> bool {
    uri.starts_with("skill://")
        && uri.len() <= 1024
        && !uri.chars().any(|ch| {
            ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>' | '(' | ')' | '\\')
        })
        && Url::parse(uri).is_ok_and(|url| {
            url.as_str() == uri
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.host_str().is_some_and(|host| {
                    if host == "system" {
                        return url
                            .path()
                            .strip_prefix('/')
                            .and_then(|path| path.split_once('/'))
                            .and_then(|(id, name)| builtin_skill_uri(id, name))
                            .is_some_and(|canonical| canonical == uri);
                    }
                    let count = if host == "user" {
                        2
                    } else if is_valid_remote_plugin_id(host)
                        && ["plugin_", "Plugin_", "plugins_", "plugins~Plugin_"]
                            .into_iter()
                            .any(|prefix| {
                                host.strip_prefix(prefix).is_some_and(|id| !id.is_empty())
                            })
                    {
                        1
                    } else {
                        return false;
                    };
                    url.path_segments().is_some_and(|mut segments| {
                        (0..count)
                            .all(|_| segments.next().is_some_and(|segment| !segment.is_empty()))
                            && segments.next().is_none()
                    })
                })
        })
}

#[doc(hidden)]
pub fn is_valid_skill_name(name: &str) -> bool {
    name.len() <= 64
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

#[doc(hidden)]
pub fn builtin_skill_uri(id: &str, name: &str) -> Option<String> {
    (id.strip_prefix("system_")
        .is_some_and(|suffix| !suffix.is_empty())
        && id.len() <= 256
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        && is_valid_skill_name(name))
    .then(|| format!("skill://system/{id}/{name}"))
}
