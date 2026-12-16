use super::*;
use farai_keyring_store::tests::MockKeyringStore;

/// Keyring stub that fails every operation the way a headless Linux host
/// with no secret service does.
#[derive(Debug)]
struct FailingKeyring;

impl KeyringStore for FailingKeyring {
    fn load(&self, _service: &str, _account: &str) -> Result<Option<String>, CredentialStoreError> {
        Err(store_err("zbus: org.freedesktop.DBus.Error.ServiceUnknown"))
    }
    fn save(
        &self,
        _service: &str,
        _account: &str,
        _value: &str,
    ) -> Result<(), CredentialStoreError> {
        Err(store_err("zbus: org.freedesktop.DBus.Error.ServiceUnknown"))
    }
    fn delete(&self, _service: &str, _account: &str) -> Result<bool, CredentialStoreError> {
        Err(store_err("zbus: org.freedesktop.DBus.Error.ServiceUnknown"))
    }
}

fn store_with(
    mode: StoreMode,
    dir: &std::path::Path,
    keyring: Arc<dyn KeyringStore>,
) -> PlatformCredentialStore {
    PlatformCredentialStore::with(mode, dir.to_path_buf(), keyring)
}

#[cfg(unix)]
fn file_mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn auto_with_failing_keyring_saves_loads_deletes_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with(StoreMode::Auto, dir.path(), Arc::new(FailingKeyring));
    store.save("svc", "acct", "secret").unwrap();
    let path = dir.path().join(CREDENTIALS_FILE);
    assert!(path.exists(), "credentials file created");
    #[cfg(unix)]
    assert_eq!(file_mode(&path), 0o600, "file is owner-only");
    assert_eq!(store.load("svc", "acct").unwrap(), Some("secret".into()));
    assert!(store.delete("svc", "acct").unwrap());
    assert_eq!(store.load("svc", "acct").unwrap(), None);
}

#[test]
fn auto_with_working_keyring_prefers_keyring_and_clears_file() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MockKeyringStore::default());
    // A stale file copy exists from an earlier keyring-less login.
    let file_store = store_with(StoreMode::File, dir.path(), Arc::new(FailingKeyring));
    file_store.save("svc", "acct", "old-file-value").unwrap();
    let store = store_with(StoreMode::Auto, dir.path(), keyring.clone());
    store.save("svc", "acct", "new-value").unwrap();
    assert_eq!(
        keyring.load("svc", "acct").unwrap(),
        Some("new-value".into()),
        "save went to the keyring"
    );
    let contents = std::fs::read_to_string(dir.path().join(CREDENTIALS_FILE)).unwrap();
    assert!(
        !contents.contains("acct"),
        "file copy of the entry removed: {contents}"
    );
    // Load prefers the keyring value even if a file entry somehow remains.
    file_store.save("svc", "acct", "file-value").unwrap();
    assert_eq!(store.load("svc", "acct").unwrap(), Some("new-value".into()));
}

#[test]
fn auto_loads_from_file_when_keyring_has_no_entry() {
    let dir = tempfile::tempdir().unwrap();
    let file_store = store_with(StoreMode::File, dir.path(), Arc::new(FailingKeyring));
    file_store.save("svc", "acct", "file-value").unwrap();
    let store = store_with(
        StoreMode::Auto,
        dir.path(),
        Arc::new(MockKeyringStore::default()),
    );
    assert_eq!(
        store.load("svc", "acct").unwrap(),
        Some("file-value".into()),
        "logged in earlier without a keyring: file value surfaces in auto mode"
    );
}

#[test]
fn file_mode_never_touches_keyring() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = Arc::new(MockKeyringStore::default());
    let store = store_with(StoreMode::File, dir.path(), keyring.clone());
    store.save("svc", "acct", "secret").unwrap();
    assert_eq!(keyring.load("svc", "acct").unwrap(), None);
    assert_eq!(store.load("svc", "acct").unwrap(), Some("secret".into()));
    store.delete("svc", "acct").unwrap();
    assert_eq!(keyring.load("svc", "acct").unwrap(), None);
}

#[test]
fn keyring_mode_surfaces_keyring_errors() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with(StoreMode::Keyring, dir.path(), Arc::new(FailingKeyring));
    assert!(store.save("svc", "acct", "secret").is_err());
    assert!(store.load("svc", "acct").is_err());
    assert!(
        !dir.path().join(CREDENTIALS_FILE).exists(),
        "keyring mode never writes the file"
    );
}

#[cfg(unix)]
#[test]
fn load_refuses_group_or_other_readable_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let file_store = store_with(StoreMode::File, dir.path(), Arc::new(FailingKeyring));
    file_store.save("svc", "acct", "secret").unwrap();
    let path = dir.path().join(CREDENTIALS_FILE);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let err = file_store.load("svc", "acct").unwrap_err();
    assert!(
        err.message().contains("chmod 600"),
        "error tells the user to fix permissions: {}",
        err.message()
    );
}

#[test]
fn invalid_mode_value_errors_naming_valid_values() {
    let err = parse_store_mode("bogus").unwrap_err();
    let message = format!("{err:#}");
    assert!(message.contains("bogus"), "{message}");
    assert!(message.contains("auto"), "{message}");
    assert!(message.contains("keyring"), "{message}");
    assert!(message.contains("file"), "{message}");
}

#[test]
fn valid_mode_values_parse() {
    assert_eq!(parse_store_mode("auto").unwrap(), StoreMode::Auto);
    assert_eq!(parse_store_mode("keyring").unwrap(), StoreMode::Keyring);
    assert_eq!(parse_store_mode("file").unwrap(), StoreMode::File);
}

#[test]
fn delete_in_auto_returns_true_when_only_file_had_entry() {
    let dir = tempfile::tempdir().unwrap();
    let file_store = store_with(StoreMode::File, dir.path(), Arc::new(FailingKeyring));
    file_store.save("svc", "acct", "secret").unwrap();
    let store = store_with(StoreMode::Auto, dir.path(), Arc::new(FailingKeyring));
    assert!(store.delete("svc", "acct").unwrap());
    assert!(!store.delete("svc", "acct").unwrap());
}
