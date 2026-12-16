//! Non-secret cloud state in `$FARAI_HOME/cloud.toml`.

use serde::Deserialize;
use serde::Serialize;
use std::path::Path;
use std::path::PathBuf;

pub const CLOUD_CONFIG_FILE: &str = "cloud.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudConfig {
    /// Base URL of the control-api, e.g. `https://api.farai.example`.
    pub api_url: String,
    /// Org selected at login; used when re-exchanging refreshed tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    /// Project new sessions are created in (ADR 0009 CLI section).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_project: Option<String>,
}

pub fn cloud_config_path(home: &Path) -> PathBuf {
    home.join(CLOUD_CONFIG_FILE)
}

pub fn load_cloud_config_from(path: &Path) -> anyhow::Result<Option<CloudConfig>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => {
            let config: CloudConfig = toml::from_str(&contents)
                .map_err(|err| anyhow::anyhow!("invalid {}: {err}", path.display()))?;
            Ok(Some(config))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub fn save_cloud_config_to(path: &Path, config: &CloudConfig) -> anyhow::Result<()> {
    let contents = toml::to_string_pretty(config)?;
    std::fs::write(path, contents)?;
    // cloud.toml never carries secrets, but keep it owner-only anyway: the
    // org/project ids are tenant metadata.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Load `$FARAI_HOME/cloud.toml`. Missing file means "not logged in".
pub fn load_cloud_config() -> anyhow::Result<Option<CloudConfig>> {
    let home = farai_utils_home_dir::find_codex_home()?;
    load_cloud_config_from(&cloud_config_path(home.as_path()))
}

/// Whether this machine has logged in to a farai platform (`cloud.toml`
/// exists): such builds target the cloud by default even when they carry the
/// local harness.
pub fn platform_logged_in() -> bool {
    matches!(load_cloud_config(), Ok(Some(_)))
}

pub fn save_cloud_config(config: &CloudConfig) -> anyhow::Result<()> {
    let home = farai_utils_home_dir::find_codex_home()?;
    std::fs::create_dir_all(home.as_path())?;
    save_cloud_config_to(&cloud_config_path(home.as_path()), config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = cloud_config_path(dir.path());
        let config = CloudConfig {
            api_url: "https://api.example.com".into(),
            org_id: Some("org-1".into()),
            default_project: Some("proj-1".into()),
        };
        save_cloud_config_to(&path, &config).unwrap();
        assert_eq!(load_cloud_config_from(&path).unwrap(), Some(config));
    }

    #[test]
    fn missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load_cloud_config_from(&cloud_config_path(dir.path())).unwrap(),
            None
        );
    }

    #[test]
    fn cloud_toml_contains_no_secret_keys() {
        // Guardrail for the ADR contract: secrets must never be written to a
        // plain file, so the serialized form must not even have fields for
        // them.
        let config = CloudConfig {
            api_url: "https://api.example.com".into(),
            org_id: Some("org-1".into()),
            default_project: None,
        };
        let serialized = toml::to_string_pretty(&config).unwrap();
        for forbidden in ["token", "secret", "password", "key"] {
            assert!(
                !serialized.to_ascii_lowercase().contains(forbidden),
                "cloud.toml must not contain `{forbidden}`: {serialized}"
            );
        }
    }
}
