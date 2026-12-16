//! Public client for the farai platform control plane (ADR 0009).
//!
//! Discovery, the OIDC device authorization grant against the discovered
//! issuer, token exchange, refresh-then-re-exchange, revocation, and a typed
//! REST client for the control-api resources the CLI needs. Secrets live in
//! the OS keyring only; `cloud.toml` holds non-secret state.

pub mod client;
pub mod cloud;
pub mod config;
pub mod credential_store;
pub mod credentials;
pub mod oidc;
pub mod runner;

pub use client::AuthConfig;
pub use client::ExchangeResult;
pub use client::ExchangeSuccess;
pub use client::OrgMembership;
pub use client::PlatformClient;
pub use cloud::CloudSessionEndpoint;
pub use config::CloudConfig;
pub use credential_store::PlatformCredentialStore;
pub use credential_store::platform_credential_store;
pub use credentials::StoredCredentials;
pub use oidc::DeviceAuthorization;
pub use oidc::OidcDiscovery;
pub use oidc::TokenSet;
