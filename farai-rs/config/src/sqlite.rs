//! Shared SQLite location configuration.
//! New databases use DELETE on NFS and WAL elsewhere.
//!
//! This module carries only the pure path/policy configuration. Pool opening,
//! migrations, and integrity validation live in `farai-state`.

use farai_file_system::LocalLogsDir;
use farai_utils_absolute_path::AbsolutePathBuf;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::OnceCell;

/// Environment variable overriding the SQLite home directory.
pub const SQLITE_HOME_ENV: &str = "FARAI_SQLITE_HOME";
/// Legacy environment variable overriding the SQLite home directory.
pub const LEGACY_SQLITE_HOME_ENV: &str = "CODEX_SQLITE_HOME";

pub const LOGS_DB_FILENAME: &str = "logs_2.sqlite";
pub const GOALS_DB_FILENAME: &str = "goals_1.sqlite";
pub const MEMORIES_DB_FILENAME: &str = "memories_1.sqlite";
pub const QUEUE_DB_FILENAME: &str = "queue_1.sqlite";
pub const STATE_DB_FILENAME: &str = "state_5.sqlite";
pub const THREAD_HISTORY_DB_FILENAME: &str = "thread_history_1.sqlite";
pub const MEMORIES_V2_DB_FILENAME: &str = "memories_v2_1.sqlite";

/// Pure location/description data for one runtime database.
#[derive(Clone, Copy)]
pub struct RuntimeDbInfo {
    pub label: &'static str,
    pub filename: &'static str,
    pub uses_logs_home: bool,
    /// Opt in only after auditing writers for deferred read-to-write upgrades:
    /// an intervening reclamation commit can make those fail with SQLITE_BUSY_SNAPSHOT.
    pub background_reclamation: bool,
}

pub const STATE_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "state DB",
    filename: STATE_DB_FILENAME,
    uses_logs_home: false,
    background_reclamation: false,
};
pub const LOGS_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "log DB",
    filename: LOGS_DB_FILENAME,
    uses_logs_home: true,
    // Log transactions write before reading, so they already hold the writer lock.
    background_reclamation: true,
};
pub const GOALS_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "goals DB",
    filename: GOALS_DB_FILENAME,
    uses_logs_home: false,
    background_reclamation: false,
};
pub const MEMORIES_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "memories DB",
    filename: MEMORIES_DB_FILENAME,
    uses_logs_home: false,
    background_reclamation: false,
};
pub const MEMORIES_V2_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "memories v2 DB",
    filename: MEMORIES_V2_DB_FILENAME,
    uses_logs_home: false,
    background_reclamation: false,
};
pub const QUEUE_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "queue DB",
    filename: QUEUE_DB_FILENAME,
    uses_logs_home: false,
    background_reclamation: false,
};
pub const THREAD_HISTORY_DB_INFO: RuntimeDbInfo = RuntimeDbInfo {
    label: "thread history DB",
    filename: THREAD_HISTORY_DB_FILENAME,
    uses_logs_home: false,
    background_reclamation: false,
};

pub const RUNTIME_DB_INFOS: [RuntimeDbInfo; 7] = [
    STATE_DB_INFO,
    LOGS_DB_INFO,
    GOALS_DB_INFO,
    MEMORIES_DB_INFO,
    MEMORIES_V2_DB_INFO,
    QUEUE_DB_INFO,
    THREAD_HISTORY_DB_INFO,
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeDbPath {
    pub label: &'static str,
    pub path: PathBuf,
    pub background_reclamation: bool,
}

impl RuntimeDbInfo {
    pub fn path(&self, sqlite: &SqliteConfig) -> PathBuf {
        let home = if self.uses_logs_home {
            sqlite.logs_home()
        } else {
            sqlite.home()
        };
        home.join(self.filename)
    }
}

/// Tracks which database files already received an integrity check.
/// Validation itself lives in `farai-state`; this shell is pure shared state.
#[derive(Clone, Debug, Default)]
pub struct SqliteQuickCheckGuard {
    attempted: Arc<tokio::sync::Mutex<std::collections::HashSet<file_id::FileId>>>,
}

impl SqliteQuickCheckGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a validation attempt for `path`; returns false if one was already recorded.
    #[doc(hidden)]
    pub async fn record_attempt(&self, path: &Path) -> anyhow::Result<bool> {
        let id = file_id::get_file_id(path)?;
        Ok(self.attempted.lock().await.insert(id))
    }

    #[doc(hidden)]
    pub async fn contains_file_id(&self, id: &file_id::FileId) -> bool {
        self.attempted.lock().await.contains(id)
    }
}

/// Resolved configuration shared by all farai SQLite connections.
/// Clones share directory locks, filesystem probes, and quick-check attempts.
#[derive(Clone, Debug)]
pub struct SqliteConfig {
    sqlite_home: AbsolutePathBuf,
    local_logs_dir: Option<LocalLogsDir>,
    is_nfs: Arc<OnceCell<bool>>,
    logs_is_nfs: Arc<OnceCell<bool>>,
    enforce_delete_on_nfs: bool,
    quick_check_guard: SqliteQuickCheckGuard,
}

// Directory locks, cached filesystem information, and validation history are operational state,
// not part of configuration equality.
impl PartialEq for SqliteConfig {
    fn eq(&self, other: &Self) -> bool {
        self.sqlite_home == other.sqlite_home
            && self.enforce_delete_on_nfs == other.enforce_delete_on_nfs
            && self.local_logs_dir.as_ref().map(LocalLogsDir::path)
                == other.local_logs_dir.as_ref().map(LocalLogsDir::path)
    }
}

impl Eq for SqliteConfig {}

/// Whether the journal mode should prefer rollback journals over WAL for this configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JournalModePreference {
    InitializeWal,
    InitializeDelete,
    RequireDelete,
}

impl JournalModePreference {
    pub fn prefers_rollback(self) -> bool {
        !matches!(self, Self::InitializeWal)
    }
}

impl SqliteConfig {
    /// Construct the configuration with the resolved `unsafe_enforce_sqlite_journal_mode` requirement.
    pub fn from_sqlite_home_with_nfs_enforcement(
        sqlite_home: AbsolutePathBuf,
        enforce_delete_on_nfs: bool,
    ) -> Self {
        Self {
            sqlite_home,
            local_logs_dir: None,
            is_nfs: Arc::new(OnceCell::new()),
            logs_is_nfs: Arc::new(OnceCell::new()),
            enforce_delete_on_nfs,
            quick_check_guard: SqliteQuickCheckGuard::new(),
        }
    }

    /// When enforcement is enabled, migrate existing WAL databases on NFS before opening them.
    /// Other clients on all hosts must remain stopped during migration.
    pub fn enable_delete_mode_on_nfs(mut self, enabled: bool) -> Self {
        self.enforce_delete_on_nfs = enabled;
        self
    }

    pub fn new_for_testing(sqlite_home: AbsolutePathBuf) -> Self {
        Self::from_sqlite_home_with_nfs_enforcement(
            sqlite_home,
            /*enforce_delete_on_nfs*/ false,
        )
    }

    pub fn home(&self) -> &Path {
        self.sqlite_home.as_path()
    }

    /// Select the logs directory without accessing it until its database is opened.
    pub fn with_local_logs_home(mut self, home: PathBuf) -> Self {
        self.local_logs_dir = Some(LocalLogsDir::new(home));
        self.logs_is_nfs = Arc::new(OnceCell::new());
        self
    }

    pub fn logs_home(&self) -> &Path {
        self.local_logs_dir
            .as_ref()
            .map_or(self.home(), LocalLogsDir::path)
    }

    /// Detects if the sqlite_home directory is under the NFS mount (once per the lifetime)
    pub async fn is_nfs(&self) -> anyhow::Result<bool> {
        probe_nfs(self.home(), &self.is_nfs).await
    }

    pub async fn prefers_rollback_journal(&self) -> bool {
        self.is_nfs()
            .await
            .is_ok_and(|is_nfs| self.journal_mode_preference(is_nfs).prefers_rollback())
    }

    /// Resolved journal-mode policy for the probed filesystem type.
    pub fn journal_mode_preference(&self, is_nfs: bool) -> JournalModePreference {
        if !is_nfs {
            JournalModePreference::InitializeWal
        } else if self.enforce_delete_on_nfs {
            JournalModePreference::RequireDelete
        } else {
            JournalModePreference::InitializeDelete
        }
    }

    pub async fn logs_are_on_nfs(&self) -> anyhow::Result<bool> {
        probe_nfs(self.logs_home(), &self.logs_is_nfs).await
    }

    #[doc(hidden)]
    pub fn enforce_delete_on_nfs(&self) -> bool {
        self.enforce_delete_on_nfs
    }

    #[doc(hidden)]
    pub fn has_local_logs_dir(&self) -> bool {
        self.local_logs_dir.is_some()
    }

    #[doc(hidden)]
    pub fn local_logs_dir_initialize_marker(&self) -> Option<&LocalLogsDir> {
        self.local_logs_dir.as_ref()
    }

    #[doc(hidden)]
    pub fn is_nfs_cell(&self) -> &OnceCell<bool> {
        &self.is_nfs
    }

    #[doc(hidden)]
    pub fn logs_is_nfs_cell(&self) -> &OnceCell<bool> {
        &self.logs_is_nfs
    }

    #[doc(hidden)]
    pub fn quick_check_guard(&self) -> &SqliteQuickCheckGuard {
        &self.quick_check_guard
    }

    /// Return the path to the primary state database.
    pub fn state_db_path(&self) -> PathBuf {
        STATE_DB_INFO.path(self)
    }

    /// Return the path to the logs database.
    pub fn logs_db_path(&self) -> PathBuf {
        LOGS_DB_INFO.path(self)
    }

    pub fn legacy_logs_db_path(&self) -> Option<PathBuf> {
        let path = self.home().join(LOGS_DB_FILENAME);
        (path != self.logs_db_path()).then_some(path)
    }

    /// Return the path to the goals database.
    pub fn goals_db_path(&self) -> PathBuf {
        GOALS_DB_INFO.path(self)
    }

    /// Return the path to the memories database.
    pub fn memories_db_path(&self) -> PathBuf {
        MEMORIES_DB_INFO.path(self)
    }

    pub fn memories_v2_db_path(&self) -> PathBuf {
        MEMORIES_V2_DB_INFO.path(self)
    }

    /// Return the path to the durable user-message queue database.
    pub fn queue_db_path(&self) -> PathBuf {
        QUEUE_DB_INFO.path(self)
    }

    /// Return the path to the paginated thread-history database.
    pub fn thread_history_db_path(&self) -> PathBuf {
        THREAD_HISTORY_DB_INFO.path(self)
    }

    /// Return the paths to every database managed by the state runtime.
    pub fn runtime_db_paths(&self) -> Vec<RuntimeDbPath> {
        RUNTIME_DB_INFOS
            .iter()
            .map(|info| RuntimeDbPath {
                label: info.label,
                path: info.path(self),
                background_reclamation: info.background_reclamation,
            })
            .collect()
    }

    pub fn reclamation_db_paths(&self) -> Vec<RuntimeDbPath> {
        self.runtime_db_paths()
            .into_iter()
            .filter(|db| db.background_reclamation)
            .chain(self.legacy_logs_db_path().map(|path| RuntimeDbPath {
                label: "legacy log DB",
                path,
                background_reclamation: true,
            }))
            .collect()
    }
}

#[doc(hidden)]
pub async fn probe_nfs(home: &Path, probe: &OnceCell<bool>) -> anyhow::Result<bool> {
    probe
        .get_or_try_init(|| async {
            let home = home.to_path_buf();
            Ok(tokio::task::spawn_blocking(move || farai_file_system::is_nfs(&home)).await??)
        })
        .await
        .copied()
}
