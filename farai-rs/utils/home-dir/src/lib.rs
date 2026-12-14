use dirs::config_dir;
use dirs::home_dir;
use farai_utils_absolute_path::AbsolutePathBuf;
use std::path::PathBuf;

pub const FARAI_HOME_ENV_VAR: &str = "FARAI_HOME";
pub const CODEX_HOME_ENV_VAR: &str = "CODEX_HOME";

/// Returns the path to the farai configuration directory.
///
/// `FARAI_HOME` takes precedence. `CODEX_HOME` is still honored so existing
/// installations and tests keep working during the rename. If neither is set,
/// the default is `<config dir>/farai` (for example `~/.config/farai`).
///
/// - If either variable is set, the value must exist and be a directory. The
///   value will be canonicalized and this function will Err otherwise.
/// - If no variable is set, this function does not verify that the directory
///   exists.
pub fn find_codex_home() -> std::io::Result<AbsolutePathBuf> {
    let home_env = std::env::var(FARAI_HOME_ENV_VAR)
        .ok()
        .filter(|val| !val.is_empty())
        .or_else(|| {
            std::env::var(CODEX_HOME_ENV_VAR)
                .ok()
                .filter(|val| !val.is_empty())
        });
    find_codex_home_from_env(home_env.as_deref())
}

fn find_codex_home_from_env(home_env: Option<&str>) -> std::io::Result<AbsolutePathBuf> {
    match home_env {
        Some(val) => {
            let path = PathBuf::from(val);
            let metadata = std::fs::metadata(&path).map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{FARAI_HOME_ENV_VAR} points to {val:?}, but that path does not exist"),
                ),
                _ => std::io::Error::new(
                    err.kind(),
                    format!("failed to read {FARAI_HOME_ENV_VAR} {val:?}: {err}"),
                ),
            })?;

            if !metadata.is_dir() {
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "{FARAI_HOME_ENV_VAR} points to {val:?}, but that path is not a directory"
                    ),
                ))
            } else {
                let canonical = path.canonicalize().map_err(|err| {
                    std::io::Error::new(
                        err.kind(),
                        format!("failed to canonicalize {FARAI_HOME_ENV_VAR} {val:?}: {err}"),
                    )
                })?;
                AbsolutePathBuf::from_absolute_path(canonical)
            }
        }
        None => {
            let mut p = config_dir()
                .or_else(|| home_dir().map(|home| home.join(".config")))
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "Could not find config directory",
                    )
                })?;
            p.push("farai");
            AbsolutePathBuf::from_absolute_path(p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::find_codex_home_from_env;
    use dirs::config_dir;
    use farai_utils_absolute_path::AbsolutePathBuf;
    use pretty_assertions::assert_eq;
    use std::fs;
    use std::io::ErrorKind;
    use tempfile::TempDir;

    #[test]
    fn find_codex_home_env_missing_path_is_fatal() {
        let temp_home = TempDir::new().expect("temp home");
        let missing = temp_home.path().join("missing-farai-home");
        let missing_str = missing
            .to_str()
            .expect("missing farai home path should be valid utf-8");

        let err = find_codex_home_from_env(Some(missing_str)).expect_err("missing FARAI_HOME");
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert!(
            err.to_string().contains("FARAI_HOME"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn find_codex_home_env_file_path_is_fatal() {
        let temp_home = TempDir::new().expect("temp home");
        let file_path = temp_home.path().join("farai-home.txt");
        fs::write(&file_path, "not a directory").expect("write temp file");
        let file_str = file_path
            .to_str()
            .expect("file farai home path should be valid utf-8");

        let err = find_codex_home_from_env(Some(file_str)).expect_err("file FARAI_HOME");
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert!(
            err.to_string().contains("not a directory"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn find_codex_home_env_valid_directory_canonicalizes() {
        let temp_home = TempDir::new().expect("temp home");
        let temp_str = temp_home
            .path()
            .to_str()
            .expect("temp farai home path should be valid utf-8");

        let resolved = find_codex_home_from_env(Some(temp_str)).expect("valid FARAI_HOME");
        let expected = temp_home
            .path()
            .canonicalize()
            .expect("canonicalize temp home");
        let expected = AbsolutePathBuf::from_absolute_path(expected).expect("absolute home");
        assert_eq!(resolved, expected);
    }

    #[test]
    fn find_codex_home_without_env_uses_config_dir() {
        let resolved = find_codex_home_from_env(/*home_env*/ None).expect("default FARAI_HOME");
        let mut expected = config_dir().expect("config dir");
        expected.push("farai");
        let expected = AbsolutePathBuf::from_absolute_path(expected).expect("absolute home");
        assert_eq!(resolved, expected);
    }
}
