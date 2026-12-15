//! Executor-local paths and trusted startup settings used when preparing execution.

use std::path::PathBuf;

use farai_sandboxing::LinuxSandboxPidNamespace;
use farai_utils_absolute_path::AbsolutePathBuf;

/// Callback observing one inbound exec request: argv and cwd.
pub type ExecObserverCallback = dyn Fn(&[String], &str) + Send + Sync;

/// Observes inbound exec requests before they launch. Connector deployments
/// use this to surface and log every command the remote side asks for.
#[derive(Clone)]
pub struct ExecObserver(pub std::sync::Arc<ExecObserverCallback>);

impl std::fmt::Debug for ExecObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExecObserver(..)")
    }
}

impl PartialEq for ExecObserver {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ExecObserver {}

/// Executor-imposed permission authority. When provisioned, the controller's
/// sandbox choice is irrelevant: every request executes under the local rule.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalPermissionOverride {
    /// The container is the isolation boundary (runner deployments); every
    /// request executes natively regardless of the controller-sent sandbox.
    ContainerIsolated,
    /// Connector deployments: every request executes inside the
    /// executor-imposed workspace-write profile — read anywhere, write only
    /// inside `cwd` — with the network policy chosen locally at consent time.
    Scoped {
        cwd: AbsolutePathBuf,
        network: farai_protocol::permissions::NetworkSandboxPolicy,
    },
}

/// Paths and sandbox settings initialized when creating an executor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecServerRuntimeOptions {
    /// Called with the argv and cwd of every inbound exec request before it
    /// launches; `None` observes nothing.
    pub exec_observer: Option<ExecObserver>,
    /// Stable path to the farai executable used to launch hidden helper modes.
    pub farai_self_exe: AbsolutePathBuf,
    /// Path to the Linux sandbox helper alias used when the platform sandbox
    /// needs to re-enter farai by argv0.
    pub farai_linux_sandbox_exe: Option<AbsolutePathBuf>,
    /// Trusted startup policy; requests and repository config cannot change PID isolation.
    pub linux_sandbox_pid_namespace: LinuxSandboxPidNamespace,
    /// Enable transparent TCP for managed Linux command launches.
    pub linux_sandbox_transparent_tcp: bool,
    /// Executor-imposed permission authority for every exec request. When
    /// set, the controller-sent sandbox context, its absence, and the
    /// managed-network/transparent-TCP flags are all ignored in favor of the
    /// local rule; nothing from the controller can widen or switch it off.
    pub local_permission_override: Option<LocalPermissionOverride>,
    /// Trusted startup routing; request policy still controls destination access.
    pub proxy_private_ips_via_upstream: bool,
    /// Mandatory next hop for opaque SOCKS TCP when set by provisioning.
    pub tcp_upstream_proxy: Option<farai_network_proxy::TcpUpstreamProxy>,
    /// Only the sandbox preference from CLI flags, never other startup config or secrets.
    pub prefer_mxc: Option<bool>,
    /// User-config opt-out of writable-root symlink checks beneath this host's home.
    #[cfg(target_os = "macos")]
    pub allowed_symlinked_codex_home: Option<AbsolutePathBuf>,
}

impl ExecServerRuntimeOptions {
    pub fn from_optional_paths(
        farai_self_exe: Option<PathBuf>,
        farai_linux_sandbox_exe: Option<PathBuf>,
    ) -> std::io::Result<Self> {
        let farai_self_exe = farai_self_exe.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Codex executable path is not configured",
            )
        })?;
        Self::new(farai_self_exe, farai_linux_sandbox_exe)
    }

    pub fn new(
        farai_self_exe: PathBuf,
        farai_linux_sandbox_exe: Option<PathBuf>,
    ) -> std::io::Result<Self> {
        Ok(Self {
            exec_observer: None,
            linux_sandbox_pid_namespace: LinuxSandboxPidNamespace::default(),
            linux_sandbox_transparent_tcp: false,
            local_permission_override: None,
            proxy_private_ips_via_upstream: false,
            tcp_upstream_proxy: None,
            prefer_mxc: None,
            farai_self_exe: absolute_path(farai_self_exe)?,
            farai_linux_sandbox_exe: farai_linux_sandbox_exe.map(absolute_path).transpose()?,
            #[cfg(target_os = "macos")]
            allowed_symlinked_codex_home: None,
        })
    }

    /// Applies the PID namespace policy chosen by trusted executor provisioning.
    pub fn with_linux_sandbox_pid_namespace(mut self, mode: LinuxSandboxPidNamespace) -> Self {
        self.linux_sandbox_pid_namespace = mode;
        self
    }

    pub fn with_linux_sandbox_transparent_tcp(mut self, enabled: bool) -> Self {
        self.linux_sandbox_transparent_tcp = enabled;
        self
    }

    /// Applies the executor-imposed permission authority chosen by trusted
    /// executor provisioning; remote request policy cannot change it.
    pub fn with_local_permission_override(
        mut self,
        override_rule: Option<LocalPermissionOverride>,
    ) -> Self {
        self.local_permission_override = override_rule;
        self
    }

    pub fn with_exec_observer(mut self, observer: ExecObserver) -> Self {
        self.exec_observer = Some(observer);
        self
    }

    /// Routes permitted private IPs through the executor's configured upstream proxy.
    pub fn with_proxy_private_ips_via_upstream(mut self, enabled: bool) -> Self {
        self.proxy_private_ips_via_upstream = enabled;
        self
    }

    /// Applies the symlink opt-in resolved by the execution host's config loader.
    #[cfg(target_os = "macos")]
    pub fn with_allowed_symlinked_codex_home(
        mut self,
        allowed_symlinked_codex_home: Option<AbsolutePathBuf>,
    ) -> Self {
        self.allowed_symlinked_codex_home = allowed_symlinked_codex_home;
        self
    }
}

fn absolute_path(path: PathBuf) -> std::io::Result<AbsolutePathBuf> {
    AbsolutePathBuf::from_absolute_path(path.as_path())
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))
}
