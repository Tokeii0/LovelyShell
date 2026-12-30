//! Persistence stores and debounced `config.toml` hot-reload watcher.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use chrono::Utc;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use uuid::Uuid;

use crate::error::{ConfigError, Result};
use crate::model::{AppConfig, HistoryEntry, SessionState, SnippetEntry, SshHostEntry};
use crate::paths::AppPaths;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Callback invoked from background watcher threads to wake up the CPUI event loop.
pub type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// Hot-reload notification emitted by [`ConfigManager`].
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum ConfigEvent {
    Reloaded(AppConfig),
    Error(String),
}

/// Atomically write `content` to `path` via a sibling `.tmp` file + rename.
pub fn write_atomic(path: &Path, content: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.{}.{seq}.tmp", std::process::id());
    let tmp_path = path.with_file_name(tmp_name);

    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp_path).map_err(|source| ConfigError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        file.write_all(content).map_err(|source| ConfigError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        file.sync_all().map_err(|source| ConfigError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    }

    // Retry briefly on Windows in case a file indexer or editor briefly holds a handle.
    let mut last_err = None;
    for attempt in 0..5 {
        match std::fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(15 * (attempt + 1)));
                }
            }
        }
    }

    let _ = std::fs::remove_file(&tmp_path);
    Err(ConfigError::Io {
        path: path.to_path_buf(),
        source: last_err.expect("rename attempted at least once"),
    })
}

/// Manages `config.toml` loading, atomic saving, and debounced external hot-reload.
pub struct ConfigManager {
    paths: AppPaths,
    config: AppConfig,
    last_self_write: Arc<Mutex<Option<Instant>>>,
    last_saved_toml: Arc<Mutex<Option<String>>>,
    _watcher: Option<RecommendedWatcher>,
    _stop_tx: Option<mpsc::Sender<()>>,
}

impl std::fmt::Debug for ConfigManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigManager")
            .field("paths", &self.paths)
            .field("watching", &self._watcher.is_some())
            .finish()
    }
}

impl ConfigManager {
    /// Load `config.toml` from `paths`, or create a fresh default file if absent.
    pub fn load_or_init(paths: AppPaths) -> Result<Self> {
        paths.ensure_dirs()?;
        let config_path = paths.config_file();

        let (config, initial_raw, needs_write) = if config_path.exists() {
            let raw = std::fs::read_to_string(&config_path).map_err(|source| ConfigError::Io {
                path: config_path.clone(),
                source,
            })?;
            let mut parsed =
                toml::from_str::<AppConfig>(&raw).map_err(|source| ConfigError::TomlDeserialize {
                    path: config_path.clone(),
                    source,
                })?;
            parsed.sanitize();
            (parsed, Some(normalize_newlines(&raw)), false)
        } else {
            let mut default_cfg = AppConfig::default();
            default_cfg.sanitize();
            (default_cfg, None, true)
        };

        let mut mgr = Self {
            paths,
            config,
            last_self_write: Arc::new(Mutex::new(None)),
            last_saved_toml: Arc::new(Mutex::new(initial_raw)),
            _watcher: None,
            _stop_tx: None,
        };

        if needs_write {
            mgr.save()?;
        }

        Ok(mgr)
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn config_mut(&mut self) -> &mut AppConfig {
        &mut self.config
    }

    /// Sanitize and atomically persist `config.toml`, suppressing the corresponding watcher echo.
    pub fn save(&mut self) -> Result<()> {
        self.config.sanitize();
        let serialized = toml::to_string_pretty(&self.config)?;
        let normalized = normalize_newlines(&serialized);
        if let Ok(mut guard) = self.last_saved_toml.lock() {
            *guard = Some(normalized);
        }
        if let Ok(mut guard) = self.last_self_write.lock() {
            *guard = Some(Instant::now());
        }
        write_atomic(&self.paths.config_file(), serialized.as_bytes())?;
        if let Ok(mut guard) = self.last_self_write.lock() {
            *guard = Some(Instant::now());
        }
        Ok(())
    }

    /// Mutate configuration via closure and immediately save atomically.
    pub fn update_and_save<F>(&mut self, update: F) -> Result<()>
    where
        F: FnOnce(&mut AppConfig),
    {
        update(&mut self.config);
        self.save()
    }

    /// Reload `config.toml` directly from disk and update in-memory state.
    pub fn reload_from_disk(&mut self) -> Result<AppConfig> {
        let mut parsed = read_config_toml(&self.paths.config_file())?;
        parsed.sanitize();
        self.config = parsed.clone();
        Ok(parsed)
    }

    /// Replace in-memory config with an already-reloaded copy (e.g. from [`ConfigEvent::Reloaded`]).
    pub fn apply_reloaded(&mut self, mut config: AppConfig) {
        config.sanitize();
        self.config = config;
    }

    /// Start watching `config.toml` for external edits with debounce and self-write suppression.
    ///
    /// Watches the parent configuration directory so atomic rename saves by external editors
    /// (VS Code, Notepad++, etc.) are reliably observed on Windows.
    pub fn start_watching(
        &mut self,
        wakeup: Option<WakeupCallback>,
    ) -> Result<mpsc::Receiver<ConfigEvent>> {
        self.paths.ensure_dirs()?;

        let (event_tx, event_rx) = mpsc::channel::<ConfigEvent>();
        let (raw_tx, raw_rx) = mpsc::channel::<()>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let config_path = self.paths.config_file();
        let expected_name = config_path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| "config.toml".to_string());

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                let interesting_kind = matches!(
                    event.kind,
                    EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any
                );
                if !interesting_kind {
                    return;
                }
                let touches_config = event.paths.iter().any(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_ascii_lowercase() == expected_name)
                        .unwrap_or(false)
                });
                if touches_config {
                    let _ = raw_tx.send(());
                }
            }
        })?;

        watcher.watch(self.paths.root(), RecursiveMode::NonRecursive)?;

        let last_self_write = Arc::clone(&self.last_self_write);
        let last_saved_toml = Arc::clone(&self.last_saved_toml);
        let watched_config_path = config_path.clone();

        std::thread::Builder::new()
            .name("lovely-config-watcher".into())
            .spawn(move || {
                const DEBOUNCE: Duration = Duration::from_millis(140);
                const SELF_WRITE_SUPPRESS: Duration = Duration::from_millis(450);

                loop {
                    if stop_rx.try_recv().is_ok() {
                        break;
                    }
                    match raw_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(()) => {
                            // Drain burst of filesystem events during debounce window.
                            let deadline = Instant::now() + DEBOUNCE;
                            while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                                match raw_rx.recv_timeout(rem) {
                                    Ok(()) => continue,
                                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                                }
                            }

                            if stop_rx.try_recv().is_ok() {
                                break;
                            }

                            // Read current file contents once to check content equality against
                            // the last saved TOML (handles late NTFS notify delivery cleanly).
                            let raw = match std::fs::read_to_string(&watched_config_path) {
                                Ok(text) => text,
                                Err(source) => {
                                    let within_self_window = last_self_write
                                        .lock()
                                        .ok()
                                        .and_then(|g| *g)
                                        .is_some_and(|ts| ts.elapsed() < SELF_WRITE_SUPPRESS);
                                    if within_self_window {
                                        continue;
                                    }
                                    let err = ConfigError::Io {
                                        path: watched_config_path.clone(),
                                        source,
                                    };
                                    if event_tx.send(ConfigEvent::Error(err.to_string())).is_err() {
                                        break;
                                    }
                                    if let Some(ref cb) = wakeup {
                                        cb();
                                    }
                                    continue;
                                }
                            };

                            let normalized = normalize_newlines(&raw);
                            let same_as_last_saved = last_saved_toml
                                .lock()
                                .ok()
                                .is_some_and(|g| g.as_deref() == Some(normalized.as_str()));
                            if same_as_last_saved {
                                continue;
                            }

                            let msg = match toml::from_str::<AppConfig>(&raw) {
                                Ok(mut cfg) => {
                                    cfg.sanitize();
                                    if let Ok(mut guard) = last_saved_toml.lock() {
                                        *guard = Some(normalized);
                                    }
                                    ConfigEvent::Reloaded(cfg)
                                }
                                Err(source) => {
                                    if let Ok(mut guard) = last_saved_toml.lock() {
                                        *guard = None;
                                    }
                                    let err = ConfigError::TomlDeserialize {
                                        path: watched_config_path.clone(),
                                        source,
                                    };
                                    ConfigEvent::Error(err.to_string())
                                }
                            };

                            if event_tx.send(msg).is_err() {
                                break;
                            }
                            if let Some(ref cb) = wakeup {
                                cb();
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|source| ConfigError::Io {
                path: config_path,
                source,
            })?;

        self._watcher = Some(watcher);
        self._stop_tx = Some(stop_tx);
        Ok(event_rx)
    }
}

impl Drop for ConfigManager {
    fn drop(&mut self) {
        if let Some(tx) = self._stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn normalize_newlines(input: &str) -> String {
    input.replace("\r\n", "\n")
}

fn read_config_toml(path: &Path) -> Result<AppConfig> {
    let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str::<AppConfig>(&raw).map_err(|source| ConfigError::TomlDeserialize {
        path: path.to_path_buf(),
        source,
    })
}

/// Persistence helper for workspace/tab/split `session.json`.
pub struct SessionStore;

impl SessionStore {
    pub fn load(paths: &AppPaths) -> Result<Option<SessionState>> {
        let path = paths.session_file();
        if !path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&path).map_err(|source| ConfigError::Io { path, source })?;
        let state = serde_json::from_str::<SessionState>(&raw)?;
        Ok(Some(state))
    }

    pub fn save(paths: &AppPaths, state: &SessionState) -> Result<()> {
        let mut snapshot = state.clone();
        snapshot.saved_at = Utc::now();
        let data = serde_json::to_vec_pretty(&snapshot)?;
        write_atomic(&paths.session_file(), &data)
    }

    pub fn clear(paths: &AppPaths) -> Result<()> {
        let path = paths.session_file();
        if path.exists() {
            std::fs::remove_file(&path).map_err(|source| ConfigError::Io { path, source })?;
        }
        Ok(())
    }
}

/// Cross-session command history store with deduplication, size cap, and fuzzy search.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    path: PathBuf,
    entries: Vec<HistoryEntry>,
    max_entries: usize,
}

impl HistoryStore {
    pub const DEFAULT_MAX_ENTRIES: usize = 5_000;

    pub fn load(paths: &AppPaths) -> Result<Self> {
        Self::load_with_cap(paths, Self::DEFAULT_MAX_ENTRIES)
    }

    pub fn load_with_cap(paths: &AppPaths, max_entries: usize) -> Result<Self> {
        let path = paths.history_file();
        let entries = if path.exists() {
            let raw = std::fs::read_to_string(&path).map_err(|source| ConfigError::Io {
                path: path.clone(),
                source,
            })?;
            serde_json::from_str::<Vec<HistoryEntry>>(&raw).unwrap_or_default()
        } else {
            Vec::new()
        };

        let mut store = Self {
            path,
            entries,
            max_entries: max_entries.max(10),
        };
        store.entries.truncate(store.max_entries);
        Ok(store)
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// Record a command execution, deduplicating by exact command text and keeping newest first.
    pub fn record(
        &mut self,
        command: impl Into<String>,
        cwd: Option<String>,
        shell: impl Into<String>,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
    ) -> Option<&HistoryEntry> {
        let trimmed = command.into().trim().to_string();
        if trimmed.is_empty() {
            return None;
        }
        let shell = shell.into();
        let now = Utc::now();

        if let Some(pos) = self.entries.iter().position(|e| e.command == trimmed) {
            let mut existing = self.entries.remove(pos);
            existing.cwd = cwd.or(existing.cwd);
            if !shell.is_empty() {
                existing.shell = shell;
            }
            existing.exit_code = exit_code;
            existing.duration_ms = duration_ms;
            existing.timestamp = now;
            existing.run_count = existing.run_count.saturating_add(1);
            self.entries.insert(0, existing);
        } else {
            let entry = HistoryEntry {
                id: Uuid::new_v4(),
                command: trimmed,
                cwd,
                shell,
                exit_code,
                duration_ms,
                timestamp: now,
                run_count: 1,
            };
            self.entries.insert(0, entry);
            if self.entries.len() > self.max_entries {
                self.entries.truncate(self.max_entries);
            }
        }

        self.entries.first()
    }

    /// Fuzzy-search history entries by command text or CWD, returning up to `limit` hits.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&HistoryEntry> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.entries.iter().take(limit).collect();
        }

        let mut scored: Vec<(i32, usize, &HistoryEntry)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                let cmd_lower = entry.command.to_ascii_lowercase();
                let mut score = fuzzy_score(&cmd_lower, &needle);
                if score.is_none()
                    && let Some(ref cwd) = entry.cwd
                {
                    score = fuzzy_score(&cwd.to_ascii_lowercase(), &needle).map(|s| s - 40);
                }
                score.map(|s| (s + (entry.run_count.min(20) as i32), idx, entry))
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().take(limit).map(|(_, _, e)| e).collect()
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn save(&self) -> Result<()> {
        let data = serde_json::to_vec_pretty(&self.entries)?;
        write_atomic(&self.path, &data)
    }
}

/// Persistent store for user command snippets.
#[derive(Debug, Clone)]
pub struct SnippetStore {
    path: PathBuf,
    entries: Vec<SnippetEntry>,
}

impl SnippetStore {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        let path = paths.snippets_file();
        let entries = if path.exists() {
            let raw = std::fs::read_to_string(&path).map_err(|source| ConfigError::Io {
                path: path.clone(),
                source,
            })?;
            serde_json::from_str::<Vec<SnippetEntry>>(&raw).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(Self { path, entries })
    }

    pub fn entries(&self) -> &[SnippetEntry] {
        &self.entries
    }

    pub fn add(&mut self, mut entry: SnippetEntry) {
        let now = Utc::now();
        entry.created_at = now;
        entry.updated_at = now;
        self.entries.push(entry);
    }

    pub fn update(&mut self, mut entry: SnippetEntry) -> bool {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.id == entry.id) {
            entry.created_at = existing.created_at;
            entry.updated_at = Utc::now();
            *existing = entry;
            true
        } else {
            false
        }
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    /// Return sorted unique tags across all snippets.
    pub fn all_tags(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for entry in &self.entries {
            for tag in &entry.tags {
                let t = tag.trim();
                if !t.is_empty() {
                    set.insert(t.to_string());
                }
            }
        }
        set.into_iter().collect()
    }

    /// Filter snippets by optional tag and fuzzy query over name, command, folder, and tags.
    pub fn search(&self, query: &str, tag: Option<&str>) -> Vec<&SnippetEntry> {
        let needle = query.trim().to_ascii_lowercase();
        let tag_filter = tag.map(|t| t.trim().to_ascii_lowercase());

        let mut scored: Vec<(i32, usize, &SnippetEntry)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| match tag_filter.as_deref() {
                Some(t) if !t.is_empty() => e.tags.iter().any(|et| et.to_ascii_lowercase() == t),
                _ => true,
            })
            .filter_map(|(idx, entry)| {
                if needle.is_empty() {
                    return Some((0, idx, entry));
                }
                let best = fuzzy_score(&entry.name.to_ascii_lowercase(), &needle)
                    .map(|s| s + 20)
                    .or_else(|| fuzzy_score(&entry.command.to_ascii_lowercase(), &needle))
                    .or_else(|| {
                        entry
                            .folder
                            .as_deref()
                            .and_then(|f| fuzzy_score(&f.to_ascii_lowercase(), &needle))
                    })
                    .or_else(|| {
                        entry.tags.iter().find_map(|t| {
                            fuzzy_score(&t.to_ascii_lowercase(), &needle)
                        })
                    });
                best.map(|s| (s, idx, entry))
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, _, e)| e).collect()
    }

    pub fn save(&self) -> Result<()> {
        let data = serde_json::to_vec_pretty(&self.entries)?;
        write_atomic(&self.path, &data)
    }
}

/// Persistent store for custom SSH hosts, with merging against discovered `~/.ssh/config` hosts.
#[derive(Debug, Clone)]
pub struct SshStore {
    path: PathBuf,
    custom_hosts: Vec<SshHostEntry>,
}

impl SshStore {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        let path = paths.ssh_hosts_file();
        let custom_hosts = if path.exists() {
            let raw = std::fs::read_to_string(&path).map_err(|source| ConfigError::Io {
                path: path.clone(),
                source,
            })?;
            serde_json::from_str::<Vec<SshHostEntry>>(&raw).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(Self { path, custom_hosts })
    }

    pub fn custom_hosts(&self) -> &[SshHostEntry] {
        &self.custom_hosts
    }

    pub fn upsert(&mut self, mut entry: SshHostEntry) {
        entry.from_ssh_config = false;
        if entry.id.trim().is_empty() {
            entry.id = Uuid::new_v4().to_string();
        }
        if let Some(existing) = self.custom_hosts.iter_mut().find(|h| h.id == entry.id) {
            *existing = entry;
        } else {
            self.custom_hosts.push(entry);
        }
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.custom_hosts.len();
        self.custom_hosts.retain(|h| h.id != id);
        self.custom_hosts.len() != before
    }

    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        if let Some(host) = self.custom_hosts.iter_mut().find(|h| h.id == id) {
            host.favorite = !host.favorite;
            true
        } else {
            false
        }
    }

    /// Merge custom hosts with discovered `~/.ssh/config` hosts.
    ///
    /// Custom hosts take precedence on matching alias (case-insensitive).
    /// Results are ordered with favorites first, then alphabetically by alias.
    pub fn merged_with_discovered(&self, discovered: &[SshHostEntry]) -> Vec<SshHostEntry> {
        let mut merged: Vec<SshHostEntry> = self.custom_hosts.clone();
        for host in discovered {
            let exists = merged
                .iter()
                .any(|existing| existing.alias.eq_ignore_ascii_case(&host.alias));
            if !exists {
                merged.push(host.clone());
            }
        }
        merged.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| a.alias.to_ascii_lowercase().cmp(&b.alias.to_ascii_lowercase()))
        });
        merged
    }

    pub fn save(&self) -> Result<()> {
        let data = serde_json::to_vec_pretty(&self.custom_hosts)?;
        write_atomic(&self.path, &data)
    }
}

/// Simple, fast fuzzy/substring matcher returning a relevance score (higher is better).
fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    if haystack == needle {
        return Some(300);
    }
    if haystack.starts_with(needle) {
        return Some(240 - (haystack.len().min(60) as i32));
    }
    if let Some(pos) = haystack.find(needle) {
        return Some(180 - (pos.min(80) as i32));
    }

    // Subsequence match across Unicode scalar values.
    let mut h_iter = haystack.chars().enumerate();
    let mut first_pos: Option<usize> = None;
    let mut last_pos: usize = 0;
    let mut consecutive = 0i32;

    for nc in needle.chars() {
        let mut matched = None;
        for (idx, hc) in h_iter.by_ref() {
            if hc == nc {
                matched = Some(idx);
                break;
            }
        }
        let pos = matched?;
        if first_pos.is_none() {
            first_pos = Some(pos);
        } else if pos == last_pos + 1 {
            consecutive += 1;
        }
        last_pos = pos;
    }

    let span = (last_pos - first_pos.unwrap_or(0)) as i32;
    Some(100 + consecutive * 6 - span.min(90))
}
