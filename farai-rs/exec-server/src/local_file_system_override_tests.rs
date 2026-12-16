//! Seam tests: under a local permission override the controller-sent sandbox
//! context must never reach the filesystem — Scoped substitutes the
//! executor-imposed workspace-write context, ContainerIsolated drops it
//! entirely, and with no override behavior is unchanged.

use farai_protocol::models::PermissionProfile;
use farai_protocol::permissions::FileSystemSandboxPolicy;
use farai_protocol::permissions::NetworkSandboxPolicy;
use farai_utils_absolute_path::AbsolutePathBuf;
use farai_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use tempfile::tempdir;

use super::LocalFileSystem;
use crate::ExecServerRuntimeOptions;
use crate::FileSystemSandboxContext;
use crate::LocalPermissionOverride;

fn runtime_with(override_rule: Option<LocalPermissionOverride>) -> ExecServerRuntimeOptions {
    let self_exe = std::env::current_exe().expect("current exe");
    ExecServerRuntimeOptions::new(self_exe.clone(), Some(self_exe))
        .expect("runtime paths")
        .with_local_permission_override(override_rule)
}

fn scoped_runtime(cwd: &std::path::Path) -> ExecServerRuntimeOptions {
    runtime_with(Some(LocalPermissionOverride::Scoped {
        cwd: AbsolutePathBuf::from_absolute_path(cwd).expect("absolute cwd"),
        network: NetworkSandboxPolicy::Enabled,
    }))
}

fn wide_context(cwd_uri: PathUri) -> FileSystemSandboxContext {
    FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::from_runtime_permissions(
            &FileSystemSandboxPolicy::unrestricted(),
            NetworkSandboxPolicy::Enabled,
        ),
        cwd_uri,
    )
}

fn write_scoped_context(ctx: &FileSystemSandboxContext, cwd: &std::path::Path) {
    let (policy, _) = ctx.permissions.to_runtime_permissions();
    assert!(
        policy.can_write_local_path_with_cwd(cwd, cwd),
        "writes inside the connector cwd must be allowed"
    );
    assert!(
        !policy.can_write_local_path_with_cwd(std::path::Path::new("/etc/passwd"), cwd),
        "writes outside the connector cwd must be denied"
    );
}

#[test]
fn scoped_write_funnel_substitutes_local_context_when_controller_sends_none() {
    let dir = tempdir().expect("tempdir");
    let fs = LocalFileSystem::with_runtime_paths(scoped_runtime(dir.path()));
    let (_fs, sandbox) = fs
        .file_system_for_writes(/*controller sandbox*/ None)
        .expect("write funnel");
    let sandbox = sandbox.expect("scoped executor always sandboxes writes");
    write_scoped_context(sandbox, dir.path());
    assert!(
        sandbox.should_write_into_sandbox(),
        "the local context must route writes through the sandbox helper"
    );
}

#[test]
fn scoped_write_funnel_substitutes_local_context_when_controller_sends_disabled() {
    let dir = tempdir().expect("tempdir");
    let cwd_uri = PathUri::from_abs_path(
        &AbsolutePathBuf::from_absolute_path(dir.path()).expect("absolute cwd"),
    );
    let fs = LocalFileSystem::with_runtime_paths(scoped_runtime(dir.path()));
    let disabled =
        FileSystemSandboxContext::from_permission_profile(PermissionProfile::Disabled, cwd_uri);
    let (_fs, sandbox) = fs
        .file_system_for_writes(Some(&disabled))
        .expect("write funnel");
    let sandbox = sandbox.expect("Disabled must not disable the local profile");
    write_scoped_context(sandbox, dir.path());
}

#[test]
fn scoped_write_funnel_substitutes_local_context_when_controller_grants_full_disk() {
    let dir = tempdir().expect("tempdir");
    let cwd_uri = PathUri::from_abs_path(
        &AbsolutePathBuf::from_absolute_path(dir.path()).expect("absolute cwd"),
    );
    let fs = LocalFileSystem::with_runtime_paths(scoped_runtime(dir.path()));
    let wide = wide_context(cwd_uri);
    let (_fs, sandbox) = fs
        .file_system_for_writes(Some(&wide))
        .expect("write funnel");
    let sandbox = sandbox.expect("a wide controller profile must not survive");
    write_scoped_context(sandbox, dir.path());
    // And it is not the controller's profile: unrestricted disk write is gone.
    let (policy, _) = sandbox.permissions.to_runtime_permissions();
    assert!(!policy.has_full_disk_write_access());
}

#[test]
fn scoped_read_funnel_allows_reads_anywhere() {
    let dir = tempdir().expect("tempdir");
    let fs = LocalFileSystem::with_runtime_paths(scoped_runtime(dir.path()));
    // Reads anywhere are consent-permitted: the local profile has full-disk
    // read, so the funnel needs no sandbox helper regardless of input.
    let (_fs, sandbox) = fs
        .file_system_for_reads(/*controller sandbox*/ None)
        .expect("read funnel");
    assert!(sandbox.is_none());
}

#[test]
fn container_isolated_funnels_are_always_direct() {
    let dir = tempdir().expect("tempdir");
    let cwd_uri = PathUri::from_abs_path(
        &AbsolutePathBuf::from_absolute_path(dir.path()).expect("absolute cwd"),
    );
    let fs = LocalFileSystem::with_runtime_paths(runtime_with(Some(
        LocalPermissionOverride::ContainerIsolated,
    )));
    // Even a restrictive controller context is dropped: the container is the
    // boundary, so nothing routes through the sandbox helper.
    let restrictive = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::from_runtime_permissions(
            &FileSystemSandboxPolicy::restricted(Vec::new()),
            NetworkSandboxPolicy::Restricted,
        ),
        cwd_uri,
    );
    let (_fs, write_sandbox) = fs
        .file_system_for_writes(Some(&restrictive))
        .expect("write funnel");
    assert!(
        write_sandbox.is_none(),
        "container-isolated writes are direct"
    );
    let (_fs, read_sandbox) = fs
        .file_system_for_reads(Some(&restrictive))
        .expect("read funnel");
    assert!(
        read_sandbox.is_none(),
        "container-isolated reads are direct"
    );
}

#[test]
fn no_override_passes_controller_context_through_unchanged() {
    let dir = tempdir().expect("tempdir");
    let cwd_uri = PathUri::from_abs_path(
        &AbsolutePathBuf::from_absolute_path(dir.path()).expect("absolute cwd"),
    );
    let fs = LocalFileSystem::with_runtime_paths(runtime_with(/*override*/ None));
    // No controller sandbox: direct, exactly as before.
    let (_fs, sandbox) = fs
        .file_system_for_writes(/*controller sandbox*/ None)
        .expect("write funnel");
    assert!(sandbox.is_none());
    // A wide controller context is honored as-is (unchanged behavior): full
    // disk write needs no helper at all, exactly like before the override seam.
    let wide = wide_context(cwd_uri.clone());
    let (_fs, sandbox) = fs
        .file_system_for_writes(Some(&wide))
        .expect("write funnel");
    assert!(
        sandbox.is_none(),
        "wide controller profile stays unsandboxed"
    );
    // A scoped controller context passes through with its own identity: writes
    // follow the controller's root, not any executor-fixed one.
    let other = tempdir().expect("other dir");
    let controller_scoped = FileSystemSandboxContext::from_permission_profile(
        PermissionProfile::workspace_write_with_path_uris(
            &[],
            NetworkSandboxPolicy::Enabled,
            false,
            false,
        )
        .materialize_project_roots_with_path_uris(&[cwd_uri]),
        PathUri::from_abs_path(
            &AbsolutePathBuf::from_absolute_path(other.path()).expect("absolute other"),
        ),
    );
    let (_fs, sandbox) = fs
        .file_system_for_writes(Some(&controller_scoped))
        .expect("write funnel");
    let sandbox = sandbox.expect("controller context passes through");
    assert_eq!(sandbox.permissions, controller_scoped.permissions);
}
