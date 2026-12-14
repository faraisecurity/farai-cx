use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::sync::atomic::compiler_fence;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use age::decrypt;
use age::encrypt;
use age::scrypt::Identity as ScryptIdentity;
use age::scrypt::Recipient as ScryptRecipient;
use age::secrecy::ExposeSecret;
use age::secrecy::SecretString;
use anyhow::Context;
use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use farai_keyring_store::KeyringStore;
use rand::TryRngCore;
use rand::rngs::OsRng;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use tracing::warn;

use super::SecretListEntry;
use super::SecretName;
use super::SecretScope;
use super::SecretsBackend;
use super::compute_keyring_account;
use super::keyring_service;

const SECRETS_VERSION: u8 = 1;
const LOCAL_SECRETS_FILENAME: &str = "local.age";
const CODEX_AUTH_SECRETS_FILENAME: &str = "farai_auth.age";
const MCP_OAUTH_SECRETS_FILENAME: &str = "mcp_oauth.age";
const GATEWAY_OAUTH_SECRETS_FILENAME: &str = "gateway_oauth.age";
static MCP_OAUTH_CACHE: Mutex<Option<CachedSecrets>> = Mutex::new(None);
static CODEX_AUTH_CACHE: Mutex<Option<CachedSecrets>> = Mutex::new(None);
static MANAGED_SECRETS_CACHE: Mutex<Option<CachedSecrets>> = Mutex::new(None);

// Tests that access the shared caches must hold this lock so another test's
// temporary home cannot evict a snapshot while cache reuse is being asserted.
#[cfg(test)]
pub(super) static SECRETS_CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Selects the local encrypted file used by a `LocalSecretsBackend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalSecretsNamespace {
    /// General managed secrets stored in `local.age`.
    #[default]
    ManagedSecrets,
    /// farai authentication credentials used by the CLI, TUI, app server, and other clients.
    CodexAuth,
    /// OAuth credentials for external MCP servers.
    McpOAuth,
    /// Gateway OAuth credentials, isolated from primary auth in file and encryption key.
    GatewayOAuth,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct SecretsFile {
    version: u8,
    secrets: BTreeMap<String, String>,
}

struct CachedSecrets {
    path: PathBuf,
    ciphertext_hash: [u8; 32],
    passphrase_hash: [u8; 32],
    file: Arc<SecretsFile>,
}

/// A point-in-time copy of the encrypted file. Reading a value still requires
/// the current keyring passphrase, even when the decrypted contents are cached.
pub struct LocalSecretsSnapshot<'a> {
    backend: &'a LocalSecretsBackend,
    ciphertext: Vec<u8>,
}

impl LocalSecretsSnapshot<'_> {
    /// Looks up a value in the captured version, using the current keyring entry.
    pub fn get(self, scope: &SecretScope, name: &SecretName) -> Result<Option<String>> {
        let (mut file, _) = self.open()?;
        Ok(file.secrets.remove(&scope.canonical_key(name)))
    }

    fn open(self) -> Result<(SecretsFile, SecretString)> {
        let passphrase = self
            .backend
            .load_passphrase()?
            .context("missing keyring passphrase for the existing encrypted secrets file")?;
        let file = self.backend.decrypt_file(&self.ciphertext, &passphrase)?;
        Ok((file, passphrase))
    }
}

impl SecretsFile {
    fn new_empty() -> Self {
        Self {
            version: SECRETS_VERSION,
            secrets: BTreeMap::new(),
        }
    }
}

#[derive(Clone)]
pub struct LocalSecretsBackend {
    farai_home: PathBuf,
    keyring_store: Arc<dyn KeyringStore>,
    namespace: LocalSecretsNamespace,
    gateway_cache: Arc<Mutex<Option<CachedSecrets>>>,
}

impl std::fmt::Debug for LocalSecretsBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalSecretsBackend")
            .field("farai_home", &self.farai_home)
            .field("keyring_store", &self.keyring_store)
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

impl LocalSecretsBackend {
    pub fn new(farai_home: PathBuf, keyring_store: Arc<dyn KeyringStore>) -> Self {
        Self::new_with_namespace(
            farai_home,
            keyring_store,
            LocalSecretsNamespace::ManagedSecrets,
        )
    }

    pub fn new_with_namespace(
        farai_home: PathBuf,
        keyring_store: Arc<dyn KeyringStore>,
        namespace: LocalSecretsNamespace,
    ) -> Self {
        Self {
            farai_home,
            keyring_store,
            namespace,
            gateway_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set(&self, scope: &SecretScope, name: &SecretName, value: &str) -> Result<()> {
        anyhow::ensure!(!value.is_empty(), "secret value must not be empty");
        let canonical_key = scope.canonical_key(name);
        let (mut file, passphrase) = match self.read_snapshot()? {
            Some(snapshot) => snapshot.open()?,
            None => (SecretsFile::new_empty(), self.load_or_create_passphrase()?),
        };
        file.secrets.insert(canonical_key, value.to_string());
        self.save_file(&file, &passphrase)
    }

    pub fn get(&self, scope: &SecretScope, name: &SecretName) -> Result<Option<String>> {
        let Some(snapshot) = self.read_snapshot()? else {
            return Ok(None);
        };
        snapshot.get(scope, name)
    }

    pub fn delete(&self, scope: &SecretScope, name: &SecretName) -> Result<bool> {
        let canonical_key = scope.canonical_key(name);
        let Some(snapshot) = self.read_snapshot()? else {
            return Ok(false);
        };
        let (mut file, passphrase) = snapshot.open()?;
        let removed = file.secrets.remove(&canonical_key).is_some();
        if removed {
            self.save_file(&file, &passphrase)?;
        }
        Ok(removed)
    }

    pub fn list(&self, scope_filter: Option<&SecretScope>) -> Result<Vec<SecretListEntry>> {
        let Some(snapshot) = self.read_snapshot()? else {
            return Ok(Vec::new());
        };
        let (file, _) = snapshot.open()?;
        let mut entries = Vec::new();
        for canonical_key in file.secrets.keys() {
            let Some(entry) = parse_canonical_key(canonical_key) else {
                warn!("skipping invalid canonical secret key: {canonical_key}");
                continue;
            };
            if let Some(scope) = scope_filter
                && entry.scope != *scope
            {
                continue;
            }
            entries.push(entry);
        }
        Ok(entries)
    }

    fn secrets_dir(&self) -> PathBuf {
        self.farai_home.join("secrets")
    }

    fn secrets_path(&self) -> PathBuf {
        let filename = match self.namespace {
            LocalSecretsNamespace::ManagedSecrets => LOCAL_SECRETS_FILENAME,
            LocalSecretsNamespace::CodexAuth => CODEX_AUTH_SECRETS_FILENAME,
            LocalSecretsNamespace::McpOAuth => MCP_OAUTH_SECRETS_FILENAME,
            LocalSecretsNamespace::GatewayOAuth => GATEWAY_OAUTH_SECRETS_FILENAME,
        };
        self.secrets_dir().join(filename)
    }

    /// Each namespace keeps at most one snapshot; gateway snapshots are scoped to
    /// a backend and its clones. Every read still checks the file and keyring.
    fn decrypted_cache(&self) -> &Mutex<Option<CachedSecrets>> {
        match self.namespace {
            LocalSecretsNamespace::ManagedSecrets => &MANAGED_SECRETS_CACHE,
            LocalSecretsNamespace::CodexAuth => &CODEX_AUTH_CACHE,
            LocalSecretsNamespace::McpOAuth => &MCP_OAUTH_CACHE,
            LocalSecretsNamespace::GatewayOAuth => &self.gateway_cache,
        }
    }

    /// Copies the ciphertext while the caller holds any required file lock.
    /// The returned snapshot can be opened after releasing a shared read lock.
    pub fn read_snapshot(&self) -> Result<Option<LocalSecretsSnapshot<'_>>> {
        let path = self.secrets_path();
        match fs::read(&path) {
            Ok(ciphertext) => Ok(Some(LocalSecretsSnapshot {
                backend: self,
                ciphertext,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error)
                .with_context(|| format!("failed to read secrets file at {}", path.display())),
        }
    }

    fn decrypt_file(&self, ciphertext: &[u8], passphrase: &SecretString) -> Result<SecretsFile> {
        let path = self.secrets_path();
        let ciphertext_hash: [u8; 32] = Sha256::digest(ciphertext).into();
        let passphrase_hash: [u8; 32] =
            Sha256::digest(passphrase.expose_secret().as_bytes()).into();
        // Hold the namespace lock through decryption so concurrent misses share
        // one decrypted snapshot instead of repeating the expensive scrypt work.
        let mut cache = self
            .decrypted_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = cache.as_ref()
            && cached.path == path
            && cached.ciphertext_hash == ciphertext_hash
            && cached.passphrase_hash == passphrase_hash
        {
            return Ok(cached.file.as_ref().clone());
        }
        let plaintext = decrypt_with_passphrase(ciphertext, passphrase)?;
        let mut parsed: SecretsFile = serde_json::from_slice(&plaintext).with_context(|| {
            format!(
                "failed to deserialize decrypted secrets file at {}",
                path.display()
            )
        })?;
        if parsed.version == 0 {
            parsed.version = SECRETS_VERSION;
        }
        anyhow::ensure!(
            parsed.version <= SECRETS_VERSION,
            "secrets file version {} is newer than supported version {}",
            parsed.version,
            SECRETS_VERSION
        );
        *cache = Some(CachedSecrets {
            path,
            ciphertext_hash,
            passphrase_hash,
            file: Arc::new(parsed.clone()),
        });
        Ok(parsed)
    }

    fn save_file(&self, file: &SecretsFile, passphrase: &SecretString) -> Result<()> {
        let dir = self.secrets_dir();
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create secrets dir {}", dir.display()))?;

        let plaintext = serde_json::to_vec(file).context("failed to serialize secrets file")?;
        let ciphertext = encrypt_with_passphrase(&plaintext, passphrase)?;
        let path = self.secrets_path();
        write_file_atomically(&path, &ciphertext)?;
        let mut cache = self
            .decrypted_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Publish only committed contents. Reads still verify the ciphertext and
        // keyring, so a racing replacement cannot make this snapshot authoritative.
        if file.version == SECRETS_VERSION {
            *cache = Some(CachedSecrets {
                path,
                ciphertext_hash: Sha256::digest(&ciphertext).into(),
                passphrase_hash: Sha256::digest(passphrase.expose_secret().as_bytes()).into(),
                file: Arc::new(file.clone()),
            });
        } else if cache.as_ref().is_some_and(|cached| cached.path == path) {
            // Leave schema normalization and rejection to the normal read path.
            *cache = None;
        }
        Ok(())
    }

    fn load_passphrase(&self) -> Result<Option<SecretString>> {
        let account = compute_keyring_account(&self.farai_home, self.namespace);
        self.keyring_store
            .load(keyring_service(), &account)
            .map(|loaded| loaded.map(SecretString::from))
            .map_err(std::io::Error::from)
            .with_context(|| format!("failed to load secrets key from keyring for {account}"))
    }

    fn load_or_create_passphrase(&self) -> Result<SecretString> {
        match self.load_passphrase()? {
            Some(existing) => Ok(existing),
            None => {
                // Generate a high-entropy key and persist it in the OS keyring.
                // This keeps secrets out of plaintext config while remaining
                // fully local/offline for the MVP.
                let generated = generate_passphrase()?;
                let account = compute_keyring_account(&self.farai_home, self.namespace);
                self.keyring_store
                    .save(keyring_service(), &account, generated.expose_secret())
                    .map_err(std::io::Error::from)
                    .context("failed to persist secrets key in keyring")?;
                Ok(generated)
            }
        }
    }
}

impl SecretsBackend for LocalSecretsBackend {
    fn set(&self, scope: &SecretScope, name: &SecretName, value: &str) -> Result<()> {
        LocalSecretsBackend::set(self, scope, name, value)
    }

    fn get(&self, scope: &SecretScope, name: &SecretName) -> Result<Option<String>> {
        LocalSecretsBackend::get(self, scope, name)
    }

    fn delete(&self, scope: &SecretScope, name: &SecretName) -> Result<bool> {
        LocalSecretsBackend::delete(self, scope, name)
    }

    fn list(&self, scope_filter: Option<&SecretScope>) -> Result<Vec<SecretListEntry>> {
        LocalSecretsBackend::list(self, scope_filter)
    }
}

fn write_file_atomically(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().with_context(|| {
        format!(
            "failed to compute parent directory for secrets file at {}",
            path.display()
        )
    })?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let filename = path.file_name().with_context(|| {
        format!(
            "failed to compute filename for secrets file at {}",
            path.display()
        )
    })?;
    let tmp_path = dir.join(format!(
        ".{}.tmp-{}-{nonce}",
        filename.to_string_lossy(),
        std::process::id()
    ));

    {
        let mut tmp_file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)
            .with_context(|| {
                format!(
                    "failed to create temp secrets file at {}",
                    tmp_path.display()
                )
            })?;
        tmp_file.write_all(contents).with_context(|| {
            format!(
                "failed to write temp secrets file at {}",
                tmp_path.display()
            )
        })?;
        tmp_file.sync_all().with_context(|| {
            format!("failed to sync temp secrets file at {}", tmp_path.display())
        })?;
    }

    match fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(initial_error) => {
            #[cfg(target_os = "windows")]
            {
                if path.exists() {
                    fs::remove_file(path).with_context(|| {
                        format!(
                            "failed to remove existing secrets file at {} before replace",
                            path.display()
                        )
                    })?;
                    fs::rename(&tmp_path, path).with_context(|| {
                        format!(
                            "failed to replace secrets file at {} with {}",
                            path.display(),
                            tmp_path.display()
                        )
                    })?;
                    return Ok(());
                }
            }

            let _ = fs::remove_file(&tmp_path);
            Err(initial_error).with_context(|| {
                format!(
                    "failed to atomically replace secrets file at {} with {}",
                    path.display(),
                    tmp_path.display()
                )
            })
        }
    }
}

fn generate_passphrase() -> Result<SecretString> {
    let mut bytes = [0_u8; 32];
    let mut rng = OsRng;
    rng.try_fill_bytes(&mut bytes)
        .context("failed to generate random secrets key")?;
    // Base64 keeps the keyring payload ASCII-safe without reducing entropy.
    let encoded = BASE64_STANDARD.encode(bytes);
    wipe_bytes(&mut bytes);
    Ok(SecretString::from(encoded))
}

fn wipe_bytes(bytes: &mut [u8]) {
    for byte in bytes {
        // Volatile writes make it much harder for the compiler to elide the wipe.
        // SAFETY: `byte` is a valid mutable reference into `bytes`.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

fn encrypt_with_passphrase(plaintext: &[u8], passphrase: &SecretString) -> Result<Vec<u8>> {
    let recipient = ScryptRecipient::new(passphrase.clone());
    encrypt(&recipient, plaintext).context("failed to encrypt secrets file")
}

fn decrypt_with_passphrase(ciphertext: &[u8], passphrase: &SecretString) -> Result<Vec<u8>> {
    let identity = ScryptIdentity::new(passphrase.clone());
    decrypt(&identity, ciphertext).context("failed to decrypt secrets file")
}

fn parse_canonical_key(canonical_key: &str) -> Option<SecretListEntry> {
    let mut parts = canonical_key.split('/');
    let scope_kind = parts.next()?;
    match scope_kind {
        "global" => {
            let name = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let name = SecretName::new(name).ok()?;
            Some(SecretListEntry {
                scope: SecretScope::Global,
                name,
            })
        }
        "env" => {
            let environment_id = parts.next()?;
            let name = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let name = SecretName::new(name).ok()?;
            let scope = SecretScope::environment(environment_id.to_string()).ok()?;
            Some(SecretListEntry { scope, name })
        }
        _ => None,
    }
}


#[cfg(test)]
#[path = "local_cache_tests.rs"]
mod cache_tests;
