//! Application data & configuration directory resolution (AppData + Portable mode).

use std::path::{Path, PathBuf};

use directories::BaseDirs;

use crate::error::{ConfigError, Result};

const APP_DIR_NAME: &str = "LovelyShell";
const PORTABLE_MARKER: &str = "portable";
const PORTABLE_DATA_DIR: &str = "portable-data";

/// Resolved file system paths for LovelyShell persistence and logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    root: PathBuf,
    portable: bool,
}

impl AppPaths {
    /// Resolve paths for the running application.
    ///
    /// If a `portable` file or directory exists alongside the current executable,
    /// stores all data inside `<exe_dir>\portable-data`.
    /// Otherwise uses `%APPDATA%\LovelyShell` on Windows (or the platform config dir).
    pub fn resolve() -> Self {
        if let Ok(exe_path) = std::env::current_exe()
            && let Some(exe_dir) = exe_path.parent()
            && exe_dir.join(PORTABLE_MARKER).exists()
        {
            return Self {
                root: exe_dir.join(PORTABLE_DATA_DIR),
                portable: true,
            };
        }

        if let Some(base_dirs) = BaseDirs::new() {
            return Self {
                root: base_dirs.config_dir().join(APP_DIR_NAME),
                portable: false,
            };
        }

        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return Self {
                root: PathBuf::from(appdata).join(APP_DIR_NAME),
                portable: false,
            };
        }

        Self {
            root: PathBuf::from(".lovelyshell"),
            portable: true,
        }
    }

    /// Construct paths rooted at an explicit directory (ideal for tests and custom profiles).
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            portable: false,
        }
    }

    /// Construct paths rooted at an explicit directory with a custom portable flag.
    pub fn from_root_portable(root: impl Into<PathBuf>, portable: bool) -> Self {
        Self {
            root: root.into(),
            portable,
        }
    }

    /// Root configuration directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether portable mode is active.
    pub fn is_portable(&self) -> bool {
        self.portable
    }

    /// Path to `config.toml`.
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// Path to persisted workspace/tab/split session state (`session.json`).
    pub fn session_file(&self) -> PathBuf {
        self.root.join("session.json")
    }

    /// Path to smart command history store (`history.json`).
    pub fn history_file(&self) -> PathBuf {
        self.root.join("history.json")
    }

    /// Path to command snippets store (`snippets.json`).
    pub fn snippets_file(&self) -> PathBuf {
        self.root.join("snippets.json")
    }

    /// Path to custom SSH hosts store (`ssh_hosts.json`).
    pub fn ssh_hosts_file(&self) -> PathBuf {
        self.root.join("ssh_hosts.json")
    }

    /// Path to runtime log directory (`logs/`).
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Ensure root and log directories exist on disk.
    pub fn ensure_dirs(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root).map_err(|source| ConfigError::Io {
            path: self.root.clone(),
            source,
        })?;
        let logs = self.logs_dir();
        std::fs::create_dir_all(&logs).map_err(|source| ConfigError::Io { path: logs, source })?;
        Ok(())
    }
}
