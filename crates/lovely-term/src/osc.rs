//! 7-bit streaming OSC 133 / OSC 7 / OSC 633 interceptor and semantic command tracker.
//!
//! Strictly parses 7-bit `ESC ]` (`0x1B 0x5D`) framing terminated by `BEL` (`0x07`) or
//! `ST` (`ESC \`). Never treats 8-bit `0x9C` / `0x9D` as C1 controls because those bytes
//! appear frequently inside UTF-8 CJK multibyte characters (e.g. `本`, `来`, `机`, `未`).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Maximum payload size accepted inside a single tracked OSC sequence (64 KiB).
const MAX_OSC_PAYLOAD_BYTES: usize = 64 * 1024;

/// Maximum captured output size stored per command record (64 KiB).
pub const MAX_CAPTURED_OUTPUT_BYTES: usize = 64 * 1024;

/// Maximum number of retained command records per terminal session.
const DEFAULT_MAX_RECORDS: usize = 500;

/// Semantic shell integration event extracted from the raw PTY byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    /// `OSC 133;A` / `OSC 633;A` — prompt start.
    PromptStart,
    /// `OSC 133;B` / `OSC 633;B` — prompt end / command input start.
    PromptEnd,
    /// `OSC 133;C` / `OSC 633;C` — command execution & output start.
    CommandStart,
    /// `OSC 133;D[;<exit_code>]` / `OSC 633;D[;<exit_code>]` — command finished.
    CommandEnd { exit_code: Option<i32> },
    /// `OSC 633;E;<escaped_cmd>` — explicit command text reported by shell.
    CommandLine(String),
    /// `OSC 7;file://...` or `OSC 633;P;Cwd=...` — working directory update.
    Cwd(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    SawEsc,
    OscCode,
    OscTracked,
    OscTrackedEsc,
}

/// Ordered stream item emitted by [`OscInterceptor::feed_segments`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscSegment<'a> {
    /// Raw VT bytes to feed immediately into `vte::ansi::Processor::advance`.
    Bytes(&'a [u8]),
    /// A tracked OSC 133 / OSC 7 / OSC 633 event completed at this exact stream position.
    Osc(OscEvent),
}

/// Streaming byte-level interceptor that splits PTY chunks at tracked OSC 133/7/633
/// boundaries so the VT emulator advances to the exact cursor row before each event.
#[derive(Debug, Clone)]
pub struct OscInterceptor {
    state: ParserState,
    pending: Vec<u8>,
    code: u16,
    payload: Vec<u8>,
}

impl Default for OscInterceptor {
    fn default() -> Self {
        Self::new()
    }
}

impl OscInterceptor {
    pub fn new() -> Self {
        Self {
            state: ParserState::Ground,
            pending: Vec::with_capacity(16),
            code: 0,
            payload: Vec::with_capacity(256),
        }
    }

    /// Feed a raw PTY byte chunk into a single ordered callback receiving [`OscSegment`]s.
    ///
    /// Using a single callback lets callers borrow `&mut Term` and `&mut CommandTracker`
    /// together across both byte-advance and OSC-handling branches without double-borrow conflicts.
    pub fn feed_segments<F>(&mut self, chunk: &[u8], mut on_segment: F)
    where
        F: FnMut(OscSegment<'_>),
    {
        let mut i = 0;
        while i < chunk.len() {
            match self.state {
                ParserState::Ground => {
                    if let Some(rel) = chunk[i..].iter().position(|&b| b == 0x1B) {
                        if rel > 0 {
                            on_segment(OscSegment::Bytes(&chunk[i..i + rel]));
                        }
                        self.pending.clear();
                        self.pending.push(0x1B);
                        self.state = ParserState::SawEsc;
                        i += rel + 1;
                    } else {
                        on_segment(OscSegment::Bytes(&chunk[i..]));
                        break;
                    }
                }
                ParserState::SawEsc => {
                    let b = chunk[i];
                    if b == b']' {
                        self.pending.push(b']');
                        self.code = 0;
                        self.state = ParserState::OscCode;
                        i += 1;
                    } else {
                        on_segment(OscSegment::Bytes(&self.pending));
                        self.pending.clear();
                        self.state = ParserState::Ground;
                        // Re-process `b` in Ground state (may be another 0x1B or CSI '[').
                    }
                }
                ParserState::OscCode => {
                    let b = chunk[i];
                    if b.is_ascii_digit() && self.pending.len() < 8 {
                        self.code = self
                            .code
                            .saturating_mul(10)
                            .saturating_add(u16::from(b - b'0'));
                        self.pending.push(b);
                        i += 1;
                    } else if b == b';'
                        && self.pending.len() > 2
                        && matches!(self.code, 7 | 133 | 633)
                    {
                        // Tracked OSC confirmed; drop prefix (ignored by vte anyway).
                        self.pending.clear();
                        self.payload.clear();
                        self.state = ParserState::OscTracked;
                        i += 1;
                    } else {
                        // Non-tracked OSC (e.g. OSC 0/2/4/8/10/11/52) or invalid: pass through.
                        on_segment(OscSegment::Bytes(&self.pending));
                        self.pending.clear();
                        self.state = ParserState::Ground;
                        // Re-process `b` in Ground state.
                    }
                }
                ParserState::OscTracked => {
                    let b = chunk[i];
                    match b {
                        0x07 => {
                            if let Some(ev) = parse_tracked_osc(self.code, &self.payload) {
                                on_segment(OscSegment::Osc(ev));
                            }
                            self.payload.clear();
                            self.state = ParserState::Ground;
                            i += 1;
                        }
                        0x1B => {
                            self.state = ParserState::OscTrackedEsc;
                            i += 1;
                        }
                        0x18 | 0x1A => {
                            // CAN / SUB aborts the OSC sequence.
                            self.payload.clear();
                            self.state = ParserState::Ground;
                            on_segment(OscSegment::Bytes(&[b]));
                            i += 1;
                        }
                        _ => {
                            if self.payload.len() < MAX_OSC_PAYLOAD_BYTES {
                                self.payload.push(b);
                            }
                            i += 1;
                        }
                    }
                }
                ParserState::OscTrackedEsc => {
                    let b = chunk[i];
                    if b == b'\\' {
                        if let Some(ev) = parse_tracked_osc(self.code, &self.payload) {
                            on_segment(OscSegment::Osc(ev));
                        }
                        self.payload.clear();
                        self.state = ParserState::Ground;
                        i += 1;
                    } else {
                        // Interrupted OSC: discard incomplete payload and start new ESC sequence.
                        self.payload.clear();
                        self.pending.clear();
                        self.pending.push(0x1B);
                        self.state = ParserState::SawEsc;
                        // Re-process `b` in SawEsc state.
                    }
                }
            }
        }
    }

    /// Convenience wrapper splitting callbacks into separate `on_bytes` and `on_osc` closures.
    pub fn feed<FB, FO>(&mut self, chunk: &[u8], mut on_bytes: FB, mut on_osc: FO)
    where
        FB: FnMut(&[u8]),
        FO: FnMut(OscEvent),
    {
        self.feed_segments(chunk, |seg| match seg {
            OscSegment::Bytes(b) => on_bytes(b),
            OscSegment::Osc(ev) => on_osc(ev),
        });
    }

    /// Reset parser state (e.g. on full terminal reset).
    pub fn reset(&mut self) {
        self.state = ParserState::Ground;
        self.pending.clear();
        self.payload.clear();
        self.code = 0;
    }
}

fn parse_tracked_osc(code: u16, payload: &[u8]) -> Option<OscEvent> {
    let text = std::str::from_utf8(payload).ok()?;
    match code {
        7 => parse_osc7_cwd(text).map(OscEvent::Cwd),
        133 => parse_osc133(text),
        633 => parse_osc633(text),
        _ => None,
    }
}

fn parse_osc133(payload: &str) -> Option<OscEvent> {
    let mut parts = payload.split(';');
    let kind = parts.next()?.trim();
    match kind {
        "A" => Some(OscEvent::PromptStart),
        "B" => Some(OscEvent::PromptEnd),
        "C" => Some(OscEvent::CommandStart),
        "D" => {
            let exit_code = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<i32>().ok());
            Some(OscEvent::CommandEnd { exit_code })
        }
        _ => None,
    }
}

fn parse_osc633(payload: &str) -> Option<OscEvent> {
    let mut parts = payload.splitn(3, ';');
    let kind = parts.next()?.trim();
    match kind {
        "A" => Some(OscEvent::PromptStart),
        "B" => Some(OscEvent::PromptEnd),
        "C" => Some(OscEvent::CommandStart),
        "D" => {
            let exit_code = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<i32>().ok());
            Some(OscEvent::CommandEnd { exit_code })
        }
        "E" => {
            let raw_cmd = parts.next().unwrap_or_default();
            Some(OscEvent::CommandLine(unescape_osc633_e(raw_cmd)))
        }
        "P" => {
            let prop = parts.next()?;
            if let Some(cwd) = prop.strip_prefix("Cwd=") {
                let decoded = unescape_osc633_e(cwd);
                if !decoded.is_empty() {
                    return Some(OscEvent::Cwd(decoded));
                }
            }
            None
        }
        _ => None,
    }
}

/// Unescape VS Code OSC 633;E / 633;P payload (`\\` -> `\`, `\xNN` -> byte).
pub fn unescape_osc633_e(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                b'x' if i + 3 < bytes.len() => {
                    if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 2]), hex_val(bytes[i + 3])) {
                        out.push((hi << 4) | lo);
                        i += 4;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decode an `OSC 7` `file://host/path` URI into a clean Windows or POSIX directory path.
pub fn parse_osc7_cwd(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Strip case-insensitive `file://` prefix (ASCII-safe so multibyte UTF-8 never panics).
    let rest = if trimmed
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"file://"))
    {
        &trimmed[7..]
    } else if trimmed.starts_with('/') || is_windows_drive_prefix(trimmed) {
        return Some(normalize_cwd_path(trimmed));
    } else {
        return None;
    };

    // Split `<host>/<path>` (for `file:///C:/foo`, host is empty and path starts at `/C:/foo`).
    let slash_pos = rest.find('/')?;
    let raw_path = &rest[slash_pos..];
    let decoded = percent_decode_utf8(raw_path);
    let normalized = normalize_cwd_path(&decoded);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn normalize_cwd_path(path: &str) -> String {
    let mut s = path.trim().to_string();

    // `/C:/Users/foo` -> `C:\Users\foo`
    if s.starts_with('/') && s.len() >= 3 && is_windows_drive_prefix(&s[1..]) {
        s.remove(0);
    }

    if is_windows_drive_prefix(&s) {
        // Normalize drive letter uppercase & backslashes.
        let mut chars: Vec<char> = s.chars().collect();
        chars[0] = chars[0].to_ascii_uppercase();
        let mut win: String = chars
            .into_iter()
            .map(|c| if c == '/' { '\\' } else { c })
            .collect();
        if win.len() == 2 {
            win.push('\\');
        } else {
            while win.len() > 3 && win.ends_with('\\') {
                win.pop();
            }
        }
        return win;
    }

    // POSIX path (e.g. WSL `/home/user/proj`).
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

fn is_windows_drive_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Truncate UTF-8 text to at most `max_bytes`, keeping the trailing tail (most useful
/// for AI error diagnosis and stack traces) on a clean character boundary.
pub fn truncate_tail_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

/// A tracked semantic command block captured via OSC 133 / OSC 633.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRecord {
    pub id: u64,
    /// Monotonic absolute line index of `OSC 133;A` (used for gutter dot & jump).
    pub prompt_abs_line: i64,
    /// Absolute `(line, col)` of `OSC 133;B` (start of typed command input).
    pub prompt_end_point: Option<(i64, usize)>,
    /// Monotonic absolute line index where `OSC 133;C` fired.
    pub command_abs_line: Option<i64>,
    /// Monotonic absolute line index of the first output row.
    pub output_start_abs_line: Option<i64>,
    /// Monotonic absolute line index where `OSC 133;D` fired.
    pub output_end_abs_line: Option<i64>,
    /// Command line text (from `OSC 633;E` or extracted between `133;B` and `133;C`).
    pub command_text: String,
    /// Captured command output slice (capped at 64 KiB for copy-output & AI diagnosis).
    pub output_text: String,
    /// Working directory when the command ran.
    pub cwd: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub running: bool,
    #[serde(skip)]
    started_instant: Option<Instant>,
}

/// Side-effect returned when `CommandTracker` processes an [`OscEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandTrackerUpdate {
    CwdChanged(String),
    CommandStarted { id: u64, command: String },
    CommandFinished(CommandRecord),
}

/// Snapshot of scrollback anchor rows captured right before `vte::Processor::advance`
/// when the scrollback ring buffer is saturated (`history_size == max_scrollback`).
#[derive(Debug, Clone, Copy)]
pub struct ScrollAnchor {
    pub old_history: usize,
    pub alt_screen: bool,
    pub anchor_hashes: Option<[u64; 3]>,
}

/// Tracks monotonic scrollback line coordinates, CWD, and semantic [`CommandRecord`] history.
#[derive(Debug, Clone)]
pub struct CommandTracker {
    total_scrolled_lines: i64,
    max_scrollback: usize,
    max_records: usize,
    next_id: u64,
    records: Vec<CommandRecord>,
    current_cwd: Option<String>,
    shell_integration_active: bool,
    pending_command_line: Option<String>,
}

impl CommandTracker {
    pub fn new(max_scrollback: usize) -> Self {
        Self {
            total_scrolled_lines: 0,
            max_scrollback,
            max_records: DEFAULT_MAX_RECORDS,
            next_id: 1,
            records: Vec::new(),
            current_cwd: None,
            shell_integration_active: false,
            pending_command_line: None,
        }
    }

    pub fn set_max_scrollback(&mut self, max_scrollback: usize) {
        self.max_scrollback = max_scrollback;
    }

    pub fn set_initial_cwd(&mut self, cwd: Option<String>) {
        if self.current_cwd.is_none() {
            self.current_cwd = cwd;
        }
    }

    pub fn current_cwd(&self) -> Option<&str> {
        self.current_cwd.as_deref()
    }

    pub fn shell_integration_active(&self) -> bool {
        self.shell_integration_active
    }

    pub fn total_scrolled_lines(&self) -> i64 {
        self.total_scrolled_lines
    }

    pub fn records(&self) -> &[CommandRecord] {
        &self.records
    }

    pub fn latest_record(&self) -> Option<&CommandRecord> {
        self.records.last()
    }

    pub fn last_finished_record(&self) -> Option<&CommandRecord> {
        self.records
            .iter()
            .rev()
            .find(|r| !r.running && r.finished_at.is_some())
    }

    pub fn record_by_id(&self, id: u64) -> Option<&CommandRecord> {
        self.records.iter().find(|r| r.id == id)
    }

    pub fn copy_command_output(&self, id: u64) -> Option<&str> {
        self.record_by_id(id).map(|r| r.output_text.as_str())
    }

    /// Convert a live/scrollback `alacritty_terminal::index::Line` to a monotonic absolute line.
    #[inline]
    pub fn to_abs_line(&self, line: Line) -> i64 {
        self.total_scrolled_lines + i64::from(line.0)
    }

    /// Convert a monotonic absolute line back into a current grid `Line`, or `None` if evicted.
    #[inline]
    pub fn to_grid_line<T>(&self, abs_line: i64, term: &Term<T>) -> Option<Line> {
        let rel = abs_line - self.total_scrolled_lines;
        let line = Line(i32::try_from(rel).ok()?);
        if line >= term.topmost_line() && line <= term.bottommost_line() {
            Some(line)
        } else {
            None
        }
    }

    /// Capture pre-advance scrollback state so [`Self::after_advance`] can compute exact deltas
    /// even when scrollback is saturated at `max_scrollback`.
    pub fn before_advance<T>(&self, term: &Term<T>) -> ScrollAnchor {
        let alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
        let old_history = term.grid().history_size();
        let anchor_hashes = if !alt_screen && self.max_scrollback >= 3 && old_history >= self.max_scrollback
        {
            Some([
                hash_grid_row(term, Line(-1)),
                hash_grid_row(term, Line(-2)),
                hash_grid_row(term, Line(-3)),
            ])
        } else {
            None
        };
        ScrollAnchor {
            old_history,
            alt_screen,
            anchor_hashes,
        }
    }

    /// Update monotonic scroll counter after `vte::ansi::Processor::advance`.
    pub fn after_advance<T>(&mut self, anchor: ScrollAnchor, term: &Term<T>) {
        if anchor.alt_screen || term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let new_history = term.grid().history_size();
        if new_history == 0 && anchor.old_history > 0 {
            // Scrollback cleared (CSI 3 J or RIS): advance baseline past cleared history.
            self.total_scrolled_lines += anchor.old_history as i64;
            return;
        }

        if let Some(expected) = anchor.anchor_hashes
            && new_history >= self.max_scrollback
        {
            let max_search = new_history.saturating_sub(3).min(4096);
            for k in 0..=max_search {
                let l1 = Line(-1 - k as i32);
                let l2 = Line(-2 - k as i32);
                let l3 = Line(-3 - k as i32);
                if hash_grid_row(term, l1) == expected[0]
                    && hash_grid_row(term, l2) == expected[1]
                    && hash_grid_row(term, l3) == expected[2]
                {
                    self.total_scrolled_lines += k as i64;
                    return;
                }
            }
            // Extreme burst scrolled past entire search window.
            self.total_scrolled_lines += max_search as i64;
        } else if new_history != anchor.old_history {
            self.total_scrolled_lines += new_history as i64 - anchor.old_history as i64;
        }
    }

    /// Keep absolute lines synchronized when `Term::resize` pulls or pushes scrollback rows.
    pub fn on_resize(&mut self, old_history: usize, new_history: usize, alt_screen: bool) {
        if !alt_screen {
            self.total_scrolled_lines += new_history as i64 - old_history as i64;
        }
    }

    /// Process a parsed [`OscEvent`] at the exact terminal cursor position.
    pub fn handle_osc<T>(
        &mut self,
        event: OscEvent,
        term: &Term<T>,
    ) -> Option<CommandTrackerUpdate> {
        // CWD updates are still meaningful even if emitted during transitions.
        if let OscEvent::Cwd(cwd) = event {
            if self.current_cwd.as_deref() != Some(cwd.as_str()) {
                self.current_cwd = Some(cwd.clone());
                return Some(CommandTrackerUpdate::CwdChanged(cwd));
            }
            return None;
        }

        // Ignore OSC 133/633 markers while in full-screen alt-screen TUIs.
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }

        self.shell_integration_active = true;
        let cursor = term.grid().cursor.point;
        let cur_abs_line = self.to_abs_line(cursor.line);
        let cur_col = cursor.column.0;

        match event {
            OscEvent::Cwd(_) => unreachable!(),
            OscEvent::PromptStart => {
                // If an active command was interrupted without emitting D (e.g. Ctrl+C), close it.
                if let Some(last) = self.records.last_mut()
                    && last.running
                {
                    finalize_record(last, None, cur_abs_line, term, self.total_scrolled_lines);
                }

                // Idempotent against duplicate consecutive `133;A` (e.g. Starship + wrapper).
                if let Some(last) = self.records.last()
                    && !last.running
                    && last.finished_at.is_none()
                    && last.prompt_abs_line == cur_abs_line
                {
                    return None;
                }

                let id = self.next_id;
                self.next_id += 1;
                self.pending_command_line = None;
                self.records.push(CommandRecord {
                    id,
                    prompt_abs_line: cur_abs_line,
                    prompt_end_point: None,
                    command_abs_line: None,
                    output_start_abs_line: None,
                    output_end_abs_line: None,
                    command_text: String::new(),
                    output_text: String::new(),
                    cwd: self.current_cwd.clone(),
                    started_at: None,
                    finished_at: None,
                    duration_ms: None,
                    exit_code: None,
                    running: false,
                    started_instant: None,
                });
                if self.records.len() > self.max_records {
                    let excess = self.records.len() - self.max_records;
                    self.records.drain(0..excess);
                }
                None
            }
            OscEvent::PromptEnd => {
                if let Some(last) = self.records.last_mut()
                    && !last.running
                    && last.finished_at.is_none()
                {
                    last.prompt_end_point = Some((cur_abs_line, cur_col));
                }
                None
            }
            OscEvent::CommandLine(cmd) => {
                let cleaned = cmd.trim().to_string();
                if let Some(last) = self.records.last_mut()
                    && last.finished_at.is_none()
                {
                    last.command_text = cleaned.clone();
                } else {
                    self.pending_command_line = Some(cleaned);
                }
                None
            }
            OscEvent::CommandStart => {
                // Ensure a record exists even if a shell emitted C without A.
                let needs_new = match self.records.last() {
                    Some(last) => last.finished_at.is_some(),
                    None => true,
                };
                if needs_new {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.records.push(CommandRecord {
                        id,
                        prompt_abs_line: cur_abs_line,
                        prompt_end_point: None,
                        command_abs_line: None,
                        output_start_abs_line: None,
                        output_end_abs_line: None,
                        command_text: self.pending_command_line.take().unwrap_or_default(),
                        output_text: String::new(),
                        cwd: self.current_cwd.clone(),
                        started_at: None,
                        finished_at: None,
                        duration_ms: None,
                        exit_code: None,
                        running: false,
                        started_instant: None,
                    });
                }

                let total_scrolled = self.total_scrolled_lines;
                let cwd = self.current_cwd.clone();
                let pending_cmd = self.pending_command_line.take();
                let last = self.records.last_mut()?;
                if last.running {
                    // Idempotent duplicate `133;C`.
                    return None;
                }

                if last.command_text.is_empty()
                    && let Some(cmd) = pending_cmd
                {
                    last.command_text = cmd;
                }
                if last.command_text.is_empty()
                    && let Some((b_line, b_col)) = last.prompt_end_point
                {
                    let start_rel = b_line - total_scrolled;
                    if let Ok(start_i32) = i32::try_from(start_rel) {
                        let start = Point::new(
                            Line(start_i32).max(term.topmost_line()),
                            Column(b_col.min(term.last_column().0)),
                        );
                        let end = Point::new(cursor.line, term.last_column());
                        if start <= end {
                            let extracted = term.bounds_to_string(start, end);
                            last.command_text = extracted.trim().to_string();
                        }
                    }
                }

                last.command_abs_line = Some(cur_abs_line);
                // Output usually begins on the line right after the submitted command prompt line,
                // or on `cur_abs_line` if `133;C` was emitted after the newline.
                let output_start = if cursor.column.0 == 0 {
                    cur_abs_line
                } else {
                    cur_abs_line + 1
                };
                last.output_start_abs_line = Some(output_start);
                last.cwd = cwd;
                last.started_at = Some(Utc::now());
                last.started_instant = Some(Instant::now());
                last.running = true;

                Some(CommandTrackerUpdate::CommandStarted {
                    id: last.id,
                    command: last.command_text.clone(),
                })
            }
            OscEvent::CommandEnd { exit_code } => {
                let total_scrolled = self.total_scrolled_lines;
                let last = self.records.last_mut()?;
                if !last.running {
                    // Ignore duplicate `133;D` or empty-Enter `133;D` with no executed command.
                    return None;
                }
                finalize_record(last, exit_code, cur_abs_line, term, total_scrolled);
                Some(CommandTrackerUpdate::CommandFinished(last.clone()))
            }
        }
    }

    /// Find the previous command prompt line strictly above the current viewport top.
    pub fn prev_command_grid_line<T>(&self, term: &Term<T>) -> Option<Line> {
        let viewport_top = Line(-(term.grid().display_offset() as i32));
        self.records
            .iter()
            .rev()
            .filter_map(|r| self.to_grid_line(r.prompt_abs_line, term))
            .find(|&line| line < viewport_top)
    }

    /// Find the next command prompt line strictly below the current viewport top.
    pub fn next_command_grid_line<T>(&self, term: &Term<T>) -> Option<Line> {
        let viewport_top = Line(-(term.grid().display_offset() as i32));
        self.records
            .iter()
            .filter_map(|r| self.to_grid_line(r.prompt_abs_line, term))
            .find(|&line| line > viewport_top)
    }
}

fn finalize_record<T>(
    rec: &mut CommandRecord,
    exit_code: Option<i32>,
    cur_abs_line: i64,
    term: &Term<T>,
    total_scrolled: i64,
) {
    rec.running = false;
    rec.exit_code = exit_code;
    rec.finished_at = Some(Utc::now());
    rec.duration_ms = rec
        .started_instant
        .map(|t| t.elapsed().as_millis() as u64);
    rec.output_end_abs_line = Some(cur_abs_line);

    if let Some(start_abs) = rec.output_start_abs_line {
        let end_abs = cur_abs_line.saturating_sub(1);
        if end_abs >= start_abs {
            let start_rel = (start_abs - total_scrolled)
                .clamp(i64::from(term.topmost_line().0), i64::from(term.bottommost_line().0));
            let end_rel = (end_abs - total_scrolled)
                .clamp(i64::from(term.topmost_line().0), i64::from(term.bottommost_line().0));
            if end_rel >= start_rel {
                let start_pt = Point::new(Line(start_rel as i32), Column(0));
                let end_pt = Point::new(Line(end_rel as i32), term.last_column());
                let raw_out = term.bounds_to_string(start_pt, end_pt);
                rec.output_text =
                    truncate_tail_utf8(raw_out.trim_end_matches(['\r', '\n']), MAX_CAPTURED_OUTPUT_BYTES);
            }
        }
    }
}

fn hash_grid_row<T>(term: &Term<T>, line: Line) -> u64 {
    let mut hasher = DefaultHasher::new();
    let row = &term.grid()[line];
    for col in 0..row.len() {
        let cell = &row[Column(col)];
        cell.c.hash(&mut hasher);
        cell.flags.bits().hash(&mut hasher);
    }
    hasher.finish()
}
