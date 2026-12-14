use crate::auth_policy::ManagedAuthPolicy;
use crate::types::AuthCredentialsStoreMode;
use crate::types::AuthKeyringBackendKind;
use farai_http_client::HttpClientFactory;
use farai_http_client::NetworkPolicy;
use farai_protocol::config_types::ForcedLoginMethod;
use std::path::PathBuf;

/// Auth-layer adapter around client-owned proxy policy.
///
/// `AuthConfig` carries this value while endpoint resolution and platform details remain in the
/// client layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRouteConfig {
    http_client_factory: HttpClientFactory,
    application_network_policy: NetworkPolicy,
    local_bootstrap_factory: Option<HttpClientFactory>,
}

impl AuthRouteConfig {
    /// Adapts an application-resolved HTTP client factory for auth requests.
    pub fn from_http_client_factory(http_client_factory: HttpClientFactory) -> Self {
        Self {
            application_network_policy: http_client_factory.network_policy().clone(),
            http_client_factory,
            local_bootstrap_factory: None,
        }
    }

    /// Selects the account-owned policy revoked when the authenticated identity changes.
    /// Bootstrap discovery can use separate local rules until this policy is loaded.
    pub fn with_application_network_policy(mut self, policy: NetworkPolicy) -> Self {
        self.application_network_policy = policy;
        self
    }

    /// Installs the configuration owner's local-only policy for auth discovery.
    /// Endpoint constructors access it through destination-restricted factories.
    pub fn with_local_bootstrap_factory(mut self, factory: HttpClientFactory) -> Self {
        self.local_bootstrap_factory = Some(factory);
        self
    }

    pub fn authentication_factory(&self, endpoint: &str) -> HttpClientFactory {
        if self.local_bootstrap_factory.is_none() {
            return self.http_client_factory.clone();
        }
        self.http_client_factory_for_bootstrap(endpoint.parse::<url::Url>())
    }

    /// Returns the local administrator's HTTP policy when configured.
    /// Discovery uses this policy before the OAuth endpoints are known.
    pub fn bootstrap_http_client_factory(&self) -> &HttpClientFactory {
        self.local_bootstrap_factory
            .as_ref()
            .unwrap_or(&self.http_client_factory)
    }

    /// Uses local administrator network rules when available, limited to the supplied endpoints.
    /// Fetched policy must not block the sign-in and configuration requests needed to refresh it.
    pub fn http_client_factory_for_bootstrap(
        &self,
        endpoints: impl IntoIterator<Item = url::Url>,
    ) -> HttpClientFactory {
        let factory = self.bootstrap_http_client_factory();
        factory.clone().with_network_policy(
            factory
                .network_policy()
                .clone()
                .restrict_to_endpoints(endpoints.into_iter().collect()),
        )
    }

    /// Returns the HTTP client factory represented by this routing configuration.
    pub fn http_client_factory(&self) -> &HttpClientFactory {
        &self.http_client_factory
    }

    #[doc(hidden)]
    pub fn application_network_policy(&self) -> &NetworkPolicy {
        &self.application_network_policy
    }
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthConfig {
    pub farai_home: PathBuf,
    pub auth_credentials_store_mode: AuthCredentialsStoreMode,
    pub keyring_backend_kind: AuthKeyringBackendKind,
    pub forced_login_method: Option<ForcedLoginMethod>,
    pub chatgpt_base_url: Option<String>,
    pub forced_chatgpt_workspace_id: Option<Vec<String>>,
    pub managed_auth_policy: ManagedAuthPolicy,
    pub auth_route_config: AuthRouteConfig,
}

impl AuthConfig {
    pub fn is_login_method_allowed(&self, method: ForcedLoginMethod) -> bool {
            self.managed_auth_policy.allows_login_method(
                method,
                self.forced_login_method,
                self.forced_chatgpt_workspace_id.as_deref(),
            )
        }

    pub fn effective_chatgpt_workspaces(&self) -> Option<Vec<String>> {
            self.managed_auth_policy
                .effective_chatgpt_workspaces(self.forced_chatgpt_workspace_id.as_deref())
        }

    pub fn validate(&self) -> std::io::Result<()> {
            if self.is_login_method_allowed(ForcedLoginMethod::Api)
                || self.is_login_method_allowed(ForcedLoginMethod::Chatgpt)
            {
                Ok(())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "authentication requirements do not permit any usable login method",
                ))
            }
        }

    #[doc(hidden)]
    pub fn allowed_login_methods(&self) -> Vec<ForcedLoginMethod> {
            self.managed_auth_policy.allowed_login_methods(
                self.forced_login_method,
                self.forced_chatgpt_workspace_id.as_deref(),
            )
        }
}

pub trait AuthManagerConfig {
    /// Returns the farai home directory used for auth storage.
    fn farai_home(&self) -> PathBuf;

    /// Returns the CLI auth credential storage mode for auth loading.
    fn cli_auth_credentials_store_mode(&self) -> AuthCredentialsStoreMode;

    /// Returns the backend to use when CLI auth keyring storage is selected.
    fn auth_keyring_backend_kind(&self) -> AuthKeyringBackendKind;

    /// Returns the resolved login-method restriction, if any.
    fn forced_login_method(&self) -> Option<ForcedLoginMethod>;

    /// Returns the workspace IDs that ChatGPT auth should be restricted to, if any.
    fn forced_chatgpt_workspace_id(&self) -> Option<Vec<String>>;

    /// Returns administrator-managed authentication restrictions.
    fn managed_auth_policy(&self) -> ManagedAuthPolicy;

    /// Returns the ChatGPT backend base URL used for first-party backend authorization.
    fn chatgpt_base_url(&self) -> String;

    /// Returns route-selection settings for auth-owned clients.
    fn auth_route_config(&self) -> AuthRouteConfig;
}
