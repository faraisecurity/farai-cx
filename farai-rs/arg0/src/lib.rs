use std::ffi::OsString;
use std::fs::File;
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;

#[cfg(feature = "local-exec")]
use farai_apply_patch::CODEX_CORE_APPLY_PATCH_ARG1;
use farai_async_utils::THREAD_STACK_SIZE_BYTES;
#[cfg(all(unix, feature = "local-exec"))]
use farai_exec_server::CODEX_ARG0_EXEC_HELPER_ARG1;
#[cfg(feature = "local-exec")]
use farai_exec_server::CODEX_FS_HELPER_ARG1;
use farai_install_context::InstallContext;
#[cfg(feature = "local-exec")]
use farai_sandboxing::linux::CODEX_LINUX_SANDBOX_ARG0;
use farai_utils_home_dir::find_codex_home;
#[cfg(all(target_os = "windows", feature = "local-exec"))]
use farai_windows_sandbox::CODEX_WINDOWS_SANDBOX_ARG1;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use tempfile::TempDir;

/// Pane-scoped credential. Only the interactive CLI may retain a private copy.
pub const TERMINAL_RESUME_TOKEN_ENV: &str = "OSC7577_TOKEN";
// Older draft terminals also pass a credential. Strip it, but never report with it.
const LEGACY_RESUME_TOKEN_ENV: &str = "PROGRAM_RESUME_TOKEN";

const APPLY_PATCH_ARG0: &str = "apply_patch";
const MISSPELLED_APPLY_PATCH_ARG0: &str = "applypatch";
const LOCK_FILENAME: &str = ".lock";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Arg0DispatchPaths {
    /// Stable path to the current farai executable for child re-execs.
    ///
    /// Prefer this over [`std::env::current_exe()`] in code that may run under
    /// a test harness, where `current_exe()` can point at the harness binary
    /// instead of the real farai CLI.
    pub farai_self_exe: Option<PathBuf>,
    pub farai_linux_sandbox_exe: Option<PathBuf>,
    /// Always absent; retained for clients that still pass the retired wrapper path.
    pub main_execve_wrapper_exe: Option<PathBuf>,
}

/// Keeps the per-session PATH entry alive and locked for the process lifetime.
pub struct Arg0PathEntryGuard {
    // Fields drop in declaration order. Close the lock before removing its
    // directory so NFS does not retain the open file as a `.nfs*` entry.
    _lock_file: File,
    _temp_dir: TempDir,
    paths: Arg0DispatchPaths,
}

impl Arg0PathEntryGuard {
    fn new(temp_dir: TempDir, lock_file: File, paths: Arg0DispatchPaths) -> Self {
        Self {
            _temp_dir: temp_dir,
            _lock_file: lock_file,
            paths,
        }
    }

    pub fn paths(&self) -> &Arg0DispatchPaths {
        &self.paths
    }
}

pub fn arg0_dispatch() -> Option<Arg0PathEntryGuard> {
    // Linux procfs retains the initial environment even after remove_var.
    let keys = [TERMINAL_RESUME_TOKEN_ENV, LEGACY_RESUME_TOKEN_ENV];
    #[cfg(target_os = "linux")]
    if keys.iter().any(|key| std::env::var_os(key).is_some())
        && let Err(err) = farai_process_hardening::disable_process_dumping()
    {
        eprintln!("Could not protect the terminal resume credential: {err}");
        std::process::exit(1);
    }
    for key in keys {
        // SAFETY: single-threaded startup, before even the Linux spawn helper.
        unsafe { std::env::remove_var(key) };
    }

    #[cfg(target_os = "linux")]
    farai_utils_pty::init_spawn_helper(std::env::args_os());
    // Determine if we were invoked via the special alias.
    #[cfg(feature = "local-exec")]
    {
        let mut args = std::env::args_os();
        let argv0 = args.next().unwrap_or_default();
        let exe_name = Path::new(&argv0)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");

        // Older system bwrap cannot override argv[0]. Network and mount
        // verification options may precede the inner descriptor argument.
        #[cfg(all(target_os = "linux", feature = "local-exec"))]
        if Path::new(&argv0).parent() == Some(Path::new("/proc/self/fd")) {
            let marker = format!("--inner-exe-fd={exe_name}");
            if std::env::args_os()
                .skip(1)
                .take_while(|arg| arg != "--")
                .any(|arg| arg == marker.as_str())
            {
                farai_linux_sandbox::run_main();
            }
        }
        #[cfg(feature = "local-exec")]
        if exe_name == CODEX_LINUX_SANDBOX_ARG0 {
            // Safety: [`run_main`] never returns.
            farai_linux_sandbox::run_main();
        } else if cfg!(feature = "local-exec")
            && (exe_name == APPLY_PATCH_ARG0 || exe_name == MISSPELLED_APPLY_PATCH_ARG0)
        {
            #[cfg(feature = "local-exec")]
            farai_apply_patch::main();
        }

        let argv1 = args.next().unwrap_or_default();
        #[cfg(feature = "local-exec")]
        if argv1 == farai_sandboxing::CODEX_WINDOWS_MXC_ARG1 {
            farai_sandboxing::run_windows_mxc_main();
        }
        #[cfg(all(unix, feature = "local-exec"))]
        if argv1 == CODEX_ARG0_EXEC_HELPER_ARG1 {
            farai_exec_server::run_arg0_exec_helper_main();
        }
        #[cfg(feature = "local-exec")]
        if argv1 == CODEX_FS_HELPER_ARG1 {
            farai_exec_server::run_fs_helper_main();
        }
        #[cfg(all(target_os = "windows", feature = "local-exec"))]
        if argv1 == CODEX_WINDOWS_SANDBOX_ARG1 {
            farai_windows_sandbox::run_windows_sandbox_wrapper_main();
        }
        #[cfg(feature = "local-exec")]
        if argv1 == CODEX_CORE_APPLY_PATCH_ARG1 {
            let patch_arg = args.next().and_then(|s| s.to_str().map(str::to_owned));
            let exit_code = match patch_arg {
                Some(patch_arg) => {
                    let mut stdout = std::io::stdout();
                    let mut stderr = std::io::stderr();
                    let cwd = match farai_utils_absolute_path::AbsolutePathBuf::current_dir() {
                        Ok(cwd) => cwd,
                        Err(_) => std::process::exit(1),
                    };
                    let runtime = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime,
                        Err(_) => std::process::exit(1),
                    };
                    let cwd = cwd.into();
                    match runtime.block_on(farai_apply_patch::apply_patch(
                        &patch_arg,
                        &cwd,
                        &mut stdout,
                        &mut stderr,
                        farai_exec_server::LOCAL_FS.as_ref(),
                        /*sandbox*/ None,
                    )) {
                        Ok(_) => 0,
                        Err(_) => 1,
                    }
                }
                None => {
                    eprintln!(
                        "Error: {CODEX_CORE_APPLY_PATCH_ARG1} requires a UTF-8 PATCH argument."
                    );
                    1
                }
            };
            std::process::exit(exit_code);
        }
    }

    // This modifies the environment, which is not thread-safe, so do this
    // before creating any threads/the Tokio runtime.
    load_dotenv();

    let (path_entry_guard, updated_path_env_var) = prepare_path_env_var_with_aliases(
        InstallContext::current(),
        std::env::var_os("PATH"),
        prepare_path_entry_for_codex_aliases,
    );
    if let Some(updated_path_env_var) = updated_path_env_var {
        // It is safe to call set_var() because our process is single-threaded at
        // this point in its execution.
        unsafe {
            std::env::set_var("PATH", updated_path_env_var);
        }
    }
    path_entry_guard
}

fn prepare_path_env_var_with_aliases(
    install_context: &InstallContext,
    existing_path: Option<OsString>,
    prepare_aliases: impl FnOnce(Option<OsString>) -> std::io::Result<(Arg0PathEntryGuard, OsString)>,
) -> (Option<Arg0PathEntryGuard>, Option<OsString>) {
    let package_path = path_env_with_package_path_dir(install_context, existing_path.clone());
    let path_for_aliases = package_path.clone().or(existing_path);

    match prepare_aliases(path_for_aliases) {
        Ok((path_entry, updated_path_env_var)) => (Some(path_entry), Some(updated_path_env_var)),
        Err(err) => {
            // It is possible that farai will proceed successfully even if
            // creating helper aliases fails, so warn the user and move on.
            eprintln!("WARNING: proceeding, even though we could not create PATH aliases: {err}");
            (None, package_path)
        }
    }
}

/// While we want to deploy the farai CLI as a single executable for simplicity,
/// we also want to expose some of its functionality as distinct CLIs, so we use
/// the "arg0 trick" to determine which CLI to dispatch. This effectively allows
/// us to simulate deploying multiple executables as a single binary on Mac and
/// Linux (but not Windows).
///
/// When the current executable is invoked through the hard-link or alias named
/// `farai-linux-sandbox` we *directly* execute
/// [`farai_linux_sandbox::run_main`] (which never returns). Otherwise we:
///
/// 1.  Load `.env` values from `~/.config/farai/.env` before creating any threads.
/// 2.  Spawn a main runtime thread with a controlled stack size.
/// 3.  Construct a Tokio multi-thread runtime.
/// 4.  Capture the current executable path and derive the
///     `farai-linux-sandbox` helper path (falling back to the current
///     executable if needed) so children can re-invoke the sandbox when running
///     on Linux.
/// 5.  Execute the provided async `main_fn` inside that runtime, forwarding any
///     error. Note that `main_fn` receives [`Arg0DispatchPaths`], which
///     contains the helper executable paths needed to construct
///     [`farai_core::config::Config`].
///
/// This function should be used to wrap any `main()` function in binary crates
/// in this workspace that depends on these helper CLIs.
pub fn arg0_dispatch_or_else<F, Fut>(main_fn: F) -> anyhow::Result<()>
where
    F: FnOnce(Arg0DispatchPaths) -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<()>>,
{
    // Retain the TempDir so it exists for the lifetime of the invocation of
    // this executable. Admittedly, we could invoke `keep()` on it, but it
    // would be nice to avoid leaving temporary directories behind, if possible.
    let path_entry_guard = arg0_dispatch();
    let current_exe = std::env::current_exe().ok();

    #[cfg(all(target_os = "linux", feature = "local-exec"))]
    if let Some(exe) = &current_exe {
        let seal_bwrap = farai_linux_sandbox::prepare_bundled_bwrap(exe);
        let alias = linux_sandbox_exe_path(path_entry_guard.as_ref(), /*current_exe*/ None);
        farai_sandboxing::linux::register_self_helper(exe.clone(), alias, seal_bwrap);
    }

    // Regular invocation. Run the async entry point on a thread with the same
    // stack budget as Tokio workers; `Runtime::block_on` otherwise runs the
    // top-level future on the caller's OS stack.
    let handle = std::thread::Builder::new()
        .name("codex-main".to_string())
        .stack_size(THREAD_STACK_SIZE_BYTES)
        .spawn(move || {
            let runtime = build_runtime()?;
            runtime.block_on(run_main_with_arg0_guard(
                path_entry_guard,
                current_exe,
                main_fn,
            ))
        })?;
    match handle.join() {
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

async fn run_main_with_arg0_guard<F, Fut>(
    path_entry_guard: Option<Arg0PathEntryGuard>,
    current_exe: Option<PathBuf>,
    main_fn: F,
) -> anyhow::Result<()>
where
    F: FnOnce(Arg0DispatchPaths) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let paths = Arg0DispatchPaths {
        main_execve_wrapper_exe: None,
        farai_self_exe: current_exe.clone(),
        farai_linux_sandbox_exe: if cfg!(target_os = "linux") {
            #[cfg(feature = "local-exec")]
            {
                linux_sandbox_exe_path(path_entry_guard.as_ref(), current_exe)
            }
            #[cfg(not(feature = "local-exec"))]
            {
                None
            }
        } else {
            None
        },
    };

    let result = main_fn(paths).await;
    // Keep the arg0 tempdir guard alive until the async entry point finishes;
    // runtime paths above can point at aliases inside that directory.
    drop(path_entry_guard);
    result
}

#[cfg(feature = "local-exec")]
fn linux_sandbox_exe_path(
    path_entry_guard: Option<&Arg0PathEntryGuard>,
    current_exe: Option<PathBuf>,
) -> Option<PathBuf> {
    // Prefer the `farai-linux-sandbox` alias when available so callers can
    // re-exec through a path whose basename still triggers arg0 dispatch on
    // bubblewrap builds that do not support `--argv0`.
    path_entry_guard
        .and_then(|path_entry| path_entry.paths().farai_linux_sandbox_exe.clone())
        .or(current_exe)
}

fn build_runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.enable_all();
    builder.thread_stack_size(THREAD_STACK_SIZE_BYTES);
    Ok(builder.build()?)
}

const ILLEGAL_ENV_VAR_PREFIX: &str = "CODEX_";

/// Load env vars from ~/.config/farai/.env.
///
/// Security: Do not allow `.env` files to create or modify any variables
/// with names starting with `CODEX_`.
fn load_dotenv() {
    if let Ok(farai_home) = find_codex_home()
        && let dotenv_path = farai_home.join(".env")
        && dotenv_path.is_file()
        && let Ok(iter) = dotenvy::from_path_iter(dotenv_path)
    {
        set_filtered(iter);
    }
}

/// Helper to set vars from a dotenvy iterator while filtering out `CODEX_` keys.
fn set_filtered<I>(iter: I)
where
    I: IntoIterator<Item = Result<(String, String), dotenvy::Error>>,
{
    for result in iter {
        let (key, value) = match result {
            Ok(entry) => entry,
            // read_line consumes invalid UTF-8 lines. Other read errors may repeat.
            Err(dotenvy::Error::Io(err)) if err.kind() != std::io::ErrorKind::InvalidData => break,
            Err(_) => continue,
        };
        if !key.to_ascii_uppercase().starts_with(ILLEGAL_ENV_VAR_PREFIX)
            && !key.eq_ignore_ascii_case(TERMINAL_RESUME_TOKEN_ENV)
            && !key.eq_ignore_ascii_case(LEGACY_RESUME_TOKEN_ENV)
        {
            // It is safe to call set_var() because our process is
            // single-threaded at this point in its execution.
            unsafe { std::env::set_var(&key, &value) };
        }
    }
}

/// Creates a temporary directory with either:
///
/// - UNIX: `apply_patch` symlink to the current executable
/// - WINDOWS: `apply_patch.bat` batch script to invoke the current executable
///   with the hidden `--codex-run-as-apply-patch` flag.
///
/// Returns the temporary directory guard and the PATH value that prepends the
/// temporary directory so `apply_patch` can be on the PATH without requiring the
/// user to install a separate executable, simplifying the deployment of farai
/// CLI.
/// Note: In debug builds the temp-dir guard is disabled to ease local testing.
///
/// IMPORTANT: Callers must update PATH before multiple threads are spawned.
fn prepare_path_entry_for_codex_aliases(
    existing_path: Option<OsString>,
) -> std::io::Result<(Arg0PathEntryGuard, OsString)> {
    let farai_home = find_codex_home()?;
    #[cfg(not(debug_assertions))]
    validate_codex_home_for_aliases(&farai_home, &std::env::temp_dir())?;

    prepare_aliases_in_home(&farai_home, existing_path)
}

#[cfg(any(not(debug_assertions), test))]
fn validate_codex_home_for_aliases(farai_home: &Path, temp_root: &Path) -> std::io::Result<()> {
    if farai_home.starts_with(temp_root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "Cannot create Codex helper binaries because FARAI_HOME resolves to {farai_home:?} under the system temporary directory {temp_root:?}. Set FARAI_HOME to an existing writable directory outside the system temporary directory."
            ),
        ));
    }
    Ok(())
}

// The production entry point validates the home before reaching this filesystem seam.
fn prepare_aliases_in_home(
    farai_home: &Path,
    existing_path: Option<OsString>,
) -> std::io::Result<(Arg0PathEntryGuard, OsString)> {
    std::fs::create_dir_all(farai_home)?;
    // Windows and WSL can share FARAI_HOME without sharing a lock namespace.
    // Keep each OS outside the legacy `tmp/arg0` root so older clients cannot
    // delete these helpers while their owning process is still running.
    let temp_root = farai_home
        .join("tmp")
        .join(format!("arg0-{}", std::env::consts::OS));
    std::fs::create_dir_all(&temp_root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        // Ensure only the current user can access the temp directory.
        std::fs::set_permissions(&temp_root, std::fs::Permissions::from_mode(0o700))?;
    }

    // Best-effort cleanup of stale per-session dirs. Ignore failures so startup proceeds.
    if let Err(err) = janitor_cleanup(&temp_root) {
        eprintln!("WARNING: failed to clean up stale arg0 temp dirs: {err}");
    }

    let temp_dir = tempfile::Builder::new()
        .prefix("farai-arg0")
        .tempdir_in(&temp_root)?;
    let path = temp_dir.path();

    let lock_path = path.join(LOCK_FILENAME);
    let lock_file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    lock_file.try_lock()?;

    let filenames: &[&str] = &[
        APPLY_PATCH_ARG0,
        MISSPELLED_APPLY_PATCH_ARG0,
        #[cfg(all(target_os = "linux", feature = "local-exec"))]
        CODEX_LINUX_SANDBOX_ARG0,
    ];
    for filename in filenames {
        let exe = std::env::current_exe()?;

        #[cfg(unix)]
        {
            let link = path.join(filename);
            symlink(&exe, &link)?;
        }

        #[cfg(windows)]
        {
            let batch_script = path.join(format!("{filename}.bat"));
            let exe = windows_batch_executable_path(&exe, path);
            std::fs::write(
                &batch_script,
                format!(
                    r#"@echo off
"{exe}" {CODEX_CORE_APPLY_PATCH_ARG1} %*
"#,
                ),
            )?;
        }
    }

    let updated_path_env_var = path_env_with_entry(path, existing_path);

    let paths = Arg0DispatchPaths {
        main_execve_wrapper_exe: None,
        farai_self_exe: std::env::current_exe().ok(),
        farai_linux_sandbox_exe: {
            #[cfg(all(target_os = "linux", feature = "local-exec"))]
            {
                Some(path.join(CODEX_LINUX_SANDBOX_ARG0))
            }
            #[cfg(not(all(target_os = "linux", feature = "local-exec")))]
            {
                None
            }
        },
    };

    Ok((
        Arg0PathEntryGuard::new(temp_dir, lock_file, paths),
        updated_path_env_var,
    ))
}

#[cfg(windows)]
fn windows_batch_executable_path(executable: &Path, alias_directory: &Path) -> String {
    pathdiff::diff_paths(executable, alias_directory)
        .filter(|relative_path| relative_path.is_relative())
        .map(|relative_path| format!("%~dp0{}", relative_path.display()))
        .unwrap_or_else(|| executable.display().to_string())
}

fn path_env_with_package_path_dir(
    install_context: &InstallContext,
    existing_path: Option<OsString>,
) -> Option<OsString> {
    let path_dir = install_context
        .package_layout
        .as_ref()
        .and_then(|package_layout| package_layout.path_dir.as_ref())?;
    Some(path_env_with_entry(path_dir.as_path(), existing_path))
}

fn path_env_with_entry(path_entry: &Path, existing_path: Option<OsString>) -> OsString {
    #[cfg(unix)]
    const PATH_SEPARATOR: &str = ":";

    #[cfg(windows)]
    const PATH_SEPARATOR: &str = ";";

    let capacity = path_entry.as_os_str().len()
        + existing_path
            .as_ref()
            .map_or(0, |existing_path| 1 + existing_path.len());
    let mut path_env_var = OsString::with_capacity(capacity);
    path_env_var.push(path_entry);
    if let Some(existing_path) = existing_path {
        path_env_var.push(PATH_SEPARATOR);
        path_env_var.push(existing_path);
    }
    path_env_var
}

fn janitor_cleanup(temp_root: &Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(temp_root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    let mut first_error = None;
    for entry in entries {
        let remove_stale_entry = || -> std::io::Result<()> {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                return Ok(());
            }
            let path = entry.path();
            let Some(lock_file) = try_lock_dir(&path)? else {
                return Ok(());
            };

            #[cfg(unix)]
            {
                // Rename while locked so initializers cannot publish at the old path,
                // then close the lock before deletion to avoid NFS silly rename.
                let retired_dir = TempDir::new_in(temp_root)?;
                std::fs::rename(&path, retired_dir.path())?;
                drop(lock_file);
                retired_dir.close()
            }
            #[cfg(not(unix))]
            {
                // No initializer had this lock file open, and new sessions create
                // their own directory. Close the handle so Windows can delete it.
                drop(lock_file);
                std::fs::remove_dir_all(path)
            }
        };

        // Another process may have removed the entry after it was listed.
        if let Err(err) = remove_stale_entry()
            && err.kind() != std::io::ErrorKind::NotFound
        {
            first_error.get_or_insert(err);
        }
    }

    first_error.map_or(Ok(()), Err)
}

fn try_lock_dir(dir: &Path) -> std::io::Result<Option<File>> {
    #[cfg(windows)]
    const ERROR_SHARING_VIOLATION: i32 = 32;

    let lock_path = dir.join(LOCK_FILENAME);
    let mut options = File::options();
    options.read(true).write(true);
    // Opening exclusively also protects initializers before they acquire the lock.
    #[cfg(windows)]
    options.share_mode(/*val*/ 0);
    let lock_file = match options.open(&lock_path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        #[cfg(windows)]
        Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => return Ok(None),
        Err(err) => return Err(err),
    };

    match lock_file.try_lock() {
        Ok(()) => Ok(Some(lock_file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
#[path = "janitor_tests.rs"]
mod janitor_tests;

