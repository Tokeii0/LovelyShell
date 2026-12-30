//! Live Windows ConPTY + headless `TerminalSession` engine.
//!
//! Combines `alacritty_terminal 0.26.0`, `vte 0.15.0`, `portable-pty 0.9.0`,
//! streaming OSC 133/7/633 interception, search, log highlighting, and deadlock-free
//! Windows ConPTY teardown.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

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
use parking_lot::{Mutex, RwLock};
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
    meta: SessionSharedMeta,
}

impl EventListener for SessionEventListener {
    fn send_event(&self, event: AlacrittyEvent) {
        match event {
            AlacrittyEvent::PtyWrite(text) => {
                // Mandatory on Windows ConPTY (`PSUEDOCONSOLE_INHERIT_CURSOR` emits `\x1b[6n`).
                if let Some(ref tx) = self.writer_tx {
                    let _ = tx.send(WriterMsg::Bytes(text.into_bytes()));
                }
            }
            AlacrittyEvent::ColorRequest(index, formatter) => {
                if let Some(ref tx) = self.writer_tx {
                    let theme = self.meta.theme.read();
                    let rgb = resolve_theme_color_index(&theme, index);
                    let reply = formatter(VteRgb {
                        r: rgb.r,
                        g: rgb.g,
                        b: rgb.b,
                    });
                    let _ = tx.send(WriterMsg::Bytes(reply.into_bytes()));
                }
            }
            AlacrittyEvent::TextAreaSizeRequest(formatter) => {
                if let Some(ref tx) = self.writer_tx {
                    let ws = *self.meta.window_size.read();
                    let reply = formatter(ws);
                    let _ = tx.send(WriterMsg::Bytes(reply.into_bytes()));
                }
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
}

struct LivePty {
    master: Option<Box<dyn MasterPty + Send>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    writer_tx: mpsc::Sender<WriterMsg>,
    reader_join: Option<JoinHandle<()>>,
    writer_join: Option<JoinHandle<()>>,
}

/// Complete terminal session handle (supports both live Windows ConPTY and headless test mode).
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
        let pair = pty_system
            .openpty(pty_size)
            .context("openpty failed on Windows ConPTY")?;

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

        // CRITICAL on Windows ConPTY: drop slave immediately so `Inner` drops cleanly with master!
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .context("failed to clone PTY reader")?;
        let writer = pair
            .master
            .take_writer()
            .context("failed to take PTY writer")?;

        let (writer_tx, writer_rx) = mpsc::channel::<WriterMsg>();
        let writer_join = thread::Builder::new()
            .name(format!("lovely-pty-writer-{}", &pane_id.0.to_string()[..8]))
            .spawn(move || run_pty_writer(writer, writer_rx))
            .ok();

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

        let listener = SessionEventListener {
            pane_id,
            writer_tx: Some(writer_tx.clone()),
            meta: meta.clone(),
        };

        let mut tracker = CommandTracker::new(options.scrollback_lines);
        tracker.set_initial_cwd(launch.cwd.clone());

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
        }));

        let revision = Arc::new(AtomicU64::new(1));
        let exited = Arc::new(AtomicBool::new(false));
        let exit_code = Arc::new(Mutex::new(None));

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
                    child,
                    reader_inner,
                    reader_meta,
                    reader_rev,
                    reader_exited,
                    reader_exit_code,
                    reader_cb,
                );
            })
            .ok();

        Ok(Self {
            pane_id,
            inner,
            meta,
            writer_tx: Some(writer_tx.clone()),
            live: Mutex::new(Some(LivePty {
                master: Some(pair.master),
                killer,
                writer_tx,
                reader_join,
                writer_join,
            })),
            wakeup_cb: Some(wakeup_cb),
            revision,
            exited,
            exit_code,
            headless_written: Arc::new(Mutex::new(Vec::new())),
        })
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

        let listener = SessionEventListener {
            pane_id,
            writer_tx: None,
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
            headless_written: Arc::new(Mutex::new(Vec::new())),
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
            let _ = tx.send(WriterMsg::Bytes(bytes.to_vec()));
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
        {
            let mut ws = self.meta.window_size.write();
            ws.num_cols = dims.columns as u16;
            ws.num_lines = dims.screen_lines as u16;
        }
        if let Some(ref live) = *self.live.lock()
            && let Some(ref master) = live.master
        {
            let ws = *self.meta.window_size.read();
            let _ = master.resize(PtySize {
                rows: dims.screen_lines as u16,
                cols: dims.columns as u16,
                pixel_width: ws.cell_width,
                pixel_height: ws.cell_height,
            });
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
    pub fn scroll_display(&self, delta_lines: i32) {
        self.inner
            .lock()
            .term
            .scroll_display(Scroll::Delta(delta_lines));
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    pub fn scroll_page_up(&self) {
        self.inner.lock().term.scroll_display(Scroll::PageUp);
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    pub fn scroll_page_down(&self) {
        self.inner.lock().term.scroll_display(Scroll::PageDown);
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    pub fn scroll_to_top(&self) {
        self.inner.lock().term.scroll_display(Scroll::Top);
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    pub fn scroll_to_bottom(&self) {
        self.inner.lock().term.scroll_display(Scroll::Bottom);
        self.revision.fetch_add(1, Ordering::Relaxed);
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

        let mut cells = vec![RenderCell::default(); rows * cols];

        for indexed in content.display_iter {
            let Some(vp) = point_to_viewport(display_offset, indexed.point) else {
                continue;
            };
            if vp.line >= rows || vp.column.0 >= cols {
                continue;
            }

            let cell = indexed.cell;
            let selected = selection
                .as_ref()
                .is_some_and(|sel| sel.contains_cell(&indexed, cursor_raw.point, cursor_raw.shape));
            let (search_match, search_current) = inner
                .search
                .cell_match_state(indexed.point.line.0, indexed.point.column.0);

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

        // Apply live log highlighting ONLY on primary screen (never pollute full-screen TUIs!).
        if !mode.alt_screen && inner.log_highlight_enabled && !inner.highlighter.is_empty() {
            for r in 0..rows {
                let start = r * cols;
                inner
                    .highlighter
                    .highlight_row_cells(&mut cells[start..start + cols]);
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
/// 1. Tell writer thread to drop `Box<dyn Write>` (closes `conin`).
/// 2. Kill child process (ignoring `portable-pty 0.9.0` `WinChildKiller::kill()` inverted `os error 0` bug).
/// 3. Drop `master` (`ClosePseudoConsole`) WHILE reader thread is STILL draining `conout`!
/// 4. Reader sees EOF (`Ok(0)`) and exits cleanly; join both threads.
fn teardown_live_pty(mut live: LivePty, join_threads: bool) {
    let _ = live.writer_tx.send(WriterMsg::Shutdown);
    // Ignore inverted error return from `portable-pty 0.9.0`'s `WinChildKiller::kill()`.
    let _ = live.killer.kill();
    // Drop `ConPtyMasterPty` -> `ClosePseudoConsole` while reader thread is STILL running!
    drop(live.master.take());

    if join_threads {
        if let Some(w) = live.writer_join.take() {
            let _ = w.join();
        }
        if let Some(r) = live.reader_join.take() {
            let _ = r.join();
        }
    }
}

fn run_pty_writer(mut writer: Box<dyn Write + Send>, rx: mpsc::Receiver<WriterMsg>) {
    while let Ok(msg) = rx.recv() {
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
    // `writer` drops here, closing `conin`.
}

#[allow(clippy::too_many_arguments)]
fn run_pty_reader(
    pane_id: PaneId,
    mut reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    inner: Arc<Mutex<SessionInner>>,
    meta: SessionSharedMeta,
    revision: Arc<AtomicU64>,
    exited: Arc<AtomicBool>,
    exit_code_slot: Arc<Mutex<Option<u32>>>,
    wakeup_cb: TermWakeupCallback,
) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let events = process_pty_chunk(pane_id, &buf[..n], &inner, &meta, &revision);
                for ev in events {
                    wakeup_cb(ev);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    // Collect child exit code without hanging indefinitely if process already vanished.
    let code = child
        .try_wait()
        .ok()
        .flatten()
        .or_else(|| child.wait().ok())
        .map(|st| st.exit_code());
    *exit_code_slot.lock() = code;
    exited.store(true, Ordering::Release);
    revision.fetch_add(1, Ordering::Relaxed);
    wakeup_cb(TermWakeupEvent::Exited {
        pane_id,
        exit_code: code,
    });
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
        kitty_keyboard: false,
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
