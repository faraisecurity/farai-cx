//! Secret storage: the Zitadel refresh token and the platform access token
//! live in the OS keyring where one exists, falling back to a mode-0600
//! file on hosts without a secret service — see `credential_store` (ADR
//! 0009). One JSON entry per control-api URL, service `farai-cloud`.

use anyhow::Context as _;
use farai_keyring_store::CredentialStoreError;
use farai_keyring_store::KeyringStore;
use serde::Deserialize;
use serde::Serialize;

pub const KEYRING_SERVICE: &str = "farai-cloud";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCredentials {
    /// Zitadel refresh token (rotates on use; always persist the newest).
    pub refresh_token: String,
    /// Platform access token with its expiry, so non-interactive commands do
    /// not need a Zitadel round trip on every invocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token_expires_at: Option<u64>,
}

fn keyring_err(context: &str, err: CredentialStoreError) -> anyhow::Error {
    anyhow::anyhow!(
        "{context}: {}. The farai CLI stores credentials in the OS keyring; \
         make sure a secret service is available (e.g. gnome-keyring or KWallet), \
         or set FARAI_CREDENTIALS_STORE=file to use the mode-0600 file store.",
        err.message()
    )
}

pub fn load_credentials(
    store: &dyn KeyringStore,
    api_url: &str,
) -> anyhow::Result<Option<StoredCredentials>> {
    let Some(blob) = store
        .load(KEYRING_SERVICE, api_url)
        .map_err(|err| keyring_err("failed to read farai credentials from the keyring", err))?
    else {
        return Ok(None);
    };
    let credentials = serde_json::from_str(&blob)
        .context("corrupt farai credentials in the keyring; run `farai login` again")?;
    Ok(Some(credentials))
}

pub fn save_credentials(
    store: &dyn KeyringStore,
    api_url: &str,
    credentials: &StoredCredentials,
) -> anyhow::Result<()> {
    let blob = serde_json::to_string(credentials)?;
    store
        .save(KEYRING_SERVICE, api_url, &blob)
        .map_err(|err| keyring_err("failed to store farai credentials in the keyring", err))
}

pub fn delete_credentials(store: &dyn KeyringStore, api_url: &str) -> anyhow::Result<()> {
    store
        .delete(KEYRING_SERVICE, api_url)
        .map_err(|err| keyring_err("failed to delete farai credentials from the keyring", err))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use farai_keyring_store::tests::MockKeyringStore;

    #[test]
    fn round_trip_through_mock_keyring() {
        let store = MockKeyringStore::default();
        let credentials = StoredCredentials {
            refresh_token: "rt".into(),
            access_token: Some("at".into()),
            access_token_expires_at: Some(42),
        };
        save_credentials(&store, "https://api.example.com", &credentials).unwrap();
        assert_eq!(
            load_credentials(&store, "https://api.example.com").unwrap(),
            Some(credentials)
        );
        assert!(
            load_credentials(&store, "https://other.example.com")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn delete_clears_entry() {
        let store = MockKeyringStore::default();
        save_credentials(
            &store,
            "https://api.example.com",
            &StoredCredentials {
                refresh_token: "rt".into(),
                access_token: None,
                access_token_expires_at: None,
            },
        )
        .unwrap();
        delete_credentials(&store, "https://api.example.com").unwrap();
        assert!(
            load_credentials(&store, "https://api.example.com")
                .unwrap()
                .is_none()
        );
    }
}
