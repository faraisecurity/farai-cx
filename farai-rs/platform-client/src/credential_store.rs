//! Platform credential storage with a file fallback (ADR 0009): the OS
//! keyring stays the primary store, but headless Linux hosts (WSL, VMs,
//! containers) commonly have no secret service at all — there the
//! credentials live in `cloud-credentials.json` next to `cloud.toml` with
//! mode 0600, the same fallback model the gh and aws CLIs use.
//!
//! Mode comes from `FARAI_CREDENTIALS_STORE`: `auto` (default), `keyring`
//! or `file`.

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use farai_keyring_store::CredentialStoreError;
use farai_keyring_store::DefaultKeyringStore;
use farai_keyring_store::KeyringStore;

pub const CREDENTIALS_FILE: &str = "cloud-credentials.json";
pub const STORE_ENV_VAR: &str = "FARAI_CREDENTIALS_STORE";

static FALLBACK_WARNING_PRINTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreMode {
    Auto,
    Keyring,
    File,
}

pub fn parse_store_mode(value: &str) -> anyhow::Result<StoreMode> {
    match value {
        "auto" => Ok(StoreMode::Auto),
        "keyring" => Ok(StoreMode::Keyring),
        "file" => Ok(StoreMode::File),
        other => anyhow::bail!(
            "invalid {STORE_ENV_VAR} value `{other}`; valid values are: auto, keyring, file"
        ),
    }
}

fn mode_from_env() -> anyhow::Result<StoreMode> {
    match std::env::var(STORE_ENV_VAR) {
        Ok(value) => parse_store_mode(&value),
        Err(std::env::VarError::NotPresent) => Ok(StoreMode::Auto),
        Err(err) => Err(err.into()),
    }
}

fn store_err(message: impl std::fmt::Display) -> CredentialStoreError {
    struct StringError(String);
    impl std::fmt::Debug for StringError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }
    impl std::fmt::Display for StringError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{}", self.0)
        }
    }
    impl std::error::Error for StringError {}
    CredentialStoreError::new(keyring::Error::PlatformFailure(Box::new(StringError(
        message.to_string(),
    ))))
}

type CredentialMap = BTreeMap<String, BTreeMap<String, String>>;

/// Keyring-first credential store with a 0600-file fallback. Implements
/// [`KeyringStore`] so every existing call site keeps its shape; only the
/// constructed value changes.
#[derive(Debug)]
pub struct PlatformCredentialStore {
    mode: StoreMode,
    dir: PathBuf,
    keyring: Arc<dyn KeyringStore>,
}

impl PlatformCredentialStore {
    pub fn with(mode: StoreMode, dir: PathBuf, keyring: Arc<dyn KeyringStore>) -> Self {
        Self { mode, dir, keyring }
    }

    fn file_path(&self) -> PathBuf {
        self.dir.join(CREDENTIALS_FILE)
    }

    fn read_file_map(&self) -> Result<CredentialMap, CredentialStoreError> {
        let path = self.file_path();
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(CredentialMap::new());
            }
            Err(err) => return Err(store_err(format!("read {}: {err}", path.display()))),
        };
        refuse_weak_permissions(&path)?;
        serde_json::from_str(&contents)
            .map_err(|err| store_err(format!("parse {}: {err}", path.display())))
    }

    /// Read the file tolerating a missing or empty entry map, used on the
    /// save path where permission strictness must not block re-sealing: the
    /// atomic rewrite lands with mode 0600 either way.
    fn read_file_map_for_write(&self) -> Result<CredentialMap, CredentialStoreError> {
        let path = self.file_path();
        match std::fs::read_to_string(&path) {
            Ok(contents) => serde_json::from_str(&contents)
                .map_err(|err| store_err(format!("parse {}: {err}", path.display()))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(CredentialMap::new()),
            Err(err) => Err(store_err(format!("read {}: {err}", path.display()))),
        }
    }

    fn write_file_map(&self, map: &CredentialMap) -> Result<(), CredentialStoreError> {
        let path = self.file_path();
        if let Err(err) = std::fs::create_dir_all(&self.dir) {
            return Err(store_err(format!("create {}: {err}", self.dir.display())));
        }
        let blob = serde_json::to_string(map)
            .map_err(|err| store_err(format!("serialize credentials: {err}")))?;
        write_atomic(&path, blob.as_bytes())
    }

    fn file_load(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<String>, CredentialStoreError> {
        Ok(self
            .read_file_map()?
            .get(service)
            .and_then(|accounts| accounts.get(account))
            .cloned())
    }

    fn file_save(
        &self,
        service: &str,
        account: &str,
        value: &str,
    ) -> Result<(), CredentialStoreError> {
        let mut map = self.read_file_map_for_write()?;
        map.entry(service.to_string())
            .or_default()
            .insert(account.to_string(), value.to_string());
        self.write_file_map(&map)
    }

    fn file_delete(&self, service: &str, account: &str) -> Result<bool, CredentialStoreError> {
        let mut map = self.read_file_map_for_write()?;
        let Some(accounts) = map.get_mut(service) else {
            return Ok(false);
        };
        let removed = accounts.remove(account).is_some();
        if accounts.is_empty() {
            map.remove(service);
        }
        if removed {
            self.write_file_map(&map)?;
        }
        Ok(removed)
    }

    fn warn_file_fallback_once(&self, reason: impl std::fmt::Display) {
        if !FALLBACK_WARNING_PRINTED.swap(true, Ordering::Relaxed) {
            eprintln!(
                "warning: OS keyring unavailable ({reason}); storing farai credentials in {} (mode 0600). Set {STORE_ENV_VAR}=keyring to require the keyring.",
                self.file_path().display()
            );
        }
    }
}

#[cfg(unix)]
fn refuse_weak_permissions(path: &Path) -> Result<(), CredentialStoreError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(path)
        .map_err(|err| store_err(format!("stat {}: {err}", path.display())))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(store_err(format!(
            "{} is readable by group or others (mode {:o}); run `chmod 600 {}` before continuing",
            path.display(),
            mode & 0o777,
            path.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
fn refuse_weak_permissions(_path: &Path) -> Result<(), CredentialStoreError> {
    Ok(())
}

#[cfg(unix)]
fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), CredentialStoreError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let temp = path.with_extension("json.tmp");
    let write_result = (|| -> Result<(), std::io::Error> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    write_result.map_err(|err| store_err(format!("write {}: {err}", path.display())))
}

#[cfg(not(unix))]
fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), CredentialStoreError> {
    // Windows: user-profile ACLs protect the file; a plain write is the
    // documented tradeoff (rename-over-existing is not atomic there).
    std::fs::write(path, contents)
        .map_err(|err| store_err(format!("write {}: {err}", path.display())))
}

impl KeyringStore for PlatformCredentialStore {
    fn load(&self, service: &str, account: &str) -> Result<Option<String>, CredentialStoreError> {
        match self.mode {
            StoreMode::Keyring => self.keyring.load(service, account),
            StoreMode::File => self.file_load(service, account),
            StoreMode::Auto => match self.keyring.load(service, account) {
                Ok(Some(value)) => Ok(Some(value)),
                Ok(None) | Err(_) => self.file_load(service, account),
            },
        }
    }

    fn save(&self, service: &str, account: &str, value: &str) -> Result<(), CredentialStoreError> {
        match self.mode {
            StoreMode::Keyring => self.keyring.save(service, account, value),
            StoreMode::File => self.file_save(service, account, value),
            StoreMode::Auto => match self.keyring.save(service, account, value) {
                Ok(()) => {
                    // Keyring won: drop any stale file copy of this entry so
                    // the value exists in exactly one store.
                    let _ = self.file_delete(service, account);
                    Ok(())
                }
                Err(err) => {
                    self.warn_file_fallback_once(err.message());
                    self.file_save(service, account, value)
                }
            },
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, CredentialStoreError> {
        match self.mode {
            StoreMode::Keyring => self.keyring.delete(service, account),
            StoreMode::File => self.file_delete(service, account),
            StoreMode::Auto => {
                // Best effort on both stores: a backend outage must not
                // strand the file copy or vice versa.
                let keyring_deleted = self.keyring.delete(service, account).unwrap_or(false);
                let file_deleted = self.file_delete(service, account)?;
                Ok(keyring_deleted || file_deleted)
            }
        }
    }
}

/// The store every platform-credential call site uses. Mode from
/// `FARAI_CREDENTIALS_STORE` (default `auto`); the file lives next to
/// `cloud.toml` in the farai home directory.
pub fn platform_credential_store() -> anyhow::Result<PlatformCredentialStore> {
    let mode = mode_from_env()?;
    let home = farai_utils_home_dir::find_codex_home()?;
    Ok(PlatformCredentialStore::with(
        mode,
        home.into_path_buf(),
        Arc::new(DefaultKeyringStore),
    ))
}

#[cfg(test)]
#[path = "credential_store_tests.rs"]
mod tests;
