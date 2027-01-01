//! Live Windows ConPTY + headless `TerminalSession` engine.
//!
//! Combines `alacritty_terminal 0.26.0`, `vte 0.15.0`, `portable-pty 0.9.0`,
//! streaming OSC 133/7/633 interception, search, log highlighting, and deadlock-free
//! Windows ConPTY teardown.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as AlacrittyEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{
    Config as AlacrittyConfig, Osc52, TermMode, point_to_viewport, viewport_to_point,
};
use alacritty_terminal::vte::ansi::{
    CursorShape as VteCursorShape, CursorStyle as VteCursorStyle, NamedColor,
    Processor as VteProcessor, Rgb as VteRgb,
};
use anyhow::Context;
use lovely_config::{
    CursorStyle as ConfigCursorStyle, LogHighlightRule, PromptConfig, ShellProfile, ThemePalette,
    theme_mist_dusk,
};
use parking_lot::{Condvar, Mutex, RwLock};
#[cfg(not(windows))]
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::highlight::LogHighlighter;
use crate::input::{encode_focus, encode_paste};
use crate::osc::{CommandRecord, CommandTracker, CommandTrackerUpdate, OscInterceptor, OscSegment};
use crate::search::{SearchMatch, SearchState};
use crate::shell_integration::{LaunchSpec, prepare_launch, prepare_launch_with_prompt};
use crate::snapshot::{
    CellStyleFlags, CursorKind, CursorSnapshot, GutterCommandMark, GutterCommandStatus, RenderCell,
    TermColor, TermModeFlags, TerminalSnapshot,
};
use crate::split::PaneId;

/// Minimum allowed terminal dimensions (alacritty_terminal panics below 2 cols / 1 row).
const MIN_COLS: usize = 2;
const MIN_ROWS: usize = 1;

/// Maximum bytes coalesced into a single VTE advance / revision bump during high-frequency bursts.
const PTY_COALESCE_MAX_BYTES: usize = 64 * 1024;
/// Maximum micro-window waited for follow-up chunks during active large bursts.
const PTY_COALESCE_MAX_WINDOW: Duration = Duration::from_millis(2);
/// Chunk size above which PTY output is treated as a burst frame rather than an interactive echo.
const PTY_BURST_THRESHOLD: usize = 4096;
/// Individual blocking `Read::read` chunk size (reduces splitting on multi-kilobyte TUI frames).
const PTY_READ_CHUNK_BYTES: usize = 16 * 1024;

/// Default dimensions used when an externally handed-off ConPTY omits initial rows/cols (`0`).
#[cfg(windows)]
const DEFAULT_HANDOFF_COLS: u16 = 120;
#[cfg(windows)]
const DEFAULT_HANDOFF_ROWS: u16 = 30;

/// ConPTY signal pipe opcode: show (`1`) or hide (`0`) the hosted pseudo-console window.
/// Wire layout: `[1u16, show_u16]` (4 bytes little-endian).
pub const PTY_SIGNAL_SHOWHIDE_WINDOW: u16 = 1;

/// ConPTY signal pipe opcode: resize the hosted pseudo-console viewport.
/// Wire layout: `[8u16, cols_u16, rows_u16]` (6 bytes little-endian).
pub const PTY_SIGNAL_RESIZE_WINDOW: u16 = 8;

/// Encode a 4-byte little-endian `PTY_SIGNAL_SHOWHIDE_WINDOW` packet (`[1u16, show]`).
#[inline]
pub fn encode_pty_signal_showhide(show: bool) -> [u8; 4] {
    let mut buf = [0u8; 4];
    buf[0..2].copy_from_slice(&PTY_SIGNAL_SHOWHIDE_WINDOW.to_le_bytes());
    buf[2..4].copy_from_slice(&u16::from(show).to_le_bytes());
    buf
}

/// Encode a 6-byte little-endian `PTY_SIGNAL_RESIZE_WINDOW` packet (`[8u16, cols, rows]`).
#[inline]
pub fn encode_pty_signal_resize(cols: u16, rows: u16) -> [u8; 6] {
    let mut buf = [0u8; 6];
    buf[0..2].copy_from_slice(&PTY_SIGNAL_RESIZE_WINDOW.to_le_bytes());
    buf[2..4].copy_from_slice(&cols.to_le_bytes());
    buf[4..6].copy_from_slice(&rows.to_le_bytes());
    buf
}

/// Externally created Windows ConPTY handles handed off via COM `ITerminalHandoff`
/// (Windows 11 Default Terminal delegation).
#[cfg(windows)]
#[derive(Debug)]
pub struct AttachedConPtyHandles {
    /// Write end of the ConPTY stdin pipe (keystrokes / VT replies -> `OpenConsole.exe`).
    pub term_in_write: std::fs::File,
    /// Read end of the ConPTY stdout pipe (`OpenConsole.exe` VT output -> LovelyShell).
    pub term_out_read: std::fs::File,
    /// Write end of the ConPTY signal pipe (`PTY_SIGNAL_SHOWHIDE_WINDOW` / `PTY_SIGNAL_RESIZE_WINDOW`).
    pub signal_write: std::fs::File,
    /// `\Device\ConDrv\Reference` handle; closing it notifies `OpenConsole.exe` to tear down.
    pub reference: std::os::windows::io::OwnedHandle,
    /// Optional `OpenConsole.exe` server process handle.
    pub server_proc: Option<std::os::windows::io::OwnedHandle>,
    /// Optional client console process handle (e.g., `cmd.exe`, `powershell.exe`).
    pub client_proc: Option<std::os::windows::io::OwnedHandle>,
    /// Optional initial window title from `TERMINAL_STARTUP_INFO::pszTitle`.
    pub title: Option<String>,
    /// Initial terminal width in columns (`0` defaults to `120`).
    pub initial_cols: u16,
    /// Initial terminal height in rows (`0` defaults to `30`).
    pub initial_rows: u16,
}

/// Events pushed to the UI wakeup callback from the background PTY thread (never under lock).
#[derive(Debug, Clone)]
pub enum TermWakeupEvent {
    Output(PaneId),
    TitleChanged(PaneId, Option<String>),
    CwdChanged(PaneId, String),
    CommandStarted {
        pane_id: PaneId,
        command_id: u64,
        command: String,
    },
    CommandFinished {
        pane_id: PaneId,
        record: CommandRecord,
    },
    ClipboardStore(PaneId, String),
    Bell(PaneId),
    Exited {
        pane_id: PaneId,
        exit_code: Option<u32>,
    },
}

/// Callback invoked whenever a [`TerminalSession`] produces new visual or semantic state.
pub type TermWakeupCallback = Arc<dyn Fn(TermWakeupEvent) + Send + Sync>;

/// Runtime configuration options passed into a [`TerminalSession`].
#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub scrollback_lines: usize,
    pub cursor_style: ConfigCursorStyle,
    pub cursor_blink: bool,
    pub semantic_escape_chars: String,
    pub theme: ThemePalette,
    pub log_highlights: Vec<LogHighlightRule>,
    pub log_highlight_enabled: bool,
    pub cell_pixel_width: u16,
    pub cell_pixel_height: u16,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            cursor_style: ConfigCursorStyle::Bar,
            cursor_blink: true,
            semantic_escape_chars: alacritty_terminal::term::SEMANTIC_ESCAPE_CHARS.to_string(),
            theme: theme_mist_dusk(),
            log_highlights: Vec::new(),
            log_highlight_enabled: true,
            cell_pixel_width: 8,
            cell_pixel_height: 16,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TermDims {
    columns: usize,
    screen_lines: usize,
}

impl TermDims {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            columns: (cols as usize).max(MIN_COLS),
            screen_lines: (rows as usize).max(MIN_ROWS),
        }
    }
}

impl Dimensions for TermDims {
    fn total_lines(&self) -> usize {
        self.screen_lines
    }

    fn screen_lines(&self) -> usize {
        self.screen_lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

enum WriterMsg {
    Bytes(Vec<u8>),
    Shutdown,
}

#[derive(Clone)]
struct SessionSharedMeta {
    theme: Arc<RwLock<ThemePalette>>,
    title: Arc<RwLock<Option<String>>>,
    window_size: Arc<RwLock<WindowSize>>,
    pending_events: Arc<Mutex<Vec<TermWakeupEvent>>>,
}

#[derive(Clone)]
struct SessionEventListener {
    pane_id: PaneId,
    writer_tx: Option<mpsc::Sender<WriterMsg>>,
    headless_written: Option<Arc<Mutex<Vec<u8>>>>,
    meta: SessionSharedMeta,
}

impl SessionEventListener {
    fn reply_to_pty(&self, bytes: Vec<u8>) {
        if let Some(ref tx) = self.writer_tx {
            let _ = tx.send(WriterMsg::Bytes(bytes));
        } else if let Some(ref buf) = self.headless_written {
            buf.lock().extend_from_slice(&bytes);
        }
    }
}

impl EventListener for SessionEventListener {
    fn send_event(&self, event: AlacrittyEvent) {
        match event {
            AlacrittyEvent::PtyWrite(text) => {
                // Mandatory on Windows ConPTY (`PSUEDOCONSOLE_INHERIT_CURSOR` emits `\x1b[6n`,
                // Kitty keyboard protocol emits `\x1b[?{flags}u`).
                self.reply_to_pty(text.into_bytes());
            }
            AlacrittyEvent::ColorRequest(index, formatter) => {
                let theme = self.meta.theme.read();
                let rgb = resolve_theme_color_index(&theme, index);
                let reply = formatter(VteRgb {
                    r: rgb.r,
                    g: rgb.g,
                    b: rgb.b,
                });
                self.reply_to_pty(reply.into_bytes());
            }
            AlacrittyEvent::TextAreaSizeRequest(formatter) => {
                let ws = *self.meta.window_size.read();
                let reply = formatter(ws);
                self.reply_to_pty(reply.into_bytes());
            }
            AlacrittyEvent::Title(title) => {
                *self.meta.title.write() = Some(title.clone());
                self.meta
                    .pending_events
                    .lock()
                    .push(TermWakeupEvent::TitleChanged(self.pane_id, Some(title)));
            }
            AlacrittyEvent::ResetTitle => {
                *self.meta.title.write() = None;
                self.meta
                    .pending_events
                    .lock()
                    .push(TermWakeupEvent::TitleChanged(self.pane_id, None));
            }
            AlacrittyEvent::ClipboardStore(_, text) => {
                self.meta
                    .pending_events
                    .lock()
                    .push(TermWakeupEvent::ClipboardStore(self.pane_id, text));
            }
            AlacrittyEvent::Bell => {
                self.meta
                    .pending_events
                    .lock()
                    .push(TermWakeupEvent::Bell(self.pane_id));
            }
            _ => {}
        }
    }
}

struct SessionInner {
    term: Term<SessionEventListener>,
    processor: VteProcessor,
    osc: OscInterceptor,
    tracker: CommandTracker,
    search: SearchState,
    highlighter: LogHighlighter,
    log_highlight_enabled: bool,
    highlight_line_buf: String,
    highlight_col_map: Vec<usize>,
}

struct WriterShutdownSignal {
    shutdown: AtomicBool,
    closed: Mutex<bool>,
    cvar: Condvar,
}

impl WriterShutdownSignal {
    fn new() -> Self {
        Self {
            shutdown: AtomicBool::new(false),
            closed: Mutex::new(false),
            cvar: Condvar::new(),
        }
    }

    fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
    }

    fn mark_closed(&self) {
        *self.closed.lock() = true;
        self.cvar.notify_all();
    }

    fn wait_closed_timeout(&self, timeout: Duration) {
        let mut closed = self.closed.lock();
        if !*closed {
            let _ = self.cvar.wait_for(&mut closed, timeout);
        }
    }
}

enum LivePtyBackend {
    #[cfg(not(windows))]
    PortablePty {
        master: Option<Box<dyn MasterPty + Send>>,
        killer: Box<dyn ChildKiller + Send + Sync>,
    },
    #[cfg(windows)]
    NativeConPty {
        conpty: Option<crate::win_pty::OwnedHpcon>,
        child_proc: Option<Arc<std::os::windows::io::OwnedHandle>>,
    },
    #[cfg(windows)]
    LegacyPipe {
        child_proc: Option<Arc<std::os::windows::io::OwnedHandle>>,
    },
    #[cfg(windows)]
    AttachedConPty {
        signal_write: Option<std::fs::File>,
        reference: Option<std::os::windows::io::OwnedHandle>,
        server_proc: Option<Arc<std::os::windows::io::OwnedHandle>>,
        client_proc: Option<Arc<std::os::windows::io::OwnedHandle>>,
    },
}

impl LivePtyBackend {
    fn resize(&mut self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        #[cfg(windows)]
        let _ = (cell_width, cell_height);
        match self {
            #[cfg(not(windows))]
            Self::PortablePty { master, .. } => {
                if let Some(master) = master {
                    let _ = master.resize(PtySize {
                        rows,
                        cols,
                        pixel_width: cell_width,
                        pixel_height: cell_height,
                    });
                }
            }
            #[cfg(windows)]
            Self::NativeConPty { conpty, .. } => {
                if let Some(hpc) = conpty
                    && let Err(err) = hpc.resize(cols, rows)
                {
                    tracing::debug!(error = %err, cols, rows, "failed to resize native ConPTY");
                }
            }
            #[cfg(windows)]
            Self::LegacyPipe { .. } => {
                // Anonymous pipes have no pseudo-console viewport; `Term` grid already resized.
            }
            #[cfg(windows)]
            Self::AttachedConPty { signal_write, .. } => {
                if let Some(signal) = signal_write
                    && let Err(err) = write_pty_signal_resize(signal, cols, rows)
                {
                    tracing::debug!(
                        error = %err,
                        cols,
                        rows,
                        "failed to send ConPTY resize signal"
                    );
                }
            }
        }
    }
}

enum PtyExitMonitor {
    #[cfg(not(windows))]
    PortablePty(Box<dyn portable_pty::Child + Send + Sync>),
    #[cfg(windows)]
    ProcessHandle(Arc<std::os::windows::io::OwnedHandle>),
    #[cfg(windows)]
    AttachedConPty {
        server_proc: Option<Arc<std::os::windows::io::OwnedHandle>>,
        client_proc: Option<Arc<std::os::windows::io::OwnedHandle>>,
    },
}

impl PtyExitMonitor {
    fn collect_exit_code(&mut self) -> Option<u32> {
        match self {
            #[cfg(not(windows))]
            Self::PortablePty(child) => child
                .try_wait()
                .ok()
                .flatten()
                .or_else(|| child.wait().ok())
                .map(|st| st.exit_code()),
            #[cfg(windows)]
            Self::ProcessHandle(proc_handle) => {
                poll_process_exit_code(proc_handle)
                    .or_else(|| wait_process_exit_code(proc_handle, 250))
            }
            #[cfg(windows)]
            Self::AttachedConPty {
                server_proc,
                client_proc,
            } => {
                if let Some(client) = client_proc.as_ref() {
                    if let Some(code) = poll_process_exit_code(client) {
                        return Some(code);
                    }
                    if let Some(code) = wait_process_exit_code(client, 150) {
                        return Some(code);
                    }
                }
                if let Some(server) = server_proc.as_ref()
                    && let Some(code) = poll_process_exit_code(server)
                {
                    return Some(code);
                }
                None
            }
        }
    }
}

struct LivePty {
    backend: LivePtyBackend,
    writer_tx: Option<mpsc::Sender<WriterMsg>>,
    writer_signal: Arc<WriterShutdownSignal>,
    reader_join: Option<JoinHandle<()>>,
    writer_join: Option<JoinHandle<()>>,
}

/// Complete terminal session handle (supports live Windows ConPTY, Win10 < 1809 legacy pipe
/// fallback, attached Default Terminal ConPTY handoffs, and headless test mode).
pub struct TerminalSession {
    pane_id: PaneId,
    inner: Arc<Mutex<SessionInner>>,
    meta: SessionSharedMeta,
    writer_tx: Option<mpsc::Sender<WriterMsg>>,
    live: Mutex<Option<LivePty>>,
    wakeup_cb: Option<TermWakeupCallback>,
    revision: Arc<AtomicU64>,
    exited: Arc<AtomicBool>,
    exit_code: Arc<Mutex<Option<u32>>>,
    /// True when running via Win10 < 1809 anonymous-pipe fallback (no ConPTY).
    legacy_pipe_fallback: bool,
    /// Captured written bytes when created in headless mode (useful for unit tests).
    headless_written: Arc<Mutex<Vec<u8>>>,
}

impl TerminalSession {
    /// Spawn a live Windows ConPTY shell session for `profile`.
    pub fn spawn(
        profile: &ShellProfile,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        Self::spawn_with_id(PaneId::new(), profile, cols, rows, options, wakeup_cb)
    }

    /// Spawn a live Windows ConPTY shell session for `profile` with explicit prompt config.
    pub fn spawn_with_prompt(
        profile: &ShellProfile,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        prompt: &PromptConfig,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        Self::spawn_with_id_and_prompt(
            PaneId::new(),
            profile,
            cols,
            rows,
            options,
            prompt,
            wakeup_cb,
        )
    }

    /// Spawn a live Windows ConPTY shell session reusing a specific [`PaneId`].
    pub fn spawn_with_id(
        pane_id: PaneId,
        profile: &ShellProfile,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        let launch = prepare_launch(profile);
        Self::spawn_with_launch(pane_id, launch, cols, rows, options, wakeup_cb)
    }

    /// Spawn a live Windows ConPTY shell session reusing a specific [`PaneId`] and syncing
    /// `prompt.env` + initial prompt env vars for `prompt` and `options.theme.is_dark`.
    pub fn spawn_with_id_and_prompt(
        pane_id: PaneId,
        profile: &ShellProfile,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        prompt: &PromptConfig,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        let launch = prepare_launch_with_prompt(profile, prompt, options.theme.is_dark);
        Self::spawn_with_launch(pane_id, launch, cols, rows, options, wakeup_cb)
    }

    /// Attach to an externally delegated Windows ConPTY pipe pair (Windows 11 Default Terminal
    /// `ITerminalHandoff` handoff), allocating a fresh [`PaneId`].
    ///
    /// Parameter style matches [`Self::spawn`]. When `handles.initial_cols` or
    /// `handles.initial_rows` is `0`, falls back to `120 × 30` (clamped to `MIN_COLS` /
    /// `MIN_ROWS`), and immediately emits `PTY_SIGNAL_SHOWHIDE_WINDOW(show=true)` followed by
    /// `PTY_SIGNAL_RESIZE_WINDOW(cols, rows)` on `handles.signal_write`.
    #[cfg(windows)]
    pub fn attach_handoff(
        handles: AttachedConPtyHandles,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        Self::attach_handoff_with_id(PaneId::new(), handles, options, wakeup_cb)
    }

    /// Attach to an externally delegated Windows ConPTY pipe pair reusing a specific [`PaneId`].
    ///
    /// Parameter style matches [`Self::spawn_with_id`]. Immediately writes
    /// `PTY_SIGNAL_SHOWHIDE_WINDOW(show=true)` and `PTY_SIGNAL_RESIZE_WINDOW(cols, rows)` to
    /// `handles.signal_write`, initializes the session title from `handles.title` if non-empty,
    /// and wires `handles.term_in_write` / `handles.term_out_read` into the full VTE / OSC /
    /// search / log-highlight pipeline.
    #[cfg(windows)]
    pub fn attach_handoff_with_id(
        pane_id: PaneId,
        handles: AttachedConPtyHandles,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        let AttachedConPtyHandles {
            term_in_write,
            term_out_read,
            mut signal_write,
            reference,
            server_proc,
            client_proc,
            title,
            initial_cols,
            initial_rows,
        } = handles;

        let cols = if initial_cols == 0 {
            DEFAULT_HANDOFF_COLS
        } else {
            initial_cols
        };
        let rows = if initial_rows == 0 {
            DEFAULT_HANDOFF_ROWS
        } else {
            initial_rows
        };
        let dims = TermDims::new(cols, rows);

        // Immediately inform `OpenConsole.exe` that the hosted terminal is visible and sized.
        write_pty_signal_showhide(&mut signal_write, true)
            .context("failed to send initial PTY_SIGNAL_SHOWHIDE_WINDOW")?;
        write_pty_signal_resize(&mut signal_write, dims.columns as u16, dims.screen_lines as u16)
            .context("failed to send initial PTY_SIGNAL_RESIZE_WINDOW")?;
        let _ = signal_write.flush();

        let initial_title = title.filter(|t| !t.trim().is_empty());
        let server_arc = server_proc.map(Arc::new);
        let client_arc = client_proc.map(Arc::new);

        let backend = LivePtyBackend::AttachedConPty {
            signal_write: Some(signal_write),
            reference: Some(reference),
            server_proc: server_arc.clone(),
            client_proc: client_arc.clone(),
        };
        let exit_monitor = PtyExitMonitor::AttachedConPty {
            server_proc: server_arc,
            client_proc: client_arc,
        };

        Ok(Self::from_live_parts(
            pane_id,
            dims,
            options,
            initial_title,
            None,
            PtyReadSource::PeekablePipe(term_out_read),
            Box::new(term_in_write),
            backend,
            exit_monitor,
            false,
            wakeup_cb,
        ))
    }

    /// Explicitly spawn `profile` using the Windows 10 < 1809 anonymous-pipe fallback backend
    /// (bypassing ConPTY even when available; emits the compatibility banner on row 0).
    #[cfg(windows)]
    pub fn spawn_legacy_pipe(
        profile: &ShellProfile,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        let launch = prepare_launch(profile);
        let dims = TermDims::new(cols, rows);
        let crate::win_pty::SpawnedWinPty::LegacyPipe {
            child_proc,
            term_in_write,
            term_out_read,
        } = crate::win_pty::spawn_legacy_pipe(&launch)?
        else {
            unreachable!("spawn_legacy_pipe always returns LegacyPipe");
        };
        let proc_arc = Arc::new(child_proc);
        Ok(Self::from_live_parts(
            PaneId::new(),
            dims,
            options,
            None,
            launch.cwd,
            PtyReadSource::PeekablePipe(term_out_read),
            Box::new(term_in_write),
            LivePtyBackend::LegacyPipe {
                child_proc: Some(Arc::clone(&proc_arc)),
            },
            PtyExitMonitor::ProcessHandle(proc_arc),
            true,
            wakeup_cb,
        ))
    }

    #[cfg(windows)]
    fn spawn_with_launch(
        pane_id: PaneId,
        launch: LaunchSpec,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        let dims = TermDims::new(cols, rows);
        match crate::win_pty::spawn_win_shell(
            &launch,
            dims.columns as u16,
            dims.screen_lines as u16,
        )? {
            crate::win_pty::SpawnedWinPty::NativeConPty {
                conpty,
                child_proc,
                term_in_write,
                term_out_read,
            } => {
                let proc_arc = Arc::new(child_proc);
                Ok(Self::from_live_parts(
                    pane_id,
                    dims,
                    options,
                    None,
                    launch.cwd,
                    PtyReadSource::PeekablePipe(term_out_read),
                    Box::new(term_in_write),
                    LivePtyBackend::NativeConPty {
                        conpty: Some(conpty),
                        child_proc: Some(Arc::clone(&proc_arc)),
                    },
                    PtyExitMonitor::ProcessHandle(proc_arc),
                    false,
                    wakeup_cb,
                ))
            }
            crate::win_pty::SpawnedWinPty::LegacyPipe {
                child_proc,
                term_in_write,
                term_out_read,
            } => {
                let proc_arc = Arc::new(child_proc);
                Ok(Self::from_live_parts(
                    pane_id,
                    dims,
                    options,
                    None,
                    launch.cwd,
                    PtyReadSource::PeekablePipe(term_out_read),
                    Box::new(term_in_write),
                    LivePtyBackend::LegacyPipe {
                        child_proc: Some(Arc::clone(&proc_arc)),
                    },
                    PtyExitMonitor::ProcessHandle(proc_arc),
                    true,
                    wakeup_cb,
                ))
            }
        }
    }

    #[cfg(not(windows))]
    fn spawn_with_launch(
        pane_id: PaneId,
        launch: LaunchSpec,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        wakeup_cb: TermWakeupCallback,
    ) -> anyhow::Result<Self> {
        let dims = TermDims::new(cols, rows);
        let pty_size = PtySize {
            rows: dims.screen_lines as u16,
            cols: dims.columns as u16,
            pixel_width: options.cell_pixel_width,
            pixel_height: options.cell_pixel_height,
        };

        let pty_system = native_pty_system();
        let pair = pty_system.openpty(pty_size).context("openpty failed")?;

        let mut cmd = CommandBuilder::new(&launch.program);
        cmd.args(&launch.args);
        if let Some(ref cwd) = launch.cwd {
            cmd.cwd(cwd);
        }
        for (k, v) in &launch.env {
            cmd.env(k, v);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("failed to spawn shell `{}`", launch.program))?;
        let killer = child.clone_killer();
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .context("failed to clone PTY reader")?;
        let writer = pair
            .master
            .take_writer()
            .context("failed to take PTY writer")?;

        let backend = LivePtyBackend::PortablePty {
            master: Some(pair.master),
            killer,
        };
        let exit_monitor = PtyExitMonitor::PortablePty(child);

        Ok(Self::from_live_parts(
            pane_id,
            dims,
            options,
            None,
            launch.cwd,
            PtyReadSource::Blocking(reader),
            writer,
            backend,
            exit_monitor,
            false,
            wakeup_cb,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn from_live_parts(
        pane_id: PaneId,
        dims: TermDims,
        options: SessionOptions,
        initial_title: Option<String>,
        initial_cwd: Option<String>,
        reader: PtyReadSource,
        writer: Box<dyn Write + Send>,
        backend: LivePtyBackend,
        exit_monitor: PtyExitMonitor,
        legacy_pipe_fallback: bool,
        wakeup_cb: TermWakeupCallback,
    ) -> Self {
        let (writer_tx, writer_rx) = mpsc::channel::<WriterMsg>();
        let writer_signal = Arc::new(WriterShutdownSignal::new());
        let writer_signal_thread = Arc::clone(&writer_signal);
        let writer_join = thread::Builder::new()
            .name(format!("lovely-pty-writer-{}", &pane_id.0.to_string()[..8]))
            .spawn(move || run_pty_writer(writer, writer_rx, writer_signal_thread))
            .ok();

        let meta = SessionSharedMeta {
            theme: Arc::new(RwLock::new(options.theme.clone())),
            title: Arc::new(RwLock::new(initial_title)),
            window_size: Arc::new(RwLock::new(WindowSize {
                num_lines: dims.screen_lines as u16,
                num_cols: dims.columns as u16,
                cell_width: options.cell_pixel_width,
                cell_height: options.cell_pixel_height,
            })),
            pending_events: Arc::new(Mutex::new(Vec::new())),
        };

        let listener = SessionEventListener {
            pane_id,
            writer_tx: Some(writer_tx.clone()),
            headless_written: None,
            meta: meta.clone(),
        };

        let mut tracker = CommandTracker::new(options.scrollback_lines);
        tracker.set_initial_cwd(initial_cwd);

        let term_config = to_alacritty_config(&options);
        let term = Term::new(term_config, &dims, listener);

        let inner = Arc::new(Mutex::new(SessionInner {
            term,
            processor: VteProcessor::new(),
            osc: OscInterceptor::new(),
            tracker,
            search: SearchState::new(),
            highlighter: LogHighlighter::new(&options.log_highlights),
            log_highlight_enabled: options.log_highlight_enabled,
            highlight_line_buf: String::new(),
            highlight_col_map: Vec::new(),
        }));

        let revision = Arc::new(AtomicU64::new(1));
        let exited = Arc::new(AtomicBool::new(false));
        let exit_code = Arc::new(Mutex::new(None));

        // Emit the compatibility notice BEFORE starting the reader thread so it always renders
        // cleanly at row 0 ahead of the child shell's initial output.
        #[cfg(windows)]
        if legacy_pipe_fallback {
            let _ = process_pty_chunk(
                pane_id,
                crate::win_pty::LEGACY_PIPE_FALLBACK_BANNER.as_bytes(),
                &inner,
                &meta,
                &revision,
            );
        }

        let reader_inner = Arc::clone(&inner);
        let reader_meta = meta.clone();
        let reader_rev = Arc::clone(&revision);
        let reader_exited = Arc::clone(&exited);
        let reader_exit_code = Arc::clone(&exit_code);
        let reader_cb = Arc::clone(&wakeup_cb);

        let reader_join = thread::Builder::new()
            .name(format!("lovely-pty-reader-{}", &pane_id.0.to_string()[..8]))
            .spawn(move || {
                run_pty_reader(
                    pane_id,
                    reader,
                    exit_monitor,
                    legacy_pipe_fallback,
                    reader_inner,
                    reader_meta,
                    reader_rev,
                    reader_exited,
                    reader_exit_code,
                    reader_cb,
                );
            })
            .ok();

        Self {
            pane_id,
            inner,
            meta,
            writer_tx: Some(writer_tx.clone()),
            live: Mutex::new(Some(LivePty {
                backend,
                writer_tx: Some(writer_tx),
                writer_signal,
                reader_join,
                writer_join,
            })),
            wakeup_cb: Some(wakeup_cb),
            revision,
            exited,
            exit_code,
            legacy_pipe_fallback,
            headless_written: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Create a deterministic headless terminal session (no ConPTY / shell spawned).
    ///
    /// Use [`Self::feed_bytes`] to drive VT/OSC sequences directly in unit tests and `cpui-test`.
    pub fn new_headless(cols: u16, rows: u16) -> Self {
        Self::new_headless_with_options(PaneId::new(), cols, rows, SessionOptions::default(), None)
    }

    /// Create a headless session with explicit [`PaneId`], [`SessionOptions`], and optional wakeup callback.
    pub fn new_headless_with_options(
        pane_id: PaneId,
        cols: u16,
        rows: u16,
        options: SessionOptions,
        wakeup_cb: Option<TermWakeupCallback>,
    ) -> Self {
        let dims = TermDims::new(cols, rows);
        let meta = SessionSharedMeta {
            theme: Arc::new(RwLock::new(options.theme.clone())),
            title: Arc::new(RwLock::new(None)),
            window_size: Arc::new(RwLock::new(WindowSize {
                num_lines: dims.screen_lines as u16,
                num_cols: dims.columns as u16,
                cell_width: options.cell_pixel_width,
                cell_height: options.cell_pixel_height,
            })),
            pending_events: Arc::new(Mutex::new(Vec::new())),
        };

        let headless_written = Arc::new(Mutex::new(Vec::new()));
        let listener = SessionEventListener {
            pane_id,
            writer_tx: None,
            headless_written: Some(Arc::clone(&headless_written)),
            meta: meta.clone(),
        };

        let term_config = to_alacritty_config(&options);
        let term = Term::new(term_config, &dims, listener);

        let inner = Arc::new(Mutex::new(SessionInner {
            term,
            processor: VteProcessor::new(),
            osc: OscInterceptor::new(),
            tracker: CommandTracker::new(options.scrollback_lines),
            search: SearchState::new(),
            highlighter: LogHighlighter::new(&options.log_highlights),
            log_highlight_enabled: options.log_highlight_enabled,
            highlight_line_buf: String::new(),
            highlight_col_map: Vec::new(),
        }));

        Self {
            pane_id,
            inner,
            meta,
            writer_tx: None,
            live: Mutex::new(None),
            wakeup_cb,
            revision: Arc::new(AtomicU64::new(1)),
            exited: Arc::new(AtomicBool::new(false)),
            exit_code: Arc::new(Mutex::new(None)),
            legacy_pipe_fallback: false,
            headless_written,
        }
    }

    #[inline]
    pub fn pane_id(&self) -> PaneId {
        self.pane_id
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// Returns `true` when this session fell back to standard Windows anonymous pipes because
    /// ConPTY is unavailable (Windows 10 < 1809 without sideloaded `conpty.dll`).
    #[inline]
    pub fn is_legacy_pipe_fallback(&self) -> bool {
        self.legacy_pipe_fallback
    }

    pub fn exit_code(&self) -> Option<u32> {
        *self.exit_code.lock()
    }

    /// Feed raw PTY bytes directly through the exact same OSC interceptor + VTE processor pipeline
    /// used by live ConPTY sessions.
    pub fn feed_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let events = process_pty_chunk(
            self.pane_id,
            bytes,
            &self.inner,
            &self.meta,
            &self.revision,
        );
        if let Some(ref cb) = self.wakeup_cb {
            for ev in events {
                cb(ev);
            }
        }
    }

    /// Returns `true` when `DEC Mode 2026` (`CSI ? 2026 h`) synchronized output is actively
    /// buffering bytes awaiting `CSI ? 2026 l` or the 150 ms safety flush deadline.
    pub fn has_pending_sync_update(&self) -> bool {
        self.sync_flush_deadline().is_some()
    }

    /// Returns the `Instant` deadline at which an unclosed `DEC Mode 2026` synchronized update
    /// should be flushed via [`Self::flush_sync_timeout`], or `None` if inactive.
    pub fn sync_flush_deadline(&self) -> Option<Instant> {
        self.inner.lock().processor.sync_timeout().sync_timeout()
    }

    /// Flush buffered `CSI ? 2026 h` synchronized-update bytes if the 150 ms deadline expired.
    pub fn flush_sync_timeout(&self) -> bool {
        let flushed = {
            let mut inner = self.inner.lock();
            if let Some(deadline) = inner.processor.sync_timeout().sync_timeout()
                && Instant::now() >= deadline
            {
                let anchor = inner.tracker.before_advance(&inner.term);
                let SessionInner {
                    ref mut term,
                    ref mut processor,
                    ref mut tracker,
                    ..
                } = *inner;
                processor.stop_sync(term);
                tracker.after_advance(anchor, term);
                true
            } else {
                false
            }
        };

        if flushed {
            self.revision.fetch_add(1, Ordering::Relaxed);
            if let Some(ref cb) = self.wakeup_cb {
                cb(TermWakeupEvent::Output(self.pane_id));
            }
        }
        flushed
    }

    /// Write raw bytes to the PTY stdin (non-blocking; buffered on writer thread).
    pub fn write_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(ref tx) = self.writer_tx {
            #[cfg(windows)]
            let payload = if self.legacy_pipe_fallback {
                crate::win_pty::translate_legacy_pipe_input(bytes)
            } else {
                bytes.to_vec()
            };
            #[cfg(not(windows))]
            let payload = bytes.to_vec();
            let _ = tx.send(WriterMsg::Bytes(payload));
        } else {
            self.headless_written.lock().extend_from_slice(bytes);
        }
    }

    /// Read bytes written via [`Self::write_bytes`] / [`Self::send_paste`] in headless mode.
    pub fn take_headless_written(&self) -> Vec<u8> {
        std::mem::take(&mut *self.headless_written.lock())
    }

    /// Send pasted text honoring `TermMode::BRACKETED_PASTE` and sanitizing breakout escapes.
    pub fn send_paste(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bracketed = self
            .inner
            .lock()
            .term
            .mode()
            .contains(TermMode::BRACKETED_PASTE);
        let encoded = encode_paste(text, bracketed);
        self.write_bytes(&encoded);
    }

    /// Update terminal focus state (cursor hollow-block + `FOCUS_IN_OUT` `\x1b[I`/`\x1b[O`).
    pub fn send_focus(&self, focused: bool) {
        let mode = {
            let mut inner = self.inner.lock();
            inner.term.is_focused = focused;
            TermModeFlags::from_term_mode(*inner.term.mode())
        };
        self.revision.fetch_add(1, Ordering::Relaxed);
        if let Some(seq) = encode_focus(focused, mode) {
            self.write_bytes(seq);
        }
    }

    /// Resize both `alacritty_terminal::Term` and the underlying Windows ConPTY.
    pub fn resize(&self, cols: u16, rows: u16) {
        let dims = TermDims::new(cols, rows);
        {
            let mut inner = self.inner.lock();
            if inner.term.columns() == dims.columns && inner.term.screen_lines() == dims.screen_lines
            {
                return;
            }
            let alt = inner.term.mode().contains(TermMode::ALT_SCREEN);
            let old_h = inner.term.grid().history_size();
            inner.term.resize(dims);
            let new_h = inner.term.grid().history_size();
            inner.tracker.on_resize(old_h, new_h, alt);
            if inner.search.is_active() {
                let SessionInner {
                    ref term,
                    ref mut search,
                    ..
                } = *inner;
                search.recompute(term);
            }
        }
        let (cell_width, cell_height) = {
            let mut ws = self.meta.window_size.write();
            ws.num_cols = dims.columns as u16;
            ws.num_lines = dims.screen_lines as u16;
            (ws.cell_width, ws.cell_height)
        };
        if let Some(ref mut live) = *self.live.lock() {
            live.backend.resize(
                dims.columns as u16,
                dims.screen_lines as u16,
                cell_width,
                cell_height,
            );
        }
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Update runtime theme, highlighter rules, cursor style, and scrollback limit (hot reload).
    pub fn update_options(&self, options: SessionOptions) {
        *self.meta.theme.write() = options.theme.clone();
        {
            let mut ws = self.meta.window_size.write();
            ws.cell_width = options.cell_pixel_width;
            ws.cell_height = options.cell_pixel_height;
        }
        {
            let mut inner = self.inner.lock();
            let cfg = to_alacritty_config(&options);
            inner.term.set_options(cfg);
            inner.tracker.set_max_scrollback(options.scrollback_lines);
            inner.highlighter = LogHighlighter::new(&options.log_highlights);
            inner.log_highlight_enabled = options.log_highlight_enabled;
        }
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Scroll display (`delta_lines > 0` scrolls UP into history; `< 0` scrolls DOWN).
    ///
    /// Returns `true` and bumps revision only when `display_offset` actually changes.
    pub fn scroll_display(&self, delta_lines: i32) -> bool {
        if delta_lines == 0 {
            return false;
        }
        let changed = {
            let mut inner = self.inner.lock();
            let before = inner.term.grid().display_offset();
            inner.term.scroll_display(Scroll::Delta(delta_lines));
            inner.term.grid().display_offset() != before
        };
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
        changed
    }

    /// Jump directly to an exact scrollback `display_offset` (`0` = live bottom,
    /// `history_size` = topmost scrollback line), clamping safely to `0..=history_size`.
    ///
    /// Returns `true` and bumps revision only when `display_offset` actually changes.
    pub fn scroll_to_display_offset(&self, offset: usize) -> bool {
        let changed = {
            let mut inner = self.inner.lock();
            let history = inner.term.grid().history_size();
            let clamped = offset.min(history).min(i32::MAX as usize);
            let before = inner.term.grid().display_offset();
            let delta = clamped as i32 - before as i32;
            if delta != 0 {
                inner.term.scroll_display(Scroll::Delta(delta));
            }
            inner.term.grid().display_offset() != before
        };
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
        changed
    }

    pub fn scroll_page_up(&self) {
        let changed = {
            let mut inner = self.inner.lock();
            let before = inner.term.grid().display_offset();
            inner.term.scroll_display(Scroll::PageUp);
            inner.term.grid().display_offset() != before
        };
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn scroll_page_down(&self) {
        let changed = {
            let mut inner = self.inner.lock();
            let before = inner.term.grid().display_offset();
            inner.term.scroll_display(Scroll::PageDown);
            inner.term.grid().display_offset() != before
        };
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn scroll_to_top(&self) {
        let changed = {
            let mut inner = self.inner.lock();
            let before = inner.term.grid().display_offset();
            inner.term.scroll_display(Scroll::Top);
            inner.term.grid().display_offset() != before
        };
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn scroll_to_bottom(&self) {
        let changed = {
            let mut inner = self.inner.lock();
            let before = inner.term.grid().display_offset();
            inner.term.scroll_display(Scroll::Bottom);
            inner.term.grid().display_offset() != before
        };
        if changed {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Start text selection at viewport `(row, col)`.
    pub fn start_selection(&self, row: usize, col: usize, ty: SelectionType, side: Side) {
        let mut inner = self.inner.lock();
        let offset = inner.term.grid().display_offset();
        let clamped_row = row.min(inner.term.screen_lines().saturating_sub(1));
        let clamped_col = col.min(inner.term.columns().saturating_sub(1));
        let pt = viewport_to_point(offset, Point::new(clamped_row, Column(clamped_col)));
        inner.term.selection = Some(Selection::new(ty, pt, side));
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Update active selection endpoint at viewport `(row, col)`.
    pub fn update_selection(&self, row: usize, col: usize, side: Side) {
        let mut inner = self.inner.lock();
        let offset = inner.term.grid().display_offset();
        let clamped_row = row.min(inner.term.screen_lines().saturating_sub(1));
        let clamped_col = col.min(inner.term.columns().saturating_sub(1));
        let pt = viewport_to_point(offset, Point::new(clamped_row, Column(clamped_col)));
        if let Some(ref mut sel) = inner.term.selection {
            sel.update(pt, side);
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Clear any active selection.
    pub fn clear_selection(&self) {
        let mut inner = self.inner.lock();
        if inner.term.selection.take().is_some() {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Extract currently selected text (joins soft-wrapped lines).
    pub fn selection_to_string(&self) -> Option<String> {
        self.inner.lock().term.selection_to_string()
    }

    /// Update pane search query & options and recompute all matches.
    pub fn set_search(&self, query: impl Into<String>, regex_enabled: bool, case_sensitive: bool) {
        let mut inner = self.inner.lock();
        let SessionInner {
            ref mut term,
            ref mut search,
            ..
        } = *inner;
        search.query = query.into();
        search.regex_enabled = regex_enabled;
        search.case_sensitive = case_sensitive;
        search.recompute(term);
        if let Some(m) = search.current() {
            term.scroll_to_point(m.start_point());
        }
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Jump to next search match and scroll it into view.
    pub fn search_next(&self) -> Option<SearchMatch> {
        let mut inner = self.inner.lock();
        let SessionInner {
            ref mut term,
            ref mut search,
            ..
        } = *inner;
        let m = search.next()?;
        term.scroll_to_point(m.start_point());
        self.revision.fetch_add(1, Ordering::Relaxed);
        Some(m)
    }

    /// Jump to previous search match and scroll it into view.
    pub fn search_prev(&self) -> Option<SearchMatch> {
        let mut inner = self.inner.lock();
        let SessionInner {
            ref mut term,
            ref mut search,
            ..
        } = *inner;
        let m = search.prev()?;
        term.scroll_to_point(m.start_point());
        self.revision.fetch_add(1, Ordering::Relaxed);
        Some(m)
    }

    /// Clear active search highlights.
    pub fn clear_search(&self) {
        let mut inner = self.inner.lock();
        if inner.search.is_active() || !inner.search.matches.is_empty() || inner.search.error.is_some()
        {
            inner.search.clear();
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Return `(current_1based_or_0, total_matches, optional_regex_error, count_label)`.
    pub fn search_status(&self) -> (Option<usize>, usize, Option<String>, String) {
        let inner = self.inner.lock();
        (
            inner.search.current_index,
            inner.search.matches.len(),
            inner.search.error.clone(),
            inner.search.count_label(),
        )
    }

    /// True when full-screen TUI alternate screen (`?1049`) is active.
    pub fn is_alt_screen(&self) -> bool {
        self.inner.lock().term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Active terminal mode flags.
    pub fn mode_flags(&self) -> TermModeFlags {
        TermModeFlags::from_term_mode(*self.inner.lock().term.mode())
    }

    pub fn title(&self) -> Option<String> {
        self.meta.title.read().clone()
    }

    pub fn cwd(&self) -> Option<String> {
        self.inner.lock().tracker.current_cwd().map(ToOwned::to_owned)
    }

    pub fn shell_integration_active(&self) -> bool {
        self.inner.lock().tracker.shell_integration_active()
    }

    pub fn command_records(&self) -> Vec<CommandRecord> {
        self.inner.lock().tracker.records().to_vec()
    }

    pub fn latest_command(&self) -> Option<CommandRecord> {
        self.inner.lock().tracker.latest_record().cloned()
    }

    pub fn last_finished_command(&self) -> Option<CommandRecord> {
        self.inner.lock().tracker.last_finished_record().cloned()
    }

    pub fn copy_command_output(&self, command_id: u64) -> Option<String> {
        self.inner
            .lock()
            .tracker
            .copy_command_output(command_id)
            .map(ToOwned::to_owned)
    }

    /// Scroll viewport so the previous tracked command prompt is aligned to the top.
    pub fn jump_to_prev_command(&self) -> bool {
        let mut inner = self.inner.lock();
        let SessionInner {
            ref mut term,
            ref tracker,
            ..
        } = *inner;
        let Some(target_line) = tracker.prev_command_grid_line(term) else {
            return false;
        };
        scroll_line_to_viewport_top(term, target_line);
        self.revision.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Scroll viewport so the next tracked command prompt is aligned to the top.
    pub fn jump_to_next_command(&self) -> bool {
        let mut inner = self.inner.lock();
        let SessionInner {
            ref mut term,
            ref tracker,
            ..
        } = *inner;
        let Some(target_line) = tracker.next_command_grid_line(term) else {
            return false;
        };
        scroll_line_to_viewport_top(term, target_line);
        self.revision.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Extract up to `max_lines` of recent non-empty terminal lines (for AI `TerminalContext`).
    pub fn recent_lines(&self, max_lines: usize) -> String {
        if max_lines == 0 {
            return String::new();
        }
        let inner = self.inner.lock();
        let term = &inner.term;
        let bottom = term.bottommost_line();
        let top = Line(bottom.0 - (max_lines as i32 - 1)).max(term.topmost_line());
        let text = term.bounds_to_string(
            Point::new(top, Column(0)),
            Point::new(bottom, term.last_column()),
        );
        text.trim_end().to_string()
    }

    /// Produce an immutable per-frame [`TerminalSnapshot`] under a single brief lock.
    pub fn snapshot(&self) -> TerminalSnapshot {
        // Expire any stale `?2026h` synchronized update before reading the grid.
        let mut inner = self.inner.lock();
        if let Some(deadline) = inner.processor.sync_timeout().sync_timeout()
            && Instant::now() >= deadline
        {
            let anchor = inner.tracker.before_advance(&inner.term);
            let SessionInner {
                ref mut term,
                ref mut processor,
                ref mut tracker,
                ..
            } = *inner;
            processor.stop_sync(term);
            tracker.after_advance(anchor, term);
            self.revision.fetch_add(1, Ordering::Relaxed);
        }

        let cols = inner.term.columns();
        let rows = inner.term.screen_lines();
        let history_size = inner.term.grid().history_size();
        let is_focused = inner.term.is_focused;

        let content = inner.term.renderable_content();
        let display_offset = content.display_offset;
        let mode = TermModeFlags::from_term_mode(content.mode);
        let selection = content.selection;
        let colors = content.colors;
        let cursor_raw = content.cursor;
        let search_active = inner.search.is_active() && !inner.search.matches.is_empty();

        let mut cells = vec![RenderCell::default(); rows * cols];

        for indexed in content.display_iter {
            let Some(vp) = point_to_viewport(display_offset, indexed.point) else {
                continue;
            };
            if vp.line >= rows || vp.column.0 >= cols {
                continue;
            }

            let cell = indexed.cell;
            let selected = match selection {
                Some(ref sel) => sel.contains_cell(&indexed, cursor_raw.point, cursor_raw.shape),
                None => false,
            };
            let (search_match, search_current) = if search_active {
                inner
                    .search
                    .cell_match_state(indexed.point.line.0, indexed.point.column.0)
            } else {
                (false, false)
            };

            let out = &mut cells[vp.line * cols + vp.column.0];
            out.c = cell.c;
            out.zerowidth = cell.zerowidth().map(|slice| slice.to_vec());
            out.fg = TermColor::from_vte(cell.fg, colors);
            out.bg = TermColor::from_vte(cell.bg, colors);
            out.underline_color = cell.underline_color().map(|c| TermColor::from_vte(c, colors));
            out.hyperlink = cell.hyperlink().map(|h| h.uri().to_string());
            out.flags = CellStyleFlags::from_alacritty(cell.flags);
            out.selected = selected;
            out.search_match = search_match;
            out.search_current = search_current;
        }

        // Apply live log highlighting ONLY on primary screen (never pollute full-screen TUIs!),
        // reusing `SessionInner` scratch buffers for zero per-row heap allocations.
        if !mode.alt_screen && inner.log_highlight_enabled && !inner.highlighter.is_empty() {
            let SessionInner {
                ref highlighter,
                ref mut highlight_line_buf,
                ref mut highlight_col_map,
                ..
            } = *inner;
            for r in 0..rows {
                let start = r * cols;
                highlighter.highlight_row_cells_with_scratch(
                    &mut cells[start..start + cols],
                    highlight_line_buf,
                    highlight_col_map,
                );
            }
        }

        // Map cursor into viewport coordinates.
        let cursor = match point_to_viewport(display_offset, cursor_raw.point) {
            Some(vp) if vp.line < rows && vp.column.0 < cols => {
                let mut shape: CursorKind = cursor_raw.shape.into();
                if !is_focused && shape == CursorKind::Block {
                    shape = CursorKind::HollowBlock;
                }
                CursorSnapshot {
                    row: vp.line,
                    col: vp.column.0,
                    shape,
                    visible: shape != CursorKind::Hidden,
                }
            }
            _ => CursorSnapshot {
                row: 0,
                col: 0,
                shape: CursorKind::Hidden,
                visible: false,
            },
        };

        // Collect visible OSC 133 gutter marks (disabled on alt-screen).
        let mut gutter_marks = Vec::new();
        if !mode.alt_screen {
            for rec in inner.tracker.records() {
                if let Some(grid_line) = inner.tracker.to_grid_line(rec.prompt_abs_line, &inner.term)
                    && let Some(vp) =
                        point_to_viewport(display_offset, Point::new(grid_line, Column(0)))
                    && vp.line < rows
                {
                    let status = if rec.running {
                        GutterCommandStatus::Running
                    } else {
                        match rec.exit_code {
                            Some(0) => GutterCommandStatus::Success,
                            Some(code) => GutterCommandStatus::Failed(code),
                            None => GutterCommandStatus::Cancelled,
                        }
                    };
                    gutter_marks.push(GutterCommandMark {
                        command_id: rec.id,
                        viewport_row: vp.line,
                        status,
                        duration_ms: rec.duration_ms,
                        exit_code: rec.exit_code,
                        command_text: rec.command_text.clone(),
                    });
                }
            }
        }

        let cwd = inner.tracker.current_cwd().map(ToOwned::to_owned);
        drop(inner);

        TerminalSnapshot {
            cols,
            rows,
            display_offset,
            history_size,
            cursor,
            cells,
            gutter_marks,
            mode,
            title: self.meta.title.read().clone(),
            cwd,
            revision: self.revision.load(Ordering::Relaxed),
            exited: self.exited.load(Ordering::Acquire),
            exit_code: *self.exit_code.lock(),
        }
    }

    /// Initiate clean non-blocking Windows ConPTY termination (safe to call from UI thread).
    pub fn kill(&self) {
        if let Some(live) = self.live.lock().take() {
            // Execute teardown off the UI thread so `ClosePseudoConsole` never stutters rendering.
            let _ = thread::Builder::new()
                .name("lovely-pty-teardown".to_string())
                .spawn(move || teardown_live_pty(live, true));
        }
    }

    /// Terminate the ConPTY session synchronously and wait for reader/writer threads to exit.
    pub fn kill_and_wait(&self) {
        if let Some(live) = self.live.lock().take() {
            teardown_live_pty(live, true);
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if let Some(live) = self.live.lock().take() {
            teardown_live_pty(live, true);
        }
    }
}

/// Deadlock-free Windows ConPTY shutdown sequence (see `docs/TERM_API.md` §2.2):
/// 1. Signal writer thread to drop `Box<dyn Write>` (closes `conin` / `term_in_write`) and wait
///    briefly for the write handle to close.
/// 2. For `PortablePty`: kill child (ignoring `portable-pty 0.9.0`'s inverted `os error 0` bug)
///    and drop `master` (`ClosePseudoConsole`) WHILE reader thread is STILL draining `conout`.
///    For `AttachedConPty`: drop `reference` (`\Device\ConDrv\Reference`) and `signal_write`
///    WHILE reader thread is STILL draining `term_out_read`, then verify/terminate `server_proc` /
///    `client_proc` if still hung after a short grace period.
/// 3. Reader sees EOF (`Ok(0)`) and exits cleanly; join both threads.
fn teardown_live_pty(mut live: LivePty, join_threads: bool) {
    live.writer_signal.request_shutdown();
    if let Some(tx) = live.writer_tx.take() {
        let _ = tx.send(WriterMsg::Shutdown);
        drop(tx);
    }
    live.writer_signal
        .wait_closed_timeout(Duration::from_millis(50));

    match &mut live.backend {
        #[cfg(not(windows))]
        LivePtyBackend::PortablePty { master, killer } => {
            let _ = killer.kill();
            drop(master.take());
        }
        #[cfg(windows)]
        LivePtyBackend::NativeConPty { conpty, child_proc } => {
            // Terminate still-running child first so `ClosePseudoConsole` returns promptly,
            // then drop `OwnedHpcon` (`ClosePseudoConsole`) WHILE reader drains `term_out_read`!
            if let Some(child) = child_proc.as_ref() {
                terminate_process_if_running(child, 1);
            }
            drop(conpty.take());
            drop(child_proc.take());
        }
        #[cfg(windows)]
        LivePtyBackend::LegacyPipe { child_proc } => {
            // `term_in_write` was closed above; give child a brief grace period to exit on stdin
            // EOF before terminating so `reader_join` sees stdout/stderr EOF cleanly.
            if let Some(child) = child_proc.as_ref()
                && !wait_process_exited(child, 200)
            {
                terminate_process_if_running(child, 1);
            }
            drop(child_proc.take());
        }
        #[cfg(windows)]
        LivePtyBackend::AttachedConPty {
            signal_write,
            reference,
            server_proc,
            client_proc,
        } => {
            // Close ConDrv reference & signal pipe while reader thread is STILL draining `term_out_read`.
            drop(reference.take());
            drop(signal_write.take());

            if let Some(server) = server_proc.as_ref()
                && !wait_process_exited(server, 300)
            {
                terminate_process_if_running(server, 1);
            }
            if let Some(client) = client_proc.as_ref() {
                let grace_ms = if server_proc.is_some() { 100 } else { 150 };
                if !wait_process_exited(client, grace_ms) {
                    terminate_process_if_running(client, 1);
                }
            }
            drop(server_proc.take());
            drop(client_proc.take());
        }
    }

    if join_threads {
        if let Some(w) = live.writer_join.take() {
            let _ = w.join();
        }
        if let Some(r) = live.reader_join.take() {
            let _ = r.join();
        }
    }
}

fn run_pty_writer(
    mut writer: Box<dyn Write + Send>,
    rx: mpsc::Receiver<WriterMsg>,
    signal: Arc<WriterShutdownSignal>,
) {
    while let Ok(msg) = rx.recv() {
        if signal.shutdown.load(Ordering::Acquire) {
            break;
        }
        match msg {
            WriterMsg::Bytes(bytes) => {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
                if writer.flush().is_err() {
                    break;
                }
            }
            WriterMsg::Shutdown => break,
        }
    }
    // Close `conin` / `term_in_write` BEFORE waking teardown!
    drop(writer);
    signal.mark_closed();
}

enum PtyReadSource {
    #[cfg(not(windows))]
    Blocking(Box<dyn Read + Send>),
    #[cfg(windows)]
    PeekablePipe(std::fs::File),
}

#[allow(clippy::too_many_arguments)]
fn run_pty_reader(
    pane_id: PaneId,
    source: PtyReadSource,
    mut exit_monitor: PtyExitMonitor,
    normalize_lf: bool,
    inner: Arc<Mutex<SessionInner>>,
    meta: SessionSharedMeta,
    revision: Arc<AtomicU64>,
    exited: Arc<AtomicBool>,
    exit_code_slot: Arc<Mutex<Option<u32>>>,
    wakeup_cb: TermWakeupCallback,
) {
    match source {
        #[cfg(windows)]
        PtyReadSource::PeekablePipe(mut file) => {
            let mut batch = Vec::with_capacity(PTY_COALESCE_MAX_BYTES);
            let mut scratch = vec![0u8; PTY_READ_CHUNK_BYTES];
            let mut norm_buf = Vec::new();
            let mut prev_was_cr = false;
            loop {
                batch.clear();
                let first_n = match file.read(&mut scratch) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                batch.extend_from_slice(&scratch[..first_n]);

                // Non-blocking drain of any bytes already waiting in the Windows pipe buffer
                // (0 ms delay for interactive echoes; up to 2 ms / 64 KiB coalescing for bursts).
                let start = Instant::now();
                let burst_mode = first_n >= PTY_BURST_THRESHOLD;
                while batch.len() < PTY_COALESCE_MAX_BYTES {
                    let avail = peek_named_pipe_available(&file);
                    if avail > 0 {
                        let to_read = (avail as usize)
                            .min(PTY_COALESCE_MAX_BYTES - batch.len())
                            .min(scratch.len());
                        match file.read(&mut scratch[..to_read]) {
                            Ok(0) => break,
                            Ok(n) => {
                                batch.extend_from_slice(&scratch[..n]);
                                if start.elapsed() >= PTY_COALESCE_MAX_WINDOW {
                                    break;
                                }
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    } else if burst_mode && start.elapsed() < PTY_COALESCE_MAX_WINDOW {
                        thread::sleep(Duration::from_micros(250));
                    } else {
                        break;
                    }
                }

                let chunk: &[u8] = if normalize_lf {
                    crate::win_pty::normalize_lf_to_crlf(&batch, &mut prev_was_cr, &mut norm_buf);
                    &norm_buf
                } else {
                    &batch
                };
                let events = process_pty_chunk(pane_id, chunk, &inner, &meta, &revision);
                for ev in events {
                    wakeup_cb(ev);
                }
            }
        }
        #[cfg(not(windows))]
        PtyReadSource::Blocking(mut reader) => {
            let _ = normalize_lf;
            let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(16);
            let pump_join = thread::Builder::new()
                .name(format!("lovely-pty-pump-{}", &pane_id.0.to_string()[..8]))
                .spawn(move || {
                    let mut scratch = vec![0u8; PTY_READ_CHUNK_BYTES];
                    loop {
                        match reader.read(&mut scratch) {
                            Ok(0) => break,
                            Ok(n) => {
                                if tx.send(scratch[..n].to_vec()).is_err() {
                                    break;
                                }
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }
                })
                .ok();

            if let Some(pump) = pump_join {
                let mut batch = Vec::with_capacity(PTY_COALESCE_MAX_BYTES);
                while let Ok(first) = rx.recv() {
                    let first_len = first.len();
                    batch.clear();
                    batch.extend_from_slice(&first);

                    let start = Instant::now();
                    let burst_mode = first_len >= PTY_BURST_THRESHOLD;
                    while batch.len() < PTY_COALESCE_MAX_BYTES {
                        match rx.try_recv() {
                            Ok(more) => {
                                batch.extend_from_slice(&more);
                                if start.elapsed() >= PTY_COALESCE_MAX_WINDOW {
                                    break;
                                }
                            }
                            Err(mpsc::TryRecvError::Empty) => {
                                if burst_mode {
                                    let Some(rem) =
                                        PTY_COALESCE_MAX_WINDOW.checked_sub(start.elapsed())
                                    else {
                                        break;
                                    };
                                    match rx.recv_timeout(rem) {
                                        Ok(more) => batch.extend_from_slice(&more),
                                        Err(_) => break,
                                    }
                                } else {
                                    break;
                                }
                            }
                            Err(mpsc::TryRecvError::Disconnected) => break,
                        }
                    }

                    let events = process_pty_chunk(pane_id, &batch, &inner, &meta, &revision);
                    for ev in events {
                        wakeup_cb(ev);
                    }
                }
                let _ = pump.join();
            }
        }
    }

    // Collect child exit code without hanging indefinitely if process already vanished.
    let code = exit_monitor.collect_exit_code();
    *exit_code_slot.lock() = code;
    exited.store(true, Ordering::Release);
    revision.fetch_add(1, Ordering::Relaxed);
    wakeup_cb(TermWakeupEvent::Exited {
        pane_id,
        exit_code: code,
    });
}

#[cfg(windows)]
fn peek_named_pipe_available(file: &std::fs::File) -> u32 {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    let raw = file.as_raw_handle() as HANDLE;
    if raw.is_null() {
        return 0;
    }
    let mut avail: u32 = 0;
    // SAFETY: `raw` is an open owned Windows pipe handle; `avail` is a valid writable `u32`.
    let ok = unsafe {
        PeekNamedPipe(
            raw,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut avail,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 { avail } else { 0 }
}

#[cfg(windows)]
fn write_pty_signal_showhide(signal_write: &mut std::fs::File, show: bool) -> std::io::Result<()> {
    let pkt = encode_pty_signal_showhide(show);
    signal_write.write_all(&pkt)
}

#[cfg(windows)]
fn write_pty_signal_resize(
    signal_write: &mut std::fs::File,
    cols: u16,
    rows: u16,
) -> std::io::Result<()> {
    let pkt = encode_pty_signal_resize(cols, rows);
    signal_write.write_all(&pkt)
}

#[cfg(windows)]
fn poll_process_exit_code(handle: &std::os::windows::io::OwnedHandle) -> Option<u32> {
    wait_process_exit_code(handle, 0)
}

#[cfg(windows)]
fn wait_process_exit_code(
    handle: &std::os::windows::io::OwnedHandle,
    timeout_ms: u32,
) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE, STILL_ACTIVE, WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

    let raw = handle.as_raw_handle() as HANDLE;
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a valid owned Windows process handle kept alive for this call.
    let wait = unsafe { WaitForSingleObject(raw, timeout_ms) };
    if wait == WAIT_OBJECT_0 {
        let mut code: u32 = 0;
        // SAFETY: `raw` is a valid signaled process handle and `code` is a valid out-pointer.
        return (unsafe { GetExitCodeProcess(raw, &mut code) } != 0).then_some(code);
    }
    if wait == WAIT_FAILED {
        // Fallback when handle lacks `SYNCHRONIZE` right: probe `GetExitCodeProcess` without
        // blocking and treat `STILL_ACTIVE` (259) as still running.
        let mut code: u32 = 0;
        // SAFETY: `raw` is valid and `code` is a valid writable out-pointer.
        if unsafe { GetExitCodeProcess(raw, &mut code) } != 0 && code != STILL_ACTIVE as u32 {
            return Some(code);
        }
    }
    None
}

#[cfg(windows)]
fn wait_process_exited(handle: &std::os::windows::io::OwnedHandle, timeout_ms: u32) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE, STILL_ACTIVE, WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

    let raw = handle.as_raw_handle() as HANDLE;
    if raw.is_null() {
        return true;
    }
    // SAFETY: `raw` is a valid owned Windows process handle.
    let wait = unsafe { WaitForSingleObject(raw, timeout_ms) };
    if wait == WAIT_OBJECT_0 {
        return true;
    }
    if wait == WAIT_FAILED {
        let mut code: u32 = 0;
        // SAFETY: `raw` is valid and `code` is a valid out-pointer.
        if unsafe { GetExitCodeProcess(raw, &mut code) } != 0 {
            return code != STILL_ACTIVE as u32;
        }
        return true;
    }
    false
}

#[cfg(windows)]
fn terminate_process_if_running(handle: &std::os::windows::io::OwnedHandle, exit_code: u32) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{GetProcessId, TerminateProcess};

    if poll_process_exit_code(handle).is_some() {
        return;
    }
    let raw = handle.as_raw_handle() as HANDLE;
    if raw.is_null() {
        return;
    }
    // SAFETY: `raw` is a valid owned Windows process handle; guard against terminating self.
    let pid = unsafe { GetProcessId(raw) };
    if pid != 0 && pid == std::process::id() {
        return;
    }
    // SAFETY: `raw` is an external owned process handle that did not exit gracefully.
    let _ = unsafe { TerminateProcess(raw, exit_code) };
}

fn process_pty_chunk(
    pane_id: PaneId,
    bytes: &[u8],
    inner_mutex: &Mutex<SessionInner>,
    meta: &SessionSharedMeta,
    revision: &AtomicU64,
) -> Vec<TermWakeupEvent> {
    let mut out_events = Vec::new();
    let mut had_visible_bytes = false;

    {
        let mut inner = inner_mutex.lock();

        // Flush expired `?2026h` synchronized update if needed before advancing.
        if let Some(deadline) = inner.processor.sync_timeout().sync_timeout()
            && Instant::now() >= deadline
        {
            let anchor = inner.tracker.before_advance(&inner.term);
            let SessionInner {
                ref mut term,
                ref mut processor,
                ref mut tracker,
                ..
            } = *inner;
            processor.stop_sync(term);
            tracker.after_advance(anchor, term);
            had_visible_bytes = true;
        }

        let SessionInner {
            ref mut term,
            ref mut processor,
            ref mut osc,
            ref mut tracker,
            ref mut search,
            ..
        } = *inner;

        let mut total_fed = 0usize;
        osc.feed_segments(bytes, |seg| match seg {
            OscSegment::Bytes(vt_slice) => {
                if vt_slice.is_empty() {
                    return;
                }
                let anchor = tracker.before_advance(term);
                processor.advance(term, vt_slice);
                tracker.after_advance(anchor, term);
                total_fed += vt_slice.len();
            }
            OscSegment::Osc(osc_ev) => {
                if let Some(update) = tracker.handle_osc(osc_ev, term) {
                    match update {
                        CommandTrackerUpdate::CwdChanged(cwd) => {
                            out_events.push(TermWakeupEvent::CwdChanged(pane_id, cwd));
                        }
                        CommandTrackerUpdate::CommandStarted { id, command } => {
                            out_events.push(TermWakeupEvent::CommandStarted {
                                pane_id,
                                command_id: id,
                                command,
                            });
                        }
                        CommandTrackerUpdate::CommandFinished(record) => {
                            out_events.push(TermWakeupEvent::CommandFinished { pane_id, record });
                        }
                    }
                }
            }
        });

        if total_fed > 0 && processor.sync_bytes_count() < total_fed {
            had_visible_bytes = true;
        }

        if had_visible_bytes && search.is_active() {
            search.recompute(term);
        }
    }

    // Drain any listener-collected events AFTER releasing `SessionInner` lock.
    {
        let mut pending = meta.pending_events.lock();
        out_events.extend(pending.drain(..));
    }

    if had_visible_bytes || !out_events.is_empty() {
        revision.fetch_add(1, Ordering::Relaxed);
    }
    if had_visible_bytes {
        out_events.push(TermWakeupEvent::Output(pane_id));
    }

    out_events
}

fn to_alacritty_config(options: &SessionOptions) -> AlacrittyConfig {
    let shape = match options.cursor_style {
        ConfigCursorStyle::Bar => VteCursorShape::Beam,
        ConfigCursorStyle::Block => VteCursorShape::Block,
        ConfigCursorStyle::Underline => VteCursorShape::Underline,
    };
    AlacrittyConfig {
        scrolling_history: options.scrollback_lines,
        default_cursor_style: VteCursorStyle {
            shape,
            blinking: options.cursor_blink,
        },
        vi_mode_cursor_style: None,
        semantic_escape_chars: options.semantic_escape_chars.clone(),
        kitty_keyboard: true,
        osc52: Osc52::OnlyCopy,
    }
}

fn resolve_theme_color_index(theme: &ThemePalette, index: usize) -> lovely_config::ColorRgb {
    if index < 256 {
        theme.ansi.resolve_256(index as u8)
    } else if index == NamedColor::Foreground as usize
        || index == NamedColor::BrightForeground as usize
        || index == NamedColor::DimForeground as usize
    {
        theme.terminal_fg
    } else if index == NamedColor::Background as usize {
        theme.terminal_bg
    } else if index == NamedColor::Cursor as usize {
        theme.cursor
    } else {
        theme.terminal_fg
    }
}

fn scroll_line_to_viewport_top<T: EventListener>(term: &mut Term<T>, grid_line: Line) {
    let history = term.grid().history_size() as i32;
    let cur_offset = term.grid().display_offset() as i32;
    let target_offset = (-grid_line.0).clamp(0, history);
    let delta = target_offset - cur_offset;
    if delta != 0 {
        term.scroll_display(Scroll::Delta(delta));
    }
}
