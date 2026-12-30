//! Non-blocking background Git repository status monitor (`CREATE_NO_WINDOW`).

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use parking_lot::RwLock;

use crate::split::PaneId;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Parsed Git repository branch & working-tree state for status bar display.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatusInfo {
    pub branch: String,
    pub dirty: bool,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub ahead: usize,
    pub behind: usize,
}

impl GitStatusInfo {
    /// Compact status-bar badge text (e.g. `"main"`, `"main *"`, `"main * ↑2 ↓1"`).
    pub fn badge(&self) -> String {
        let mut s = self.branch.clone();
        if self.dirty {
            s.push_str(" *");
        }
        if self.ahead > 0 {
            s.push_str(&format!(" ↑{}", self.ahead));
        }
        if self.behind > 0 {
            s.push_str(&format!(" ↓{}", self.behind));
        }
        s
    }
}

/// Parse `git status --porcelain=v2 --branch` stdout into [`GitStatusInfo`].
pub fn parse_porcelain_v2(output: &str) -> Option<GitStatusInfo> {
    let mut info = GitStatusInfo::default();
    let mut oid_short: Option<String> = None;

    for line in output.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            info.branch = head.trim().to_string();
        } else if let Some(oid) = line.strip_prefix("# branch.oid ") {
            let trimmed = oid.trim();
            if trimmed != "(initial)" && trimmed.len() >= 7 {
                oid_short = Some(trimmed.chars().take(7).collect());
            }
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for token in ab.split_whitespace() {
                if let Some(n) = token.strip_prefix('+') {
                    info.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = token.strip_prefix('-') {
                    info.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            // `1 XY ...` / `2 XY ...` / `u XY ...`
            if let Some(xy) = line.split_whitespace().nth(1) {
                let bytes = xy.as_bytes();
                if bytes.len() >= 2 {
                    if bytes[0] != b'.' {
                        info.staged += 1;
                    }
                    if bytes[1] != b'.' {
                        info.unstaged += 1;
                    }
                }
            }
        } else if line.starts_with("? ") {
            info.untracked += 1;
        }
    }

    if info.branch.is_empty() {
        return None;
    }
    if info.branch == "(detached)"
        && let Some(short) = oid_short
    {
        info.branch = format!("@{short}");
    }
    info.dirty = info.staged > 0 || info.unstaged > 0 || info.untracked > 0;
    Some(info)
}

/// Synchronously query Git status in `cwd` using `CREATE_NO_WINDOW` (never flashes console).
pub fn query_git_status(cwd: &Path) -> Option<GitStatusInfo> {
    if !cwd.is_dir() {
        return None;
    }
    let mut cmd = Command::new("git");
    cmd.args([
        "--no-optional-locks",
        "status",
        "--porcelain=v2",
        "--branch",
    ])
    .current_dir(cwd)
    .stdin(std::process::Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_porcelain_v2(&text)
}

enum MonitorMsg {
    Refresh { pane_id: PaneId, cwd: String },
    Remove(PaneId),
    Shutdown,
}

/// Background worker that resolves Git status per pane without ever blocking the UI thread.
pub struct GitStatusMonitor {
    tx: mpsc::Sender<MonitorMsg>,
    cache: Arc<RwLock<HashMap<PaneId, Option<GitStatusInfo>>>>,
    worker: Option<JoinHandle<()>>,
}

impl GitStatusMonitor {
    pub fn new(on_update: Option<Arc<dyn Fn(PaneId) + Send + Sync>>) -> Self {
        let (tx, rx) = mpsc::channel::<MonitorMsg>();
        let cache = Arc::new(RwLock::new(HashMap::new()));
        let cache_bg = Arc::clone(&cache);

        let worker = thread::Builder::new()
            .name("lovely-git-monitor".to_string())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    // Coalesce burst requests for the same pane.
                    let mut pending: HashMap<PaneId, Option<String>> = HashMap::new();
                    let mut shutdown = false;

                    let mut push_msg = |msg: MonitorMsg| match msg {
                        MonitorMsg::Refresh { pane_id, cwd } => {
                            pending.insert(pane_id, Some(cwd));
                        }
                        MonitorMsg::Remove(pane_id) => {
                            pending.insert(pane_id, None);
                        }
                        MonitorMsg::Shutdown => {
                            shutdown = true;
                        }
                    };

                    push_msg(first);
                    while let Ok(more) = rx.try_recv() {
                        push_msg(more);
                    }

                    for (pane_id, cwd_opt) in pending {
                        match cwd_opt {
                            None => {
                                cache_bg.write().remove(&pane_id);
                            }
                            Some(cwd) => {
                                let status = query_git_status(Path::new(&cwd));
                                let changed = {
                                    let mut guard = cache_bg.write();
                                    let prev = guard.get(&pane_id).cloned().flatten();
                                    let diff = prev != status;
                                    guard.insert(pane_id, status);
                                    diff
                                };
                                if changed
                                    && let Some(ref cb) = on_update
                                {
                                    cb(pane_id);
                                }
                            }
                        }
                    }

                    if shutdown {
                        break;
                    }
                }
            })
            .ok();

        Self { tx, cache, worker }
    }

    /// Queue an asynchronous Git status refresh for `pane_id` in `cwd`.
    pub fn request_refresh(&self, pane_id: PaneId, cwd: impl Into<String>) {
        let _ = self.tx.send(MonitorMsg::Refresh {
            pane_id,
            cwd: cwd.into(),
        });
    }

    /// Remove cached status when a pane closes.
    pub fn remove_pane(&self, pane_id: PaneId) {
        let _ = self.tx.send(MonitorMsg::Remove(pane_id));
    }

    /// Read the most recently resolved Git status for `pane_id`.
    pub fn get(&self, pane_id: PaneId) -> Option<GitStatusInfo> {
        self.cache.read().get(&pane_id).cloned().flatten()
    }
}

impl Drop for GitStatusMonitor {
    fn drop(&mut self) {
        let _ = self.tx.send(MonitorMsg::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
