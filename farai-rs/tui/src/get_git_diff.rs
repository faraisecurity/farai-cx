//! Collect staged, unstaged, and untracked patches relative to the worktree root for `/diff`.
//! Both comparisons are needed even when the working tree matches the last commit.

use std::path::Path;
use std::time::Duration;

use crate::workspace_command::WorkspaceCommand;
use crate::workspace_command::WorkspaceCommandExecutor;
use crate::workspace_command::WorkspaceCommandOutput;
use farai_git_utils::FsmonitorOverride;
use farai_git_utils::FsmonitorProbeRunner;
use farai_git_utils::decode_git_path;
use farai_git_utils::detect_fsmonitor_override;

const DIFF_ARGS: &[&str] = &[
    "diff",
    "--no-textconv",
    "--no-ext-diff",
    "--submodule=short",
    "--ignore-submodules=dirty",
    "--color",
];
const DIFF_COMMAND_TIMEOUT: Duration = Duration::from_secs(/*secs*/ 30);
const DISABLE_HOOKS_CONFIG: &str = if cfg!(windows) {
    "core.hooksPath=NUL"
} else {
    "core.hooksPath=/dev/null"
};
const WORKTREE_PROBE: &[&str] = &[
    "rev-parse",
    "--is-inside-work-tree",
    "--show-cdup",
    "--absolute-git-dir",
];
const UNTRACKED_LIST: &[&str] = &[
    "-c",
    "core.quotePath=true",
    "ls-files",
    "--others",
    "--exclude-standard",
];
const EXECUTABLE_FILTER_CONFIG_PATTERN: &str = r"^filter\..*\.(clean|process)$";

// `/diff` may execute Git through a remote workspace, so git-utils owns the
// probe policy while this adapter keeps command execution in the TUI layer.
// WorkspaceCommand bounds each call; `/diff` has no aggregate command deadline.
struct DiffCommands<'a> {
    runner: &'a dyn WorkspaceCommandExecutor,
    cwd: &'a Path,
    root_args: Vec<String>,
    permission_profile: Option<&'a str>,
}

impl DiffCommands<'_> {
    fn command(&self, argv: impl IntoIterator<Item = impl Into<String>>) -> WorkspaceCommand {
        // Keep Git local regardless of the session's network permissions. Deny all
        // transports for older Git versions that ignore GIT_NO_LAZY_FETCH.
        let mut command = WorkspaceCommand::new(argv, self.cwd.to_path_buf())
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "");
        // Keep the session cwd for permission resolution. Only Git changes directory.
        command.argv.splice(1..1, self.root_args.iter().cloned());
        if let Some(profile) = self.permission_profile {
            command.permission_profile = Some(profile.to_owned());
        }
        command
    }
}

impl FsmonitorProbeRunner for DiffCommands<'_> {
    async fn run_probe(&mut self, args: &[&str]) -> Option<Vec<u8>> {
        let argv = ["git", "-c", farai_git_utils::SAFE_BARE_REPOSITORY_CONFIG]
            .into_iter()
            .chain(args.iter().copied());
        let command = self.command(argv);
        match self.runner.run(command).await {
            Ok(output) if output.success() => Some(output.stdout.into_bytes()),
            _ => None,
        }
    }
}

/// Return value of [`get_git_diff`].
///
/// * `bool` – Whether the current working directory is inside a Git repo.
/// * `String` – The concatenated diff (may be empty).
pub(crate) async fn get_git_diff(
    runner: &dyn WorkspaceCommandExecutor,
    cwd: &Path,
    permission_profile: Option<&str>,
) -> Result<(bool, String), String> {
    // A reattached client inherits the ID but not the flags that defined it.
    // Check custom IDs once so all Git commands use the same selection.
    let permission_profile = match permission_profile {
        Some(id) if !id.starts_with(':') => runner
            .has_permission_profile(cwd, id)
            .await
            .map_err(|err| err.to_string())?
            .then_some(id),
        profile => profile,
    };
    let mut commands = DiffCommands {
        runner,
        cwd,
        root_args: Vec::new(),
        permission_profile,
    };
    let Some(root_args) = worktree_root_args(&commands).await? else {
        return Ok((false, String::new()));
    };
    commands.root_args = root_args;

    // Probe once per `/diff` and reuse the result for all subsequent Git commands.
    let fsmonitor = detect_fsmonitor_override(&mut commands).await;

    // Keep `/diff` informational: repository configuration must not select executable diff helpers.
    let diff_config_overrides = diff_filter_config_overrides(&commands, fsmonitor).await?;
    let (unstaged, staged, untracked) = tokio::join!(
        run_git_capture_diff(&commands, fsmonitor, &diff_config_overrides, &[]),
        run_git_capture_diff(&commands, fsmonitor, &diff_config_overrides, &["--cached"]),
        run_git_capture_stdout(&commands, fsmonitor, UNTRACKED_LIST),
    );
    let mut working_tree = unstaged?.stdout;
    let untracked_output = untracked?;

    let mut warnings = String::new();
    // A partial clone may lack a HEAD blob needed only for the staged comparison.
    let staged = match staged {
        Ok(output) => output.stdout,
        Err(_) => {
            warnings.push_str("Warning: incomplete diff. Staged changes are unavailable.\n");
            String::new()
        }
    };
    // The workspace runner decodes stdout as text. Keep the listing ASCII
    // until each pathname can be decoded independently and without loss.
    for line in untracked_output.lines() {
        let Some(file) = decode_git_path(line) else {
            warnings.push_str(&format!(
                "Warning: incomplete diff. Unsupported untracked path {line}.\n"
            ));
            continue;
        };
        // Git lists untracked nested repositories as directories.
        if file.ends_with('/') {
            continue;
        }
        // Git recognizes /dev/null even on Windows. The workspace may be remote.
        let args = ["--no-index", "--", "/dev/null", &file];
        let output =
            run_git_capture_diff(&commands, fsmonitor, &diff_config_overrides, &args).await?;
        // An input can disappear between ls-files and diff. Keep the other patches visible.
        if output.exit_code == 1 && output.stdout.is_empty() && !output.stderr.is_empty() {
            warnings.push_str(&format!(
                "Warning: incomplete diff. Could not compare {file:?}.\n"
            ));
        }
        working_tree.push_str(&output.stdout);
    }

    let mut diff = format_diff(&staged, working_tree);
    diff.insert_str(0, &warnings);
    Ok((true, diff))
}

pub(crate) fn format_diff(staged: &str, working_tree: String) -> String {
    if staged.is_empty() {
        return working_tree;
    }

    let mut diff = format!("\x1b[1mStaged\x1b[0m\n{staged}");
    if !working_tree.is_empty() {
        diff.push_str("\n\x1b[1mUnstaged and untracked\x1b[0m\n");
        diff.push_str(&working_tree);
    }
    diff
}

/// Helper that executes `git` with the given `args` and returns `stdout` as a
/// UTF-8 string. Any non-zero exit status is considered an *error*.
async fn run_git_capture_stdout(
    commands: &DiffCommands<'_>,
    fsmonitor: FsmonitorOverride,
    args: &[&str],
) -> Result<String, String> {
    let output = run_git_command(commands, fsmonitor, &[], args).await?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "git {:?} failed with status {}",
            args, output.exit_code
        ))
    }
}

/// Git returns 1 for differences, but also for unreadable --no-index inputs.
async fn run_git_capture_diff(
    commands: &DiffCommands<'_>,
    fsmonitor: FsmonitorOverride,
    config_overrides: &[(String, String)],
    args: &[&str],
) -> Result<WorkspaceCommandOutput, String> {
    let args = [DIFF_ARGS, args].concat();
    let output = run_git_command(commands, fsmonitor, config_overrides, &args).await?;
    if output.success() || output.exit_code == 1 {
        Ok(output)
    } else {
        Err(format!(
            "git {:?} failed with status {}",
            args, output.exit_code
        ))
    }
}

/// Return Git configuration overrides that prevent configured filter drivers
/// from executing while generating diffs.
async fn diff_filter_config_overrides(
    commands: &DiffCommands<'_>,
    fsmonitor: FsmonitorOverride,
) -> Result<Vec<(String, String)>, String> {
    let args = [
        "config",
        "--null",
        "--name-only",
        "--get-regexp",
        EXECUTABLE_FILTER_CONFIG_PATTERN,
    ];
    let output = run_git_command(commands, fsmonitor, &[], &args).await?;
    if output.exit_code != 0 && output.exit_code != 1 {
        return Err(format!(
            "git {:?} failed with status {}",
            args, output.exit_code
        ));
    }

    let mut drivers = output
        .stdout
        .split('\0')
        .filter_map(|key| {
            key.strip_suffix(".clean")
                .or_else(|| key.strip_suffix(".process"))
        })
        .map(str::to_string)
        .collect::<Vec<_>>();
    drivers.sort();
    drivers.dedup();

    Ok(drivers
        .into_iter()
        .flat_map(|driver| {
            [
                (format!("{driver}.clean"), String::new()),
                (format!("{driver}.process"), String::new()),
                (format!("{driver}.required"), "false".to_string()),
            ]
        })
        .collect())
}

/// Pin the discovered repository when changing Git's directory. Relative
/// GIT_DIR and GIT_WORK_TREE would otherwise be reinterpreted after -C.
async fn worktree_root_args(commands: &DiffCommands<'_>) -> Result<Option<Vec<String>>, String> {
    // `rev-parse` does not inspect the worktree, and probing before this check
    // would also run extra Git commands outside repositories.
    let output =
        run_git_command(commands, FsmonitorOverride::Disabled, &[], WORKTREE_PROBE).await?;
    // Exit 128 also covers inaccessible worktree metadata. Recognize the
    // ordinary discovery miss and preserve other (including localized) diagnostics.
    let stderr = output.stderr.trim_end();
    if commands.permission_profile.is_some()
        && !output.success()
        && !(output.exit_code == 128
            && stderr == "fatal: not a git repository (or any of the parent directories): .git")
    {
        return Err(format!(
            "git rev-parse failed under the session permission profile (exit {}).\n{stderr}",
            output.exit_code,
        ));
    }
    let mut fields = output.stdout.splitn(3, '\n');
    if !output.success() || fields.next() != Some("true") {
        return Ok(None);
    }
    let Some(root) = fields.next() else {
        return Err("git rev-parse did not return the worktree root".to_string());
    };
    if root.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let git_dir = fields
        .next()
        .and_then(|dir| dir.strip_suffix('\n'))
        .filter(|dir| !dir.is_empty())
        .ok_or_else(|| "git rev-parse did not return the Git directory".to_string())?;
    Ok(Some(vec![
        "-C".to_string(),
        root.to_string(),
        format!("--git-dir={git_dir}"),
        "--work-tree=.".to_string(),
    ]))
}

async fn run_git_command(
    commands: &DiffCommands<'_>,
    fsmonitor: FsmonitorOverride,
    config_overrides: &[(String, String)],
    args: &[&str],
) -> Result<WorkspaceCommandOutput, String> {
    let argv = [
        "git",
        "-c",
        farai_git_utils::SAFE_BARE_REPOSITORY_CONFIG,
        "-c",
        fsmonitor.git_config_arg(),
        "-c",
        DISABLE_HOOKS_CONFIG,
    ]
    .into_iter()
    .chain(args.iter().copied());
    let mut command = commands
        .command(argv)
        .timeout(DIFF_COMMAND_TIMEOUT)
        .disable_output_cap();
    if !config_overrides.is_empty() {
        command = command.env("GIT_CONFIG_COUNT", config_overrides.len().to_string());
        for (index, (key, value)) in config_overrides.iter().enumerate() {
            command = command
                .env(format!("GIT_CONFIG_KEY_{index}"), key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
    }
    commands
        .runner
        .run(command)
        .await
        .map_err(|err| err.to_string())
}

