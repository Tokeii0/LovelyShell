//! High-FPS CPUI 0.4.3 monospace terminal canvas renderer and input controller.
//!
//! Declares a [`cpui::CustomArea`] in `App::ui` via [`render_terminal_pane_slot`] and paints
//! directly onto [`cpui::Frame`] in `App::paint` via [`paint_terminal_pane`], utilizing CPUI's
//! built-in `cell_ascii_run` / `cell_char` / `cell_char_in` / `cell_sequence` / `cell_text`
//! routines with pixel-snapped HiDPI monospace metrics.

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpui::{
    CellSpan, Color, CursorIcon, FillRule, Font, Frame, Key, KeyCode as CpuiKeyCode, LineCap,
    LineJoin, Mods, Path, Rect, Shortcut, Sizing, StrokeStyle, Ui,
};
use lovely_config::{CursorStyle, ThemePalette};
use lovely_term::{
    CellStyleFlags, CursorKind, DetectedLink, GutterCommandStatus, InputModifiers, LinkTarget,
    MouseAction, MouseButton, PaneId, SelectionType, Side, TermKey, TerminalSession,
    TerminalSnapshot, detect_link_at, encode_alternate_scroll, encode_key, encode_mouse_sgr,
};

use crate::model::{TerminalPaneAction, TerminalPaneMeta};
use crate::theme_bridge::{UiTokens, mono_font_for, rgb_to_cpui, rgba_to_cpui};

/// Width reserved on the left of primary-screen rows for OSC 133 command status dots.
pub const GUTTER_WIDTH: f32 = 18.0;

/// Width reserved on the right edge for the subtle scrollback thumb.
pub const SCROLLBAR_WIDTH: f32 = 6.0;

/// Invisible right-edge pointer hit strip width (logical px) for easy scrollbar grabbing.
pub const SCROLLBAR_HIT_WIDTH: f32 = 14.0;

/// Minimum scrollbar thumb height (logical px) so long scrollback buffers remain easy to grab.
pub const SCROLLBAR_MIN_THUMB_H: f32 = 26.0;

/// Standard terminal cursor blink half-period.
pub const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);

/// Computed scrollbar track and thumb geometry shared identically by hit-testing and painting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarGeometry {
    pub hit_rect: Rect,
    pub track_y: f32,
    pub track_h: f32,
    pub thumb_y: f32,
    pub thumb_h: f32,
    pub max_travel: f32,
    pub history_size: usize,
}

impl ScrollbarGeometry {
    /// Map a desired thumb top Y coordinate (`py - grab_offset_y`) into a clamped `display_offset`.
    pub fn display_offset_for_thumb_top(&self, thumb_top: f32) -> usize {
        if self.history_size == 0 || self.max_travel <= 0.001 {
            return 0;
        }
        let clamped = thumb_top.clamp(self.track_y, self.track_y + self.max_travel);
        let frac_from_top = ((clamped - self.track_y) / self.max_travel).clamp(0.0, 1.0);
        ((1.0 - frac_from_top) * self.history_size as f32).round() as usize
    }
}

/// Compute interactive right-edge scrollbar geometry for `rect`, returning `None` when no
/// scrollback exists or the pane is too small.
pub fn compute_scrollbar_geometry(
    rect: Rect,
    history_size: usize,
    rows: usize,
    display_offset: usize,
) -> Option<ScrollbarGeometry> {
    if history_size == 0 || rows == 0 || rect.w <= SCROLLBAR_HIT_WIDTH || rect.h <= 12.0 {
        return None;
    }
    let track_y = rect.y + 4.0;
    let track_h = (rect.h - 8.0).max(16.0);
    let total = (history_size + rows) as f32;
    let min_thumb = SCROLLBAR_MIN_THUMB_H.min(track_h);
    let thumb_h = ((rows as f32 / total) * track_h).clamp(min_thumb, track_h);
    let max_travel = (track_h - thumb_h).max(0.0);
    // `display_offset == 0` is live bottom (`1.0`); `display_offset == history_size` is top (`0.0`).
    let frac_from_top =
        1.0 - (display_offset.min(history_size) as f32 / history_size as f32).clamp(0.0, 1.0);
    let thumb_y = track_y + max_travel * frac_from_top;
    let hit_w = SCROLLBAR_HIT_WIDTH.min(rect.w);
    let hit_rect = Rect::new(rect.x + rect.w - hit_w, rect.y, hit_w, rect.h);
    Some(ScrollbarGeometry {
        hit_rect,
        track_y,
        track_h,
        thumb_y,
        thumb_h,
        max_travel,
        history_size,
    })
}

/// Convert a CPUI vertical wheel/trackpad scroll delta (`scroll_px > 0` = scroll down) into
/// terminal lines down, scaling proportionally across multi-notch wheel spins while preserving
/// smooth sub-line accumulation for precision trackpads.
pub fn compute_wheel_lines_down(
    scroll_px: f32,
    scroll_notches: bool,
    line_h: f32,
    accumulator: &mut f32,
) -> i32 {
    if !scroll_px.is_finite() || scroll_px.abs() <= 0.01 {
        return 0;
    }
    if scroll_notches {
        // On Windows, CPUI scales each discrete wheel notch by `SPI_GETWHEELSCROLLLINES * ui_line_h`
        // (~54px for 1 notch = 3 lines). Dividing proportionally preserves 3 lines per single notch
        // and scales smoothly on fast multi-notch wheel flicks instead of hard-capping at +-3.
        let step = (line_h * 0.85).clamp(12.0, 22.0);
        let raw = (scroll_px / step).round() as i32;
        let clamped = raw.clamp(-36, 36);
        if clamped == 0 {
            if scroll_px > 0.0 { 1 } else { -1 }
        } else {
            clamped
        }
    } else {
        *accumulator += scroll_px;
        let step = line_h.max(12.0);
        let delta = (*accumulator / step).trunc() as i32;
        *accumulator -= delta as f32 * step;
        delta.clamp(-48, 48)
    }
}

/// Decoupled software wallpaper backdrop passed from the host window to terminal panes.
///
/// Holds a shared RGBA8 pixel buffer aligned to `origin_logical` at `scale`, allowing
/// arbitrary split panes to blit seamlessly aligned sub-rectangles with zero per-pane copies.
#[derive(Clone)]
pub struct WallpaperBackdrop {
    pub rgba: Arc<[u8]>,
    pub width_px: u32,
    pub height_px: u32,
    pub origin_logical: (f32, f32),
    pub scale: f32,
    /// Scrim/tint drawn over the wallpaper inside the terminal pane to guarantee text legibility.
    pub tint: Color,
    pub revision: u64,
}

impl fmt::Debug for WallpaperBackdrop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WallpaperBackdrop")
            .field("rgba_len", &self.rgba.len())
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("origin_logical", &self.origin_logical)
            .field("scale", &self.scale)
            .field("tint", &self.tint)
            .field("revision", &self.revision)
            .finish()
    }
}

/// Per-pane mutable UI interaction state held across frames.
#[derive(Debug, Clone)]
pub struct TerminalViewState {
    pub local_revision: u64,
    pub last_font_revision: u64,
    pub cell_w: f32,
    pub cell_h: f32,
    pub baseline_offset: f32,
    pub last_cols: u16,
    pub last_rows: u16,
    pub hovered_link: Option<DetectedLink>,
    pub hovered_link_row: Option<usize>,
    pub hovered_gutter_row: Option<usize>,
    pub dragging_selection: bool,
    pub drag_selection_type: SelectionType,
    pub last_mouse_cell: Option<(usize, usize)>,
    pub mouse_button_down: Option<MouseButton>,
    pub scroll_accumulator: f32,
    pub scrollbar_hovered: bool,
    pub scrollbar_dragging: bool,
    pub scrollbar_grab_offset_y: f32,
    pub cursor_blink_visible: bool,
    pub last_blink_toggle: Option<Instant>,
    pub ime_preedit: String,
    pub ime_preedit_cursor: Option<(usize, usize)>,
    /// Set to `true` by the host controller to move CPUI keyboard focus onto this pane.
    pub wants_focus: bool,
    /// Optional headless test override simulating `Alt` held during pointer events.
    pub test_alt_override: bool,
    last_rect: Rect,
    last_hovered: bool,
    cached_snapshot: Option<(u64, Arc<TerminalSnapshot>)>,
}

impl Default for TerminalViewState {
    fn default() -> Self {
        Self {
            local_revision: 1,
            last_font_revision: 0,
            cell_w: 8.0,
            cell_h: 18.0,
            baseline_offset: 13.5,
            last_cols: 0,
            last_rows: 0,
            hovered_link: None,
            hovered_link_row: None,
            hovered_gutter_row: None,
            dragging_selection: false,
            drag_selection_type: SelectionType::Simple,
            last_mouse_cell: None,
            mouse_button_down: None,
            scroll_accumulator: 0.0,
            scrollbar_hovered: false,
            scrollbar_dragging: false,
            scrollbar_grab_offset_y: 0.0,
            cursor_blink_visible: true,
            last_blink_toggle: None,
            ime_preedit: String::new(),
            ime_preedit_cursor: None,
            wants_focus: false,
            test_alt_override: false,
            last_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            last_hovered: false,
            cached_snapshot: None,
        }
    }
}

impl TerminalViewState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Increment local UI revision so CPUI repaints this pane's `CustomArea`.
    #[inline]
    pub fn bump_revision(&mut self) {
        self.local_revision = self.local_revision.wrapping_add(1);
    }

    /// Reset cursor blink to solid visible (called on keyboard activity).
    pub fn reset_cursor_blink(&mut self) {
        if !self.cursor_blink_visible {
            self.cursor_blink_visible = true;
            self.bump_revision();
        }
        self.last_blink_toggle = Some(Instant::now());
    }

    /// Return cached `Arc<TerminalSnapshot>` when `session.revision()` is unchanged,
    /// avoiding `Term` locking, grid copying, and regex highlight scans on idle/hover frames.
    pub fn get_or_refresh_snapshot(&mut self, session: &TerminalSession) -> Arc<TerminalSnapshot> {
        let rev = session.revision();
        if let Some((cached_rev, ref snap)) = self.cached_snapshot
            && cached_rev == rev
        {
            return Arc::clone(snap);
        }
        self.refresh_snapshot_now(session)
    }

    /// Force-refresh cached snapshot right after a synchronous scroll mutation on `session`.
    fn refresh_snapshot_now(&mut self, session: &TerminalSession) -> Arc<TerminalSnapshot> {
        let fresh = Arc::new(session.snapshot());
        self.cached_snapshot = Some((fresh.revision, Arc::clone(&fresh)));
        fresh
    }

    fn compute_area_revision(
        &self,
        snapshot_rev: u64,
        font_rev: u64,
        meta: &TerminalPaneMeta,
        palette_id: &str,
        cursor_style: CursorStyle,
        wallpaper: Option<&WallpaperBackdrop>,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        snapshot_rev.hash(&mut h);
        font_rev.hash(&mut h);
        meta.revision.hash(&mut h);
        self.local_revision.hash(&mut h);
        meta.focused.hash(&mut h);
        self.cursor_blink_visible.hash(&mut h);
        self.scrollbar_hovered.hash(&mut h);
        self.scrollbar_dragging.hash(&mut h);
        meta.font_family.hash(&mut h);
        meta.font_size.to_bits().hash(&mut h);
        meta.line_height.to_bits().hash(&mut h);
        meta.padding_x.to_bits().hash(&mut h);
        meta.padding_y.to_bits().hash(&mut h);
        meta.inactive_dim.to_bits().hash(&mut h);
        palette_id.hash(&mut h);
        (cursor_style as u8).hash(&mut h);
        self.hovered_gutter_row.hash(&mut h);
        self.hovered_link_row.hash(&mut h);
        self.hovered_link
            .as_ref()
            .map(|l| (l.start_col, l.end_col))
            .hash(&mut h);
        self.ime_preedit.hash(&mut h);
        self.ime_preedit_cursor.hash(&mut h);
        match wallpaper {
            Some(wp) => {
                true.hash(&mut h);
                wp.revision.hash(&mut h);
                wp.width_px.hash(&mut h);
                wp.height_px.hash(&mut h);
                wp.origin_logical.0.to_bits().hash(&mut h);
                wp.origin_logical.1.to_bits().hash(&mut h);
                wp.scale.to_bits().hash(&mut h);
                wp.tint.r.to_bits().hash(&mut h);
                wp.tint.g.to_bits().hash(&mut h);
                wp.tint.b.to_bits().hash(&mut h);
                wp.tint.a.to_bits().hash(&mut h);
            }
            None => {
                false.hash(&mut h);
            }
        }
        h.finish()
    }
}

/// Self-contained per-frame paint payload passed from `App::ui` to `App::paint`.
#[derive(Debug, Clone)]
pub struct PanePaintJob {
    pub tag: u32,
    pub pane_id: PaneId,
    pub snapshot: Arc<TerminalSnapshot>,
    pub palette: Arc<ThemePalette>,
    pub tokens: UiTokens,
    pub mono_font: Font,
    pub line_height_mult: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub cursor_style: CursorStyle,
    pub cursor_visible: bool,
    pub focused: bool,
    pub inactive_dim: f32,
    pub hovered_link: Option<(usize, DetectedLink)>,
    pub hovered_gutter_row: Option<usize>,
    pub scrollbar_hovered: bool,
    pub scrollbar_dragging: bool,
    pub ime_preedit: String,
    pub ime_preedit_cursor: Option<(usize, usize)>,
    pub wallpaper: Option<WallpaperBackdrop>,
}

/// Declare a terminal pane's interactive [`cpui::CustomArea`], process keyboard/IME/mouse events,
/// emit [`TerminalPaneAction`]s, and return a [`PanePaintJob`] for `App::paint`.
#[allow(clippy::too_many_arguments)]
pub fn render_terminal_pane_slot(
    ui: &mut Ui<'_>,
    meta: &TerminalPaneMeta,
    session: &TerminalSession,
    state: &mut TerminalViewState,
    tokens: &UiTokens,
    palette: &Arc<ThemePalette>,
    cursor_style: CursorStyle,
    input_blocked: bool,
    wallpaper: Option<&WallpaperBackdrop>,
) -> (Vec<TerminalPaneAction>, PanePaintJob) {
    let mut actions = Vec::new();
    let pane_id = meta.pane_id;

    // 1. Detect live runtime `FontSystem` updates (e.g. arbitrary Windows system font switches)
    //    and measure pixel-snapped monospace cell metrics.
    let font_rev = ui.font_system().revision();
    if font_rev != state.last_font_revision {
        state.last_font_revision = font_rev;
        state.bump_revision();
    }

    let scale = ui.scale_factor().max(0.5);
    let mono_font = mono_font_for(&meta.font_family, meta.font_size);
    let metrics = ui.font_system().metrics(mono_font).on_pixel_grid(scale);
    let cell_w = metrics.cell.max(4.0);
    let base_h = (metrics.ascent + metrics.descent).max(meta.font_size);
    let line_mult = meta.line_height.clamp(1.0, 2.4);
    let line_h = ((base_h * line_mult * scale).round().max(1.0)) / scale;
    let baseline_offset = metrics.ascent + (line_h - (metrics.ascent + metrics.descent)).max(0.0) * 0.5;

    state.cell_w = cell_w;
    state.cell_h = line_h;
    state.baseline_offset = baseline_offset;

    // 2. Cursor blink phase (zero-polling timer via `ui.request_repaint_after`).
    if meta.focused && meta.cursor_blink && !input_blocked {
        let now = Instant::now();
        match state.last_blink_toggle {
            None => {
                state.last_blink_toggle = Some(now);
                state.cursor_blink_visible = true;
            }
            Some(last) => {
                let elapsed = now.saturating_duration_since(last);
                if elapsed >= CURSOR_BLINK_INTERVAL {
                    state.cursor_blink_visible = !state.cursor_blink_visible;
                    state.last_blink_toggle = Some(now);
                    state.bump_revision();
                }
            }
        }
        let remaining = state
            .last_blink_toggle
            .map(|t| CURSOR_BLINK_INTERVAL.saturating_sub(t.elapsed()))
            .unwrap_or(CURSOR_BLINK_INTERVAL)
            .max(Duration::from_millis(16));
        ui.request_repaint_after(remaining);
    } else if !state.cursor_blink_visible {
        state.cursor_blink_visible = true;
        state.last_blink_toggle = None;
        state.bump_revision();
    }

    // 3. Reuse cached `Arc<TerminalSnapshot>` whenever `session.revision()` is unchanged.
    let mut snapshot = state.get_or_refresh_snapshot(session);

    // 3b. Zero-frame-latency pre-pass for active scrollbar drags, hovered scrollbar interactions,
    //     and hovered wheel scrolling using the verified previous-frame pane rect so `CustomArea`
    //     receives the updated revision and paints the newly scrolled position on THIS frame.
    let mut scrollbar_handled_early = false;
    let mut scrollbar_pressed_early = false;
    let mut wheel_handled_early = false;

    if !input_blocked && state.last_rect.w > 1.0 && state.last_rect.h > 1.0 {
        let early_sb = if snapshot.mode.alt_screen {
            None
        } else {
            compute_scrollbar_geometry(
                state.last_rect,
                snapshot.history_size,
                snapshot.rows,
                snapshot.display_offset,
            )
        };

        if state.scrollbar_dragging {
            if let (Some(sb), Some((_, py))) = (early_sb, ui.pointer()) {
                let target = sb.display_offset_for_thumb_top(py - state.scrollbar_grab_offset_y);
                if session.scroll_to_display_offset(target) {
                    snapshot = state.refresh_snapshot_now(session);
                }
            }
            if ui.input().released || !ui.input().down || early_sb.is_none() {
                state.scrollbar_dragging = false;
                state.bump_revision();
            }
            scrollbar_handled_early = true;
        } else if state.last_hovered && !state.dragging_selection {
            let over_sb = early_sb.is_some_and(|sb| {
                ui.pointer()
                    .is_some_and(|(px, py)| sb.hit_rect.contains(px, py))
            });
            if state.scrollbar_hovered != over_sb {
                state.scrollbar_hovered = over_sb;
                state.bump_revision();
            }
            if over_sb
                && ui.input().pressed
                && let (Some(sb), Some((_, py))) = (early_sb, ui.pointer())
            {
                if py >= sb.thumb_y && py <= sb.thumb_y + sb.thumb_h {
                    state.scrollbar_dragging = true;
                    state.scrollbar_grab_offset_y = (py - sb.thumb_y).clamp(0.0, sb.thumb_h);
                } else {
                    let target = sb.display_offset_for_thumb_top(py - sb.thumb_h * 0.5);
                    state.scrollbar_dragging = true;
                    state.scrollbar_grab_offset_y = sb.thumb_h * 0.5;
                    if session.scroll_to_display_offset(target) {
                        snapshot = state.refresh_snapshot_now(session);
                    }
                }
                state.bump_revision();
                scrollbar_handled_early = true;
                scrollbar_pressed_early = true;
            }
        }

        let scroll_px = ui.input().scroll;
        let pty_mouse = snapshot.mode.mouse_mode_active() && !ui.input().shift;
        if state.last_hovered
            && scroll_px.abs() > 0.01
            && !pty_mouse
            && !(snapshot.mode.alt_screen && snapshot.mode.alternate_scroll)
            && ui
                .pointer()
                .is_some_and(|(px, py)| state.last_rect.contains(px, py))
        {
            let lines_down = compute_wheel_lines_down(
                scroll_px,
                ui.input().scroll_notches,
                line_h,
                &mut state.scroll_accumulator,
            );
            let lines_up = -lines_down;
            if lines_up != 0 && session.scroll_display(lines_up) {
                snapshot = state.refresh_snapshot_now(session);
            }
            wheel_handled_early = true;
        }
    } else if state.scrollbar_dragging || state.scrollbar_hovered {
        state.scrollbar_dragging = false;
        state.scrollbar_hovered = false;
        state.bump_revision();
    }

    let rev = state.compute_area_revision(
        snapshot.revision,
        font_rev,
        meta,
        &palette.id,
        cursor_style,
        wallpaper,
    );

    // 4. Declare CPUI CustomArea with IME and pointer tracking.
    let area = ui
        .custom_area(meta.custom_area_tag, Sizing::FILL, Sizing::FILL)
        .opaque()
        .revision(rev)
        .ime()
        .track_pointer()
        .aria_role(cpui::accesskit::Role::Terminal)
        .aria_label(&meta.title)
        .response();

    if (state.wants_focus || scrollbar_pressed_early) && !input_blocked {
        ui.focus(&area);
        state.wants_focus = false;
        if scrollbar_pressed_early {
            actions.push(TerminalPaneAction::Focus(pane_id));
            state.reset_cursor_blink();
        }
    }

    let rect = area.rect();
    state.last_rect = rect;
    state.last_hovered = area.hovered();
    let gutter_w = if snapshot.mode.alt_screen {
        0.0
    } else {
        GUTTER_WIDTH
    };
    let pad_x = meta.padding_x.max(0.0);
    let pad_y = meta.padding_y.max(0.0);
    let grid_left = pad_x + gutter_w;
    let grid_top = pad_y;
    let scrollbar_reserve = if snapshot.mode.alt_screen {
        0.0
    } else {
        SCROLLBAR_WIDTH + 2.0
    };

    // 5. Recompute terminal (cols, rows) when pane geometry changes.
    if rect.w > 1.0 && rect.h > 1.0 {
        let avail_w = (rect.w - grid_left - pad_x - scrollbar_reserve).max(cell_w * 2.0);
        let avail_h = (rect.h - pad_y * 2.0).max(line_h);
        let cols = (avail_w / cell_w).floor().clamp(2.0, 500.0) as u16;
        let rows = (avail_h / line_h).floor().clamp(1.0, 200.0) as u16;
        if (cols, rows) != (state.last_cols, state.last_rows) {
            state.last_cols = cols;
            state.last_rows = rows;
            actions.push(TerminalPaneAction::Resize {
                pane_id,
                cols,
                rows,
            });
        }
    }

    // 6. Keyboard & IME input (only when focused and no modal overlay blocks input).
    if !input_blocked && area.focused() {
        handle_keyboard_and_ime(
            ui,
            &area,
            pane_id,
            &snapshot,
            state,
            grid_left,
            grid_top,
            cell_w,
            line_h,
            &mut actions,
        );
    } else if !state.ime_preedit.is_empty() {
        state.ime_preedit.clear();
        state.ime_preedit_cursor = None;
        state.bump_revision();
    }

    // 7. Pointer, scrollbar, gutter dots, Ctrl+Click links, selection, wheel & PTY mouse reporting.
    if !input_blocked && rect.w > 1.0 && rect.h > 1.0 {
        handle_pointer_input(
            ui,
            &area,
            meta,
            session,
            &mut snapshot,
            state,
            grid_left,
            grid_top,
            gutter_w,
            cell_w,
            line_h,
            scrollbar_handled_early,
            wheel_handled_early,
            &mut actions,
        );
    } else {
        state.dragging_selection = false;
        state.mouse_button_down = None;
        state.last_mouse_cell = None;
        if state.hovered_link.is_some()
            || state.hovered_gutter_row.is_some()
            || state.scrollbar_hovered
            || state.scrollbar_dragging
        {
            state.hovered_link = None;
            state.hovered_link_row = None;
            state.hovered_gutter_row = None;
            state.scrollbar_hovered = false;
            state.scrollbar_dragging = false;
            state.bump_revision();
        }
    }

    let hovered_link = state
        .hovered_link_row
        .zip(state.hovered_link.clone());

    let paint_job = PanePaintJob {
        tag: meta.custom_area_tag,
        pane_id,
        snapshot,
        palette: Arc::clone(palette),
        tokens: *tokens,
        mono_font,
        line_height_mult: line_mult,
        padding_x: pad_x,
        padding_y: pad_y,
        cursor_style,
        cursor_visible: state.cursor_blink_visible || !meta.cursor_blink || !meta.focused,
        focused: meta.focused,
        inactive_dim: meta.inactive_dim,
        hovered_link,
        hovered_gutter_row: state.hovered_gutter_row,
        scrollbar_hovered: state.scrollbar_hovered,
        scrollbar_dragging: state.scrollbar_dragging,
        ime_preedit: state.ime_preedit.clone(),
        ime_preedit_cursor: state.ime_preedit_cursor,
        wallpaper: wallpaper.cloned(),
    };

    (actions, paint_job)
}

#[allow(clippy::too_many_arguments)]
fn handle_keyboard_and_ime(
    ui: &mut Ui<'_>,
    area: &cpui::Response,
    pane_id: PaneId,
    snapshot: &TerminalSnapshot,
    state: &mut TerminalViewState,
    grid_left: f32,
    grid_top: f32,
    cell_w: f32,
    line_h: f32,
    actions: &mut Vec<TerminalPaneAction>,
) {
    // CRITICAL CPUI GOTCHA #1: Claim `Tab` before `Context::move_focus()` steals focus.
    if ui.take_key(Key::Tab) {
        let mods = InputModifiers {
            shift: ui.input().shift,
            ctrl: false,
            alt: false,
        };
        if let Some(bytes) = encode_key(TermKey::Tab, mods, snapshot.mode) {
            actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
            state.reset_cursor_blink();
        }
    }

    // CRITICAL CPUI GOTCHA #2: Handle `ime.text()`, `ime.pasted()`, and `ime.preedit()`.
    let mut pasted_this_frame = false;
    let mut had_plain_text = false;
    if let Some(ime) = ui.ime_on(area) {
        let text = ime.text();
        if !text.is_empty() {
            if ime.pasted() {
                pasted_this_frame = true;
                actions.push(TerminalPaneAction::SendPaste {
                    pane_id,
                    text: text.to_string(),
                });
            } else {
                had_plain_text = true;
                actions.push(TerminalPaneAction::SendBytes {
                    pane_id,
                    bytes: text.as_bytes().to_vec(),
                });
            }
            state.reset_cursor_blink();
        }

        let preedit = ime.preedit();
        let preedit_cursor = ime.preedit_cursor().map(|r| (r.start, r.end));
        if state.ime_preedit != preedit || state.ime_preedit_cursor != preedit_cursor {
            state.ime_preedit = preedit.to_string();
            state.ime_preedit_cursor = preedit_cursor;
            state.bump_revision();
        }

        // Keep Windows IME candidate window pinned to the active terminal cursor cell.
        let caret_x = grid_left + snapshot.cursor.col as f32 * cell_w;
        let caret_y = grid_top + snapshot.cursor.row as f32 * line_h;
        ui.set_ime_caret(area, Rect::new(caret_x, caret_y, cell_w, line_h));
    } else if !state.ime_preedit.is_empty() {
        state.ime_preedit.clear();
        state.ime_preedit_cursor = None;
        state.bump_revision();
    }

    // CRITICAL CPUI GOTCHA #3: Encode Ctrl/Alt/Named keys via `ui.input().shortcuts`
    // (with fallback to `ui.input().keys` for synthetic `cpui-test` `h.key(...)` calls).
    let shortcuts: Vec<Shortcut> = ui.input().shortcuts.clone();
    if !shortcuts.is_empty() {
        for sc in shortcuts {
            if is_paste_shortcut(sc) && pasted_this_frame {
                continue;
            }
            if sc.key == CpuiKeyCode::Named(Key::Tab) {
                continue;
            }
            let mods = cpui_mods_to_term(sc.mods);
            match sc.key {
                CpuiKeyCode::Char(ch) => {
                    // Plain characters (including Shift+char) arrive through `ime.text()`.
                    if !mods.ctrl && !mods.alt {
                        continue;
                    }
                    // Windows AltGr (Ctrl+Alt) may produce committed Unicode text via `ime.text()`.
                    if mods.ctrl && mods.alt && had_plain_text {
                        continue;
                    }
                    if let Some(bytes) = encode_key(TermKey::Char(ch), mods, snapshot.mode) {
                        actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                        state.reset_cursor_blink();
                    }
                }
                CpuiKeyCode::Named(Key::Space) => {
                    // Unmodified Space arrives via `ime.text()`; encode only modified Space (`Ctrl+Space` -> NUL).
                    if !mods.ctrl && !mods.alt {
                        continue;
                    }
                    if let Some(bytes) = encode_key(TermKey::Char(' '), mods, snapshot.mode) {
                        actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                        state.reset_cursor_blink();
                    }
                }
                CpuiKeyCode::Named(named) => {
                    if let Some(tk) = cpui_key_to_term(named)
                        && let Some(bytes) = encode_key(tk, mods, snapshot.mode)
                    {
                        actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                        state.reset_cursor_blink();
                    }
                }
            }
        }
    } else if !ui.input().keys.is_empty() {
        let keys: Vec<Key> = ui.input().keys.clone();
        let mods = InputModifiers {
            shift: ui.input().shift,
            ctrl: ui.input().command,
            alt: false,
        };
        for key in keys {
            if matches!(key, Key::Tab | Key::Space) {
                continue;
            }
            if let Some(tk) = cpui_key_to_term(key)
                && let Some(bytes) = encode_key(tk, mods, snapshot.mode)
            {
                actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                state.reset_cursor_blink();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_pointer_input(
    ui: &mut Ui<'_>,
    area: &cpui::Response,
    meta: &TerminalPaneMeta,
    session: &TerminalSession,
    snapshot: &mut Arc<TerminalSnapshot>,
    state: &mut TerminalViewState,
    grid_left: f32,
    grid_top: f32,
    gutter_w: f32,
    cell_w: f32,
    line_h: f32,
    scrollbar_handled_early: bool,
    wheel_handled_early: bool,
    actions: &mut Vec<TerminalPaneAction>,
) {
    let pane_id = meta.pane_id;
    let rect = area.rect();
    let pointer = ui.pointer();
    let shift = ui.input().shift;
    let ctrl = ui.input().command;
    let alt = pointer_alt_held(ui, state);
    let pty_mouse = snapshot.mode.mouse_mode_active() && !shift;
    let mods = InputModifiers { shift, ctrl, alt };

    if scrollbar_handled_early {
        if area.hovered() || state.scrollbar_dragging {
            ui.set_cursor(CursorIcon::Default);
        }
        if state.hovered_link.is_some() || state.hovered_gutter_row.is_some() {
            state.hovered_link = None;
            state.hovered_link_row = None;
            state.hovered_gutter_row = None;
            state.bump_revision();
        }
        return;
    }

    let sb_geom = if snapshot.mode.alt_screen {
        None
    } else {
        compute_scrollbar_geometry(
            rect,
            snapshot.history_size,
            snapshot.rows,
            snapshot.display_offset,
        )
    };
    let over_scrollbar = area.hovered()
        && !state.dragging_selection
        && sb_geom.is_some_and(|sb| pointer.is_some_and(|(px, py)| sb.hit_rect.contains(px, py)));
    if state.scrollbar_hovered != over_scrollbar {
        state.scrollbar_hovered = over_scrollbar;
        state.bump_revision();
        ui.request_repaint();
    }

    let mut over_gutter_mark: Option<lovely_term::GutterCommandMark> = None;
    let mut pointer_cell: Option<(usize, usize, Side)> = None;

    if let Some((px, py)) = pointer {
        let lx = px - rect.x;
        let ly = py - rect.y;
        let max_row = snapshot.rows.saturating_sub(1);
        let max_col = snapshot.cols.saturating_sub(1);

        let raw_row = ((ly - grid_top) / line_h).floor();
        let row = (raw_row.max(0.0) as usize).min(max_row);
        let raw_col = ((lx - grid_left) / cell_w).floor();
        let col = (raw_col.max(0.0) as usize).min(max_col);
        let cell_offset_x = (lx - grid_left) - col as f32 * cell_w;
        let side = if cell_offset_x < cell_w * 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        pointer_cell = Some((col, row, side));

        if area.hovered()
            && !over_scrollbar
            && gutter_w > 0.0
            && lx >= meta.padding_x
            && lx < grid_left
            && raw_row >= 0.0
        {
            over_gutter_mark = snapshot
                .gutter_marks
                .iter()
                .find(|m| m.viewport_row == row)
                .cloned();
        }
    }

    // Track hovered OSC 133 gutter dot.
    let new_gutter_row = over_gutter_mark.as_ref().map(|m| m.viewport_row);
    if state.hovered_gutter_row != new_gutter_row {
        state.hovered_gutter_row = new_gutter_row;
        state.bump_revision();
    }

    // Track Ctrl+Hover (and initial Ctrl+Press) clickable links:
    // prioritize explicit OSC 8 hyperlinks with safe URI schemes before falling back to text regex.
    if area.hovered()
        && !over_scrollbar
        && ctrl
        && (!ui.input().down || ui.input().pressed)
        && over_gutter_mark.is_none()
    {
        if let Some((col, row, _)) = pointer_cell {
            let detected = detect_osc8_link_at(snapshot, row, col).or_else(|| {
                let line_text = snapshot.line_text(row);
                detect_link_at(
                    &line_text,
                    col,
                    meta.cwd.as_deref(),
                    meta.wsl_distro.as_deref(),
                )
            });
            let next_row = detected.as_ref().map(|_| row);
            if state.hovered_link != detected || state.hovered_link_row != next_row {
                state.hovered_link = detected;
                state.hovered_link_row = next_row;
                state.bump_revision();
            }
        }
    } else if state.hovered_link.is_some() || state.hovered_link_row.is_some() {
        state.hovered_link = None;
        state.hovered_link_row = None;
        state.bump_revision();
    }

    // Update pointer cursor shape.
    if area.hovered() {
        if over_scrollbar || state.scrollbar_dragging || pty_mouse {
            ui.set_cursor(CursorIcon::Default);
        } else if over_gutter_mark.is_some() || state.hovered_link.is_some() {
            ui.set_cursor(CursorIcon::Pointer);
        } else {
            ui.set_cursor(CursorIcon::Text);
        }
    }

    // Primary press inside terminal pane (fallback scrollbar grab/track click when pointer jumped
    // straight into the scrollbar strip without a prior hover frame).
    if area.pressed() && ui.input().pressed {
        ui.focus(area);
        actions.push(TerminalPaneAction::Focus(pane_id));
        state.reset_cursor_blink();

        if over_scrollbar
            && let (Some(sb), Some((_, py))) = (sb_geom, pointer)
        {
            if py >= sb.thumb_y && py <= sb.thumb_y + sb.thumb_h {
                state.scrollbar_dragging = true;
                state.scrollbar_grab_offset_y = (py - sb.thumb_y).clamp(0.0, sb.thumb_h);
            } else {
                let target = sb.display_offset_for_thumb_top(py - sb.thumb_h * 0.5);
                state.scrollbar_dragging = true;
                state.scrollbar_grab_offset_y = sb.thumb_h * 0.5;
                if session.scroll_to_display_offset(target) {
                    *snapshot = state.refresh_snapshot_now(session);
                }
            }
            state.bump_revision();
            ui.request_repaint();
            return;
        }

        if let Some(mark) = over_gutter_mark.clone() {
            let anchor = pointer.unwrap_or((rect.x + grid_left, rect.y + grid_top));
            actions.push(TerminalPaneAction::OpenGutterMenu {
                pane_id,
                mark,
                anchor,
            });
            return;
        }

        if ctrl
            && let Some(link) = state.hovered_link.clone()
        {
            actions.push(TerminalPaneAction::OpenLink { pane_id, link });
            return;
        }

        if let Some((col, row, side)) = pointer_cell {
            if pty_mouse {
                state.mouse_button_down = Some(MouseButton::Left);
                state.last_mouse_cell = Some((col, row));
                if let Some(bytes) = encode_mouse_sgr(
                    MouseButton::Left,
                    MouseAction::Press,
                    col,
                    row,
                    mods,
                    snapshot.mode,
                ) {
                    actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                }
            } else {
                let ty = match area.clicks() {
                    c if c >= 3 => SelectionType::Lines,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Simple,
                };
                state.dragging_selection = true;
                state.drag_selection_type = ty;
                actions.push(TerminalPaneAction::StartSelection {
                    pane_id,
                    col,
                    row,
                    side,
                    ty,
                });
            }
        }
    }

    // Drag updates while primary button held.
    if ui.input().down
        && !ui.input().pressed
        && let Some((col, row, side)) = pointer_cell
    {
        if let Some(btn) = state.mouse_button_down {
            if pty_mouse && state.last_mouse_cell != Some((col, row)) {
                state.last_mouse_cell = Some((col, row));
                if let Some(bytes) = encode_mouse_sgr(
                    btn,
                    MouseAction::Move,
                    col,
                    row,
                    mods,
                    snapshot.mode,
                ) {
                    actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                }
            }
        } else if state.dragging_selection {
            actions.push(TerminalPaneAction::UpdateSelection {
                pane_id,
                col,
                row,
                side,
            });
        }
    }

    // Release primary button.
    if ui.input().released {
        if let Some(btn) = state.mouse_button_down.take() {
            state.last_mouse_cell = None;
            if let Some((col, row, _)) = pointer_cell
                && let Some(bytes) = encode_mouse_sgr(
                    btn,
                    MouseAction::Release,
                    col,
                    row,
                    mods,
                    snapshot.mode,
                )
            {
                actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
            }
        }
        if state.dragging_selection {
            state.dragging_selection = false;
            actions.push(TerminalPaneAction::FinishSelection {
                pane_id,
                copy_to_clipboard: meta.copy_on_select,
            });
        }
    }

    // Buttonless mouse motion reporting (`?1003`).
    if area.hovered()
        && pty_mouse
        && snapshot.mode.mouse_motion
        && state.mouse_button_down.is_none()
        && let Some((col, row, _)) = pointer_cell
        && state.last_mouse_cell != Some((col, row))
    {
        state.last_mouse_cell = Some((col, row));
        if let Some(bytes) = encode_mouse_sgr(
            MouseButton::None,
            MouseAction::Move,
            col,
            row,
            mods,
            snapshot.mode,
        ) {
            actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
        }
    }

    // Right click: PTY mouse button 2 or Windows-style right-click paste.
    if area.secondary_clicked() {
        ui.focus(area);
        actions.push(TerminalPaneAction::Focus(pane_id));
        if pty_mouse {
            if let Some((col, row, _)) = pointer_cell {
                if let Some(bytes) = encode_mouse_sgr(
                    MouseButton::Right,
                    MouseAction::Press,
                    col,
                    row,
                    mods,
                    snapshot.mode,
                ) {
                    actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                }
                if let Some(bytes) = encode_mouse_sgr(
                    MouseButton::Right,
                    MouseAction::Release,
                    col,
                    row,
                    mods,
                    snapshot.mode,
                ) {
                    actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                }
            }
        } else if meta.right_click_paste {
            actions.push(TerminalPaneAction::ContextMenuPaste(pane_id));
        }
    }

    // Middle click in PTY mouse mode.
    if area.middle_clicked() && pty_mouse && let Some((col, row, _)) = pointer_cell {
        if let Some(bytes) = encode_mouse_sgr(
            MouseButton::Middle,
            MouseAction::Press,
            col,
            row,
            mods,
            snapshot.mode,
        ) {
            actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
        }
        if let Some(bytes) = encode_mouse_sgr(
            MouseButton::Middle,
            MouseAction::Release,
            col,
            row,
            mods,
            snapshot.mode,
        ) {
            actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
        }
    }

    // Mouse wheel / trackpad vertical scroll (handles PTY mouse / alternate scroll always,
    // and acts as synchronous fallback for normal scrollback when wheel fired without prior hover).
    let scroll_px = ui.input().scroll;
    if !wheel_handled_early && area.hovered() && scroll_px.abs() > 0.01 {
        let lines_down = compute_wheel_lines_down(
            scroll_px,
            ui.input().scroll_notches,
            line_h,
            &mut state.scroll_accumulator,
        );

        // `lovely-term::Scroll::Delta(+n)` scrolls UP into history; CPUI `scroll > 0` is DOWN.
        let lines_up = -lines_down;
        if lines_up != 0 {
            if pty_mouse {
                if let Some((col, row, _)) = pointer_cell {
                    let btn = if lines_up > 0 {
                        MouseButton::WheelUp
                    } else {
                        MouseButton::WheelDown
                    };
                    let count = lines_up.unsigned_abs().min(12);
                    for _ in 0..count {
                        if let Some(bytes) = encode_mouse_sgr(
                            btn,
                            MouseAction::Press,
                            col,
                            row,
                            mods,
                            snapshot.mode,
                        ) {
                            actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                        }
                    }
                }
            } else if snapshot.mode.alt_screen && snapshot.mode.alternate_scroll {
                if let Some(bytes) = encode_alternate_scroll(lines_up, snapshot.mode) {
                    actions.push(TerminalPaneAction::SendBytes { pane_id, bytes });
                }
            } else if session.scroll_display(lines_up) {
                *snapshot = state.refresh_snapshot_now(session);
                state.bump_revision();
                ui.request_repaint();
            }
        }
    }
}

/// Paint a terminal pane directly onto CPUI's CPU [`Frame`] inside `App::paint`.
pub fn paint_terminal_pane(frame: &mut Frame<'_>, rect: Rect, job: &PanePaintJob) {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }

    frame.within(rect, |frame| {
        let clip = rect;
        let tokens = &job.tokens;
        let palette = &job.palette;
        let snap = &job.snapshot;

        // 1. Terminal surface background (plus optional seamless wallpaper backdrop).
        // Fast-path: when `wp` is pre-tinted & opaque (`tint.a <= 0.001`), scale matches 1:1,
        // and `wp` fully covers `rect` in physical pixels, blit in a single `frame.pixels(...)`
        // pass with zero redundant base fill or scrim alpha-blend!
        let scale = frame.scale().max(0.5);
        let painted_wallpaper_full = job
            .wallpaper
            .as_ref()
            .is_some_and(|wp| try_blit_pre_tinted_opaque_wallpaper(frame, rect, wp, scale));
        if !painted_wallpaper_full {
            frame.rect(rect, tokens.terminal_bg.alpha(1.0));
            if let Some(ref wp) = job.wallpaper {
                blit_wallpaper_backdrop(frame, rect, wp, scale);
            }
        }

        // 2. Recompute pixel-snapped cell metrics matching `render_terminal_pane_slot`.
        let metrics = frame.metrics(job.mono_font).on_pixel_grid(scale);
        let cell_w = metrics.cell.max(4.0);
        let base_h = (metrics.ascent + metrics.descent).max(job.mono_font.size);
        let line_h = ((base_h * job.line_height_mult.clamp(1.0, 2.4) * scale)
            .round()
            .max(1.0))
            / scale;
        let baseline_offset =
            metrics.ascent + (line_h - (metrics.ascent + metrics.descent)).max(0.0) * 0.5;
        let hairline = (1.0 / scale).max(0.5);

        let gutter_w = if snap.mode.alt_screen {
            0.0
        } else {
            GUTTER_WIDTH
        };
        let grid_x = rect.x + job.padding_x + gutter_w;
        let grid_y = rect.y + job.padding_y;

        // 3. OSC 133 left command-status gutter dots (primary screen only).
        if !snap.mode.alt_screen && !snap.gutter_marks.is_empty() {
            let dot_cx = rect.x + job.padding_x + gutter_w * 0.5 - 1.0;
            for mark in &snap.gutter_marks {
                if mark.viewport_row >= snap.rows {
                    continue;
                }
                let dot_cy = grid_y + mark.viewport_row as f32 * line_h + line_h * 0.5;
                let dot_color = match mark.status {
                    GutterCommandStatus::Running => tokens.gutter_running,
                    GutterCommandStatus::Success => tokens.gutter_success,
                    GutterCommandStatus::Failed(_) => tokens.gutter_error,
                    GutterCommandStatus::Cancelled => tokens.fg_muted,
                };
                if job.hovered_gutter_row == Some(mark.viewport_row) {
                    let hr = 6.0;
                    frame.rounded(
                        Rect::new(dot_cx - hr, dot_cy - hr, hr * 2.0, hr * 2.0),
                        hr,
                        dot_color.alpha(0.24),
                    );
                }
                let r = 3.2;
                frame.rounded(
                    Rect::new(dot_cx - r, dot_cy - r, r * 2.0, r * 2.0),
                    r,
                    dot_color,
                );
            }
        }

        // 4. Render rows: coalesced cell backgrounds, then batched ASCII / Unicode glyphs & lines.
        let mut ascii_buf = String::with_capacity(snap.cols.min(256));
        let mut cluster_buf = String::with_capacity(16);

        for row in 0..snap.rows {
            let row_cells = snap.row_slice(row);
            if row_cells.is_empty() {
                continue;
            }
            let row_y = grid_y + row as f32 * line_h;
            if row_y > rect.y + rect.h {
                break;
            }
            let baseline_y = row_y + baseline_offset;

            // Pass A: Coalesce adjacent cells with identical non-default background color.
            // Unstyled `DefaultBg` cells resolve to `None` so wallpaper backdrops shine through
            // while explicit ANSI/TrueColor, selection, search, and log-highlight backgrounds paint on top.
            let mut bg_run_start = 0usize;
            let mut bg_run_color: Option<Color> = None;
            for (col, cell) in row_cells.iter().enumerate() {
                let effective_bg = resolve_cell_bg(cell, tokens, palette);
                if effective_bg != bg_run_color {
                    if let Some(bg_col) = bg_run_color {
                        let rx0 = grid_x + bg_run_start as f32 * cell_w;
                        let rx1 = grid_x + col as f32 * cell_w;
                        frame.rect(Rect::new(rx0, row_y, rx1 - rx0, line_h), bg_col);
                    }
                    bg_run_start = col;
                    bg_run_color = effective_bg;
                }
            }
            if let Some(bg_col) = bg_run_color {
                let rx0 = grid_x + bg_run_start as f32 * cell_w;
                let rx1 = grid_x + row_cells.len() as f32 * cell_w;
                frame.rect(Rect::new(rx0, row_y, rx1 - rx0, line_h), bg_col);
            }

            // Pass B: Batched ASCII runs + single/wide/emoji/combining glyphs.
            let mut run_start = 0usize;
            let mut run_style: Option<(Font, Color)> = None;
            ascii_buf.clear();

            for (col, cell) in row_cells.iter().enumerate() {
                if cell.flags.is_spacer() || cell.flags.is_hidden() {
                    flush_ascii_run(
                        frame,
                        &mut ascii_buf,
                        &mut run_style,
                        run_start,
                        grid_x,
                        baseline_y,
                        cell_w,
                        clip,
                    );
                    continue;
                }

                let (font, fg) = resolve_cell_font_and_fg(cell, job.mono_font, palette);
                let is_fast_ascii = cell.c.is_ascii()
                    && !cell.flags.is_wide()
                    && cell.zerowidth.is_none();

                if is_fast_ascii {
                    if cell.c == ' ' {
                        // Allow spaces inside an active run so runs stay contiguous without splitting.
                        if run_style.is_some() {
                            ascii_buf.push(' ');
                        }
                    } else if run_style == Some((font, fg)) {
                        ascii_buf.push(cell.c);
                    } else {
                        flush_ascii_run(
                            frame,
                            &mut ascii_buf,
                            &mut run_style,
                            run_start,
                            grid_x,
                            baseline_y,
                            cell_w,
                            clip,
                        );
                        run_start = col;
                        run_style = Some((font, fg));
                        ascii_buf.push(cell.c);
                    }
                } else {
                    flush_ascii_run(
                        frame,
                        &mut ascii_buf,
                        &mut run_style,
                        run_start,
                        grid_x,
                        baseline_y,
                        cell_w,
                        clip,
                    );
                    let cell_x = grid_x + col as f32 * cell_w;
                    let span_cells = if cell.flags.is_wide() { 2 } else { 1 };
                    let cell_rect = Rect::new(cell_x, row_y, cell_w * span_cells as f32, line_h);

                    if cell.zerowidth.is_none()
                        && (paint_powerline_or_prompt_glyph(frame, cell_rect, cell.c, fg, clip)
                            || paint_tui_vector_glyph(frame, cell_rect, cell.c, fg, clip))
                    {
                        // Rendered via native pixel-snapped vector geometry (zero seams or font fallback).
                    } else if let Some(ref zw) = cell.zerowidth {
                        cluster_buf.clear();
                        cluster_buf.push(cell.c);
                        for &ch in zw {
                            cluster_buf.push(ch);
                        }
                        if !frame.cell_sequence(
                            font.size,
                            (cell_x, baseline_y),
                            cell_w,
                            span_cells,
                            &cluster_buf,
                            fg,
                            clip,
                        ) {
                            frame.cell_text(
                                font,
                                (cell_x, baseline_y),
                                cell_w,
                                span_cells,
                                &cluster_buf,
                                fg,
                                clip,
                            );
                        }
                    } else if span_cells == 1
                        && is_oversized_icon_glyph(cell.c)
                        && row_cells
                            .get(col + 1)
                            .is_some_and(|next| next.c == ' ' && !next.flags.is_spacer())
                    {
                        frame.cell_char_in(
                            font,
                            (cell_x, baseline_y),
                            cell_w,
                            CellSpan::new(1).with_spare(1),
                            cell.c,
                            fg,
                            clip,
                        );
                    } else {
                        frame.cell_char(
                            font,
                            (cell_x, baseline_y),
                            cell_w,
                            span_cells,
                            cell.c,
                            fg,
                            clip,
                        );
                    }
                }

                // Decorations: underline (solid, double, curly undercurl, dotted, dashed) & strikeout.
                if cell.flags.has_underline() || cell.flags.is_strikeout() {
                    let span_w = if cell.flags.is_wide() {
                        cell_w * 2.0
                    } else {
                        cell_w
                    };
                    let cell_x = grid_x + col as f32 * cell_w;
                    if cell.flags.has_underline() {
                        let u_color = cell
                            .underline_color
                            .map(|c| rgb_to_cpui(c.resolve_rgb(palette, false, false, false)))
                            .unwrap_or(fg);
                        paint_cell_underline(
                            frame,
                            cell_x,
                            grid_x,
                            row_y,
                            span_w,
                            cell_w,
                            line_h,
                            baseline_y,
                            metrics.descent,
                            hairline,
                            cell.flags,
                            u_color,
                            clip,
                        );
                    }
                    if cell.flags.is_strikeout() {
                        let sy = baseline_y - metrics.ascent * 0.34;
                        frame.rect(Rect::new(cell_x, sy, span_w, hairline), fg);
                    }
                }
            }

            flush_ascii_run(
                frame,
                &mut ascii_buf,
                &mut run_style,
                run_start,
                grid_x,
                baseline_y,
                cell_w,
                clip,
            );

            // Ctrl+Hover link accent underline.
            if let Some((link_row, ref link)) = job.hovered_link
                && link_row == row
            {
                let start = link.start_col.min(snap.cols);
                let end = link.end_col.min(snap.cols);
                if end > start {
                    let lx = grid_x + start as f32 * cell_w;
                    let lw = (end - start) as f32 * cell_w;
                    let uy = (baseline_y + (metrics.descent * 0.5).max(1.5))
                        .min(row_y + line_h - hairline);
                    frame.rect(Rect::new(lx, uy, lw, (hairline * 1.4).max(1.0)), tokens.accent);
                }
            }
        }

        // 5. Cursor rendering.
        if snap.cursor.visible
            && job.cursor_visible
            && snap.cursor.row < snap.rows
            && snap.cursor.col < snap.cols
        {
            let cx = grid_x + snap.cursor.col as f32 * cell_w;
            let cy = grid_y + snap.cursor.row as f32 * line_h;
            let cursor_cell = snap.cell(snap.cursor.row, snap.cursor.col);
            let cw = if cursor_cell.is_some_and(|c| c.flags.is_wide()) {
                cell_w * 2.0
            } else {
                cell_w
            };

            // `TerminalSession` already configures `alacritty_terminal`'s `default_cursor_style`
            // from `SessionOptions::cursor_style`, so `snap.cursor.shape` is authoritative —
            // preserving TUI DECSCUSR overrides like Neovim's `\x1b[2 q` Normal-mode block cursor!
            let effective_shape = if !job.focused {
                CursorKind::HollowBlock
            } else {
                snap.cursor.shape
            };

            match effective_shape {
                CursorKind::Beam => {
                    frame.rect(Rect::new(cx, cy + 1.0, 2.0, (line_h - 2.0).max(2.0)), tokens.cursor);
                }
                CursorKind::Underline => {
                    frame.rect(Rect::new(cx, cy + line_h - 2.0, cw, 2.0), tokens.cursor);
                }
                CursorKind::Block => {
                    frame.rect(Rect::new(cx, cy, cw, line_h), tokens.cursor);
                    if let Some(cell) = cursor_cell
                        && cell.c != ' '
                        && !cell.flags.is_spacer()
                        && !cell.flags.is_hidden()
                    {
                        let span = if cell.flags.is_wide() { 2 } else { 1 };
                        let cursor_rect = Rect::new(cx, cy, cw, line_h);
                        if cell.zerowidth.is_none()
                            && (paint_powerline_or_prompt_glyph(
                                frame,
                                cursor_rect,
                                cell.c,
                                tokens.cursor_text,
                                clip,
                            ) || paint_tui_vector_glyph(
                                frame,
                                cursor_rect,
                                cell.c,
                                tokens.cursor_text,
                                clip,
                            ))
                        {
                            // Native vector Powerline/prompt or TUI graphical glyph under block cursor.
                        } else {
                            frame.cell_char(
                                job.mono_font,
                                (cx, cy + baseline_offset),
                                cell_w,
                                span,
                                cell.c,
                                tokens.cursor_text,
                                clip,
                            );
                        }
                    }
                }
                CursorKind::HollowBlock => {
                    let b = hairline.max(1.0);
                    frame.rect(Rect::new(cx, cy, cw, b), tokens.cursor);
                    frame.rect(Rect::new(cx, cy + line_h - b, cw, b), tokens.cursor);
                    frame.rect(Rect::new(cx, cy, b, line_h), tokens.cursor);
                    frame.rect(Rect::new(cx + cw - b, cy, b, line_h), tokens.cursor);
                }
                CursorKind::Hidden => {}
            }
        }

        // 6. Inline IME composition preedit overlay at cursor position.
        if job.focused && !job.ime_preedit.is_empty() {
            let cx = grid_x + snap.cursor.col as f32 * cell_w;
            let cy = grid_y + snap.cursor.row as f32 * line_h;
            let pre_cols: usize = job
                .ime_preedit
                .chars()
                .map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(1))
                .sum();
            let box_w = (pre_cols.max(1) as f32 * cell_w + 8.0)
                .min((rect.w - 4.0).max(cell_w * 2.0));
            let box_x = cx
                .min(rect.x + rect.w - box_w - 2.0)
                .max(rect.x + 2.0);
            let box_rect = Rect::new(box_x, cy, box_w, line_h);
            frame.rounded(box_rect, 3.0, tokens.elevated_bg);
            frame.rect(
                Rect::new(box_rect.x, box_rect.y + box_rect.h - 1.5, box_rect.w, 1.5),
                tokens.accent,
            );
            frame.text(
                job.mono_font,
                (box_rect.x + 4.0, box_rect.y + baseline_offset),
                &job.ime_preedit,
                tokens.fg_primary,
                box_rect,
            );
        }

        // 7. Interactive right-edge scrollbar (4px subtle pill idle; widens to 7px + track on hover/drag).
        if !snap.mode.alt_screen
            && let Some(sb) =
                compute_scrollbar_geometry(rect, snap.history_size, snap.rows, snap.display_offset)
        {
            let active = job.scrollbar_hovered || job.scrollbar_dragging;
            let thumb_w = if active { 7.0 } else { 4.0 };
            let thumb_x = rect.x + rect.w - thumb_w - 2.0;
            if active {
                frame.rounded(
                    Rect::new(thumb_x, sb.track_y, thumb_w, sb.track_h),
                    thumb_w * 0.5,
                    tokens.fg_muted.alpha(0.10),
                );
            }
            let thumb_color = if job.scrollbar_dragging {
                tokens.accent.alpha(0.85)
            } else if job.scrollbar_hovered {
                tokens.fg_secondary.alpha(0.65)
            } else {
                tokens.fg_muted.alpha(0.36)
            };
            frame.rounded(
                Rect::new(thumb_x, sb.thumb_y, thumb_w, sb.thumb_h),
                thumb_w * 0.5,
                thumb_color,
            );
        }

        // 8. Gentle dim veil on unfocused split panes.
        if !job.focused && job.inactive_dim > 0.001 {
            let veil = if tokens.is_dark {
                Color::hex(0x000000)
            } else {
                Color::hex(0x1F2328)
            }
            .alpha(job.inactive_dim.clamp(0.0, 0.35));
            frame.rect(rect, veil);
        }
    });
}

/// Cubic Bézier constant approximating a 90° circular/elliptical arc (`4/3 * (sqrt(2) - 1)`).
const BEZIER_ARC_KAPPA: f32 = 0.552_284_8;

#[inline]
fn snap_edge_to_pixel(v: f32, scale: f32) -> f32 {
    let scaled = v * scale;
    let floor = scaled.floor();
    let rounded = if scaled - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };
    rounded / scale
}

/// Draw crisp, pixel-snapped native vector geometry for Powerline dividers/pill caps
/// (`U+E0B0..=U+E0BF`) and core Nerd Font prompt icons (`U+E0A0` Git branch, `U+F07B`/`U+F07C`
/// folder, `U+F017` clock), returning `true` if handled.
///
/// Snaps cell edges using the same half-up physical pixel rounding as [`Frame::rect`] and
/// extends solid edge-joining glyphs by `0.5px` into the adjacent segment so colored
/// Powerline capsules render with zero seams at 1.0×, 1.25×, and 1.5× DPI scaling on any font.
pub fn paint_powerline_or_prompt_glyph(
    frame: &mut Frame<'_>,
    cell_rect: Rect,
    ch: char,
    fg_color: Color,
    clip: Rect,
) -> bool {
    if !matches!(
        ch,
        '\u{E0A0}' | '\u{E0B0}'..='\u{E0BF}' | '\u{F017}' | '\u{F07B}' | '\u{F07C}'
    ) {
        return false;
    }
    if cell_rect.w <= 0.0 || cell_rect.h <= 0.0 {
        return true;
    }

    let scale = frame.scale().max(0.5);
    let x0 = snap_edge_to_pixel(cell_rect.x, scale);
    let y0 = snap_edge_to_pixel(cell_rect.y, scale);
    let x1 = snap_edge_to_pixel(cell_rect.right(), scale);
    let y1 = snap_edge_to_pixel(cell_rect.bottom(), scale);
    let w = (x1 - x0).max(1.0 / scale);
    let h = (y1 - y0).max(1.0 / scale);
    let cy = (y0 + y1) * 0.5;
    let overlap = 0.5_f32.min(w * 0.25);

    let cell_clip = Rect::new(x0, y0, w, h).intersect(clip);
    let joined_clip = Rect::new(x0 - overlap, y0, w + overlap * 2.0, h).intersect(clip);
    let stroke_w = (w * 0.14).clamp(1.0, 2.0);
    let stroke_style = StrokeStyle::new(stroke_w)
        .cap(LineCap::Round)
        .join(LineJoin::Round);

    let mut path = Path::new();

    match ch {
        //  Right-pointing solid triangle (extends 0.5px left into adjacent colored block).
        '\u{E0B0}' => {
            path.move_to(x0 - overlap, y0)
                .line_to(x0, y0)
                .line_to(x1, cy)
                .line_to(x0, y1)
                .line_to(x0 - overlap, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  Right-pointing thin chevron.
        '\u{E0B1}' => {
            let ix = (stroke_w * 0.6).min(w * 0.22);
            let iy = (stroke_w * 0.55).min(h * 0.12);
            path.move_to(x0 + ix, y0 + iy)
                .line_to(x1 - ix, cy)
                .line_to(x0 + ix, y1 - iy);
            frame.stroke_path(&path, stroke_style, fg_color, cell_clip);
        }
        //  Left-pointing solid triangle (extends 0.5px right into adjacent colored block).
        '\u{E0B2}' => {
            path.move_to(x1 + overlap, y0)
                .line_to(x1, y0)
                .line_to(x0, cy)
                .line_to(x1, y1)
                .line_to(x1 + overlap, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  Left-pointing thin chevron.
        '\u{E0B3}' => {
            let ix = (stroke_w * 0.6).min(w * 0.22);
            let iy = (stroke_w * 0.55).min(h * 0.12);
            path.move_to(x1 - ix, y0 + iy)
                .line_to(x0 + ix, cy)
                .line_to(x1 - ix, y1 - iy);
            frame.stroke_path(&path, stroke_style, fg_color, cell_clip);
        }
        //  Right half-circle pill cap (smooth half-ellipse, extends 0.5px left).
        '\u{E0B4}' => {
            let ry = h * 0.5;
            let kx = w * BEZIER_ARC_KAPPA;
            let ky = ry * BEZIER_ARC_KAPPA;
            path.move_to(x0 - overlap, y0)
                .line_to(x0, y0)
                .cubic_to(x0 + kx, y0, x1, cy - ky, x1, cy)
                .cubic_to(x1, cy + ky, x0 + kx, y1, x0, y1)
                .line_to(x0 - overlap, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  Right half-circle thin arc.
        '\u{E0B5}' => {
            let ix = (stroke_w * 0.55).min(w * 0.2);
            let iy = (stroke_w * 0.55).min(h * 0.12);
            let lx = x0 + ix;
            let rx_end = (x1 - ix).max(lx + 0.5);
            let ty = y0 + iy;
            let by = (y1 - iy).max(ty + 1.0);
            let rx = rx_end - lx;
            let ry = (by - ty) * 0.5;
            let kx = rx * BEZIER_ARC_KAPPA;
            let ky = ry * BEZIER_ARC_KAPPA;
            path.move_to(lx, ty)
                .cubic_to(lx + kx, ty, rx_end, cy - ky, rx_end, cy)
                .cubic_to(rx_end, cy + ky, lx + kx, by, lx, by);
            frame.stroke_path(&path, stroke_style, fg_color, cell_clip);
        }
        //  Left half-circle pill cap (smooth half-ellipse, extends 0.5px right).
        '\u{E0B6}' => {
            let ry = h * 0.5;
            let kx = w * BEZIER_ARC_KAPPA;
            let ky = ry * BEZIER_ARC_KAPPA;
            path.move_to(x1 + overlap, y0)
                .line_to(x1, y0)
                .cubic_to(x1 - kx, y0, x0, cy - ky, x0, cy)
                .cubic_to(x0, cy + ky, x1 - kx, y1, x1, y1)
                .line_to(x1 + overlap, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  Left half-circle thin arc.
        '\u{E0B7}' => {
            let ix = (stroke_w * 0.55).min(w * 0.2);
            let iy = (stroke_w * 0.55).min(h * 0.12);
            let lx = x0 + ix;
            let rx_end = (x1 - ix).max(lx + 0.5);
            let ty = y0 + iy;
            let by = (y1 - iy).max(ty + 1.0);
            let rx = rx_end - lx;
            let ry = (by - ty) * 0.5;
            let kx = rx * BEZIER_ARC_KAPPA;
            let ky = ry * BEZIER_ARC_KAPPA;
            path.move_to(rx_end, ty)
                .cubic_to(rx_end - kx, ty, lx, cy - ky, lx, cy)
                .cubic_to(lx, cy + ky, rx_end - kx, by, rx_end, by);
            frame.stroke_path(&path, stroke_style, fg_color, cell_clip);
        }
        //  Lower-left solid triangle (\ diagonal).
        '\u{E0B8}' => {
            path.move_to(x0 - overlap, y0)
                .line_to(x0, y0)
                .line_to(x1, y1)
                .line_to(x0 - overlap, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  /  Thin backslash diagonal divider (\).
        '\u{E0B9}' | '\u{E0BF}' => {
            let ix = (stroke_w * 0.5).min(w * 0.2);
            let iy = (stroke_w * 0.5).min(h * 0.1);
            path.move_to(x0 + ix, y0 + iy).line_to(x1 - ix, y1 - iy);
            frame.stroke_path(&path, stroke_style, fg_color, cell_clip);
        }
        //  Lower-right solid triangle (/ diagonal).
        '\u{E0BA}' => {
            path.move_to(x1 + overlap, y0)
                .line_to(x1 + overlap, y1)
                .line_to(x0, y1)
                .line_to(x1, y0)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  /  Thin slash diagonal divider (/).
        '\u{E0BB}' | '\u{E0BD}' => {
            let ix = (stroke_w * 0.5).min(w * 0.2);
            let iy = (stroke_w * 0.5).min(h * 0.1);
            path.move_to(x0 + ix, y1 - iy).line_to(x1 - ix, y0 + iy);
            frame.stroke_path(&path, stroke_style, fg_color, cell_clip);
        }
        //  Upper-left solid triangle (/ diagonal).
        '\u{E0BC}' => {
            path.move_to(x0 - overlap, y0)
                .line_to(x1, y0)
                .line_to(x0, y1)
                .line_to(x0 - overlap, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  Upper-right solid triangle (\ diagonal).
        '\u{E0BE}' => {
            path.move_to(x0, y0)
                .line_to(x1 + overlap, y0)
                .line_to(x1 + overlap, y1)
                .line_to(x1, y1)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color, joined_clip);
        }
        //  Minimalist vector Git branch symbol (vertical stem + curved branch + 3 circular nodes).
        '\u{E0A0}' => {
            let cx = (x0 + x1) * 0.5;
            let iw = w * 0.86;
            let ih = (w * 1.38).min(h * 0.64);
            let left_x = cx - iw * 0.30;
            let right_x = cx + iw * 0.30;
            let top_y = cy - ih * 0.42;
            let bot_y = cy + ih * 0.42;
            let branch_y = top_y + ih * 0.10;
            let merge_y = bot_y - ih * 0.20;
            let node_r = (w * 0.17).clamp(1.2, 2.6);
            let git_stroke_w = (w * 0.15).clamp(1.1, 2.1);
            let git_style = StrokeStyle::new(git_stroke_w)
                .cap(LineCap::Round)
                .join(LineJoin::Round);

            path.move_to(left_x, top_y + node_r * 0.5)
                .line_to(left_x, bot_y - node_r * 0.5)
                .move_to(right_x, branch_y + node_r * 0.5)
                .cubic_to(
                    right_x,
                    cy + ih * 0.10,
                    left_x,
                    cy - ih * 0.02,
                    left_x,
                    merge_y,
                );
            frame.stroke_path(&path, git_style, fg_color, cell_clip);

            for (nx, ny) in [(left_x, top_y), (left_x, bot_y), (right_x, branch_y)] {
                frame.rect_clipped(
                    Rect::new(nx - node_r, ny - node_r, node_r * 2.0, node_r * 2.0),
                    node_r,
                    fg_color,
                    cell_clip,
                );
            }
        }
        //  Minimalist closed folder icon (top-left tab + clean rounded body).
        '\u{F07B}' => {
            let icon_w = (w * 0.13).clamp(1.0, 1.7);
            let icon_style = StrokeStyle::new(icon_w)
                .cap(LineCap::Round)
                .join(LineJoin::Round);
            let pad_x = (icon_w * 0.55).max(w * 0.06);
            let lx = x0 + pad_x;
            let rx = (x1 - pad_x).max(lx + 3.0);
            let fw = rx - lx;
            let fh = (fw * 0.88).min(h * 0.52).max(3.0);
            let ty = cy - fh * 0.46;
            let by = ty + fh;
            let tab_w = fw * 0.40;
            let tab_slope = (fw * 0.14).clamp(0.7, 2.0);
            let tab_y = ty + (fh * 0.24).clamp(1.1, 2.8);

            path.move_to(lx, by)
                .line_to(lx, ty)
                .line_to(lx + tab_w, ty)
                .line_to(lx + tab_w + tab_slope, tab_y)
                .line_to(rx, tab_y)
                .line_to(rx, by)
                .close();
            frame.fill_path(&path, FillRule::NonZero, fg_color.alpha(0.20), cell_clip);
            frame.stroke_path(&path, icon_style, fg_color, cell_clip);
        }
        //  Minimalist open folder icon (back tab spine + open slanted front flap).
        '\u{F07C}' => {
            let icon_w = (w * 0.13).clamp(1.0, 1.7);
            let icon_style = StrokeStyle::new(icon_w)
                .cap(LineCap::Round)
                .join(LineJoin::Round);
            let pad_x = (icon_w * 0.55).max(w * 0.05);
            let lx = x0 + pad_x;
            let rx = (x1 - pad_x).max(lx + 3.0);
            let fw = rx - lx;
            let fh = (fw * 0.90).min(h * 0.54).max(3.0);
            let ty = cy - fh * 0.46;
            let by = ty + fh;
            let tab_w = fw * 0.38;
            let tab_slope = (fw * 0.14).clamp(0.7, 2.0);
            let tab_y = ty + (fh * 0.24).clamp(1.1, 2.6);
            let flap_y = ty + fh * 0.44;
            let back_rx = rx - fw * 0.10;
            let flap_lx = lx + fw * 0.16;
            let flap_rx = rx - fw * 0.14;

            // Subtle fill inside the open front flap for instant visual clarity at small sizes.
            let mut flap = Path::new();
            flap.move_to(lx, by)
                .line_to(flap_lx, flap_y)
                .line_to(rx, flap_y)
                .line_to(flap_rx, by)
                .close();
            frame.fill_path(&flap, FillRule::NonZero, fg_color.alpha(0.22), cell_clip);

            // Crisp back folder spine + tab, plus open front flap outline.
            path.move_to(lx, by)
                .line_to(lx, ty)
                .line_to(lx + tab_w, ty)
                .line_to(lx + tab_w + tab_slope, tab_y)
                .line_to(back_rx, tab_y)
                .line_to(back_rx, flap_y)
                .move_to(lx, by)
                .line_to(flap_lx, flap_y)
                .line_to(rx, flap_y)
                .line_to(flap_rx, by)
                .close();
            frame.stroke_path(&path, icon_style, fg_color, cell_clip);
        }
        //  Minimalist vector clock icon (circle ring + minute/hour hands).
        '\u{F017}' => {
            let cx = (x0 + x1) * 0.5;
            let clock_w = (w * 0.13).clamp(1.0, 1.8);
            let clock_style = StrokeStyle::new(clock_w)
                .cap(LineCap::Round)
                .join(LineJoin::Round);
            let r = ((w - clock_w) * 0.44).min((h - clock_w) * 0.28).max(2.0);

            path.arc((cx, cy), r, 0.0, std::f32::consts::TAU)
                .close()
                .move_to(cx, cy - r * 0.58)
                .line_to(cx, cy)
                .line_to(cx + r * 0.44, cy + r * 0.24);
            frame.stroke_path(&path, clock_style, fg_color, cell_clip);
        }
        _ => return false,
    }

    true
}

/// Inspect the cell at `(row, col)` for an explicit OSC 8 hyperlink with a safe URI scheme
/// (`http://`, `https://`, `file://`, `mailto:`), expanding across contiguous cells sharing
/// the exact same URI so the entire alias text highlights and activates cleanly.
pub fn detect_osc8_link_at(
    snapshot: &TerminalSnapshot,
    row: usize,
    col: usize,
) -> Option<DetectedLink> {
    if row >= snapshot.rows || col >= snapshot.cols {
        return None;
    }
    let row_cells = snapshot.row_slice(row);
    let target_cell = row_cells.get(col)?;
    let uri = target_cell
        .hyperlink
        .as_deref()
        .or_else(|| {
            if target_cell.flags.is_spacer() && col > 0 {
                row_cells.get(col - 1)?.hyperlink.as_deref()
            } else {
                None
            }
        })?
        .trim();

    if !is_safe_osc8_uri(uri) {
        return None;
    }

    let cell_matches = |idx: usize| -> bool {
        let Some(c) = row_cells.get(idx) else {
            return false;
        };
        if c.hyperlink.as_deref().map(str::trim) == Some(uri) {
            return true;
        }
        c.flags.is_spacer()
            && idx > 0
            && row_cells
                .get(idx - 1)
                .and_then(|prev| prev.hyperlink.as_deref().map(str::trim))
                == Some(uri)
    };

    let mut start_col = col;
    while start_col > 0 && cell_matches(start_col - 1) {
        start_col -= 1;
    }
    let mut end_col = col + 1;
    while end_col < row_cells.len() && cell_matches(end_col) {
        end_col += 1;
    }

    let mut raw_text = String::with_capacity(end_col.saturating_sub(start_col));
    for c in &row_cells[start_col..end_col] {
        if !c.flags.is_spacer() {
            raw_text.push(c.c);
        }
    }

    Some(DetectedLink {
        start_col,
        end_col,
        raw_text,
        target: LinkTarget::Url(uri.to_string()),
    })
}

fn is_safe_osc8_uri(uri: &str) -> bool {
    let lower_prefix = |prefix: &str| {
        uri.len() > prefix.len()
            && uri.is_char_boundary(prefix.len())
            && uri[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    lower_prefix("http://")
        || lower_prefix("https://")
        || lower_prefix("file://")
        || lower_prefix("mailto:")
}

fn pointer_alt_held(ui: &Ui<'_>, state: &TerminalViewState) -> bool {
    if state.test_alt_override {
        return true;
    }
    if ui.input().shortcuts.iter().any(|s| s.mods.alt) {
        return true;
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetAsyncKeyState(v_key: i32) -> i16;
        }
        const VK_MENU: i32 = 0x12;
        if ui.window_focused() && (unsafe { GetAsyncKeyState(VK_MENU) } as u16 & 0x8000) != 0 {
            return true;
        }
    }
    false
}

/// Render per-cell underline variants with global-X phase continuity across adjacent cells:
/// solid, double, smooth sine-wave `UNDERCURL` (LSP diagnostics), `DOTTED`, and `DASHED`.
#[allow(clippy::too_many_arguments)]
fn paint_cell_underline(
    frame: &mut Frame<'_>,
    cell_x: f32,
    grid_x: f32,
    row_y: f32,
    span_w: f32,
    cell_w: f32,
    line_h: f32,
    baseline_y: f32,
    descent: f32,
    hairline: f32,
    flags: CellStyleFlags,
    color: Color,
    clip: Rect,
) {
    let uy = (baseline_y + (descent * 0.45).max(1.5)).min(row_y + line_h - hairline);

    if flags.contains(CellStyleFlags::UNDERCURL) {
        let period = cell_w.max(6.0);
        let amp = (descent * 0.36).clamp(1.2, 2.5);
        let stroke_w = (hairline * 1.15).max(1.0);
        let cy = (baseline_y + (descent * 0.54).max(1.8))
            .min(row_y + line_h - amp - stroke_w * 0.6)
            .max(row_y + amp + stroke_w * 0.6);
        let cell_clip = Rect::new(cell_x, row_y, span_w, line_h).intersect(clip);
        let start_x = cell_x - 1.0;
        let end_x = cell_x + span_w + 1.0;
        let steps = ((end_x - start_x) / 1.25).ceil().max(6.0) as usize;
        let mut path = Path::new();
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = start_x + (end_x - start_x) * t;
            let phase = ((x - grid_x) / period) * std::f32::consts::TAU;
            let y = cy + amp * phase.sin();
            if i == 0 {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
        }
        frame.stroke_path(
            &path,
            StrokeStyle::new(stroke_w)
                .cap(LineCap::Round)
                .join(LineJoin::Round),
            color,
            cell_clip,
        );
    } else if flags.contains(CellStyleFlags::DOUBLE_UNDERLINE) {
        frame.rect(
            Rect::new(cell_x, uy - hairline * 1.5, span_w, hairline),
            color,
        );
        frame.rect(
            Rect::new(cell_x, uy + hairline * 0.5, span_w, hairline),
            color,
        );
    } else if flags.contains(CellStyleFlags::DOTTED_UNDERLINE) {
        let dot_w = (hairline * 1.45).max(1.2);
        let step = (dot_w * 2.4).max(3.0);
        let x_end = cell_x + span_w;
        let first_idx = ((cell_x - grid_x) / step).floor() as i32;
        let mut idx = first_idx;
        loop {
            let sx = grid_x + idx as f32 * step;
            if sx >= x_end {
                break;
            }
            let ex = (sx + dot_w).min(x_end);
            let clipped_sx = sx.max(cell_x);
            if ex > clipped_sx {
                frame.rect(
                    Rect::new(clipped_sx, uy, ex - clipped_sx, hairline.max(1.0)),
                    color,
                );
            }
            idx += 1;
        }
    } else if flags.contains(CellStyleFlags::DASHED_UNDERLINE) {
        let dash_w = (cell_w * 0.55).max(3.5);
        let step = dash_w + (cell_w * 0.35).max(2.5);
        let x_end = cell_x + span_w;
        let first_idx = ((cell_x - grid_x) / step).floor() as i32;
        let mut idx = first_idx;
        loop {
            let sx = grid_x + idx as f32 * step;
            if sx >= x_end {
                break;
            }
            let ex = (sx + dash_w).min(x_end);
            let clipped_sx = sx.max(cell_x);
            if ex > clipped_sx {
                frame.rect(
                    Rect::new(clipped_sx, uy, ex - clipped_sx, hairline.max(1.0)),
                    color,
                );
            }
            idx += 1;
        }
    } else {
        frame.rect(Rect::new(cell_x, uy, span_w, hairline), color);
    }
}

/// Draw seamless, pixel-snapped native vector geometry for TUI graphical Unicode blocks:
/// - **Box-Drawing (`U+2500..=U+257F`)**: light/heavy/double strokes, junctions, rounded corners,
///   dashed lines, and diagonals, flush to cell edges even when `line_height > 1.0`.
/// - **Block Elements (`U+2580..=U+259F`)**: 1/8..8/8 bars, halves, quadrants, and alpha shades.
/// - **Braille Patterns (`U+2800..=U+28FF`)**: exact 2×4 dot matrices for high-FPS `btop` graphs.
///
/// Returns `true` if `ch` was rendered natively (skipping font fallback lookup).
pub fn paint_tui_vector_glyph(
    frame: &mut Frame<'_>,
    cell_rect: Rect,
    ch: char,
    fg_color: Color,
    clip: Rect,
) -> bool {
    let cp = ch as u32;
    let is_box = (0x2500..=0x257F).contains(&cp);
    let is_block = (0x2580..=0x259F).contains(&cp);
    let is_braille = (0x2800..=0x28FF).contains(&cp);
    if !is_box && !is_block && !is_braille {
        return false;
    }
    if cell_rect.w <= 0.0 || cell_rect.h <= 0.0 {
        return true;
    }

    let scale = frame.scale().max(0.5);
    let x0 = snap_edge_to_pixel(cell_rect.x, scale);
    let y0 = snap_edge_to_pixel(cell_rect.y, scale);
    let x1 = snap_edge_to_pixel(cell_rect.right(), scale);
    let y1 = snap_edge_to_pixel(cell_rect.bottom(), scale);
    let w = (x1 - x0).max(1.0 / scale);
    let h = (y1 - y0).max(1.0 / scale);

    if is_block {
        paint_block_element(frame, x0, y0, x1, y1, w, h, scale, cp, fg_color);
        return true;
    }
    if is_braille {
        paint_braille_pattern(frame, x0, y0, w, h, scale, (cp - 0x2800) as u8, fg_color);
        return true;
    }

    paint_box_drawing(frame, x0, y0, x1, y1, w, h, scale, cp, fg_color, clip);
    true
}

#[allow(clippy::too_many_arguments)]
fn paint_block_element(
    frame: &mut Frame<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    w: f32,
    h: f32,
    scale: f32,
    cp: u32,
    color: Color,
) {
    let xm = snap_edge_to_pixel(x0 + w * 0.5, scale);
    let ym = snap_edge_to_pixel(y0 + h * 0.5, scale);
    match cp {
        // ▀ Upper half block
        0x2580 => frame.rect(Rect::new(x0, y0, x1 - x0, (ym - y0).max(1.0 / scale)), color),
        // ▁..▇ Lower 1/8..7/8 blocks
        0x2581..=0x2587 => {
            let k = (cp - 0x2580) as f32;
            let yt = snap_edge_to_pixel(y1 - h * (k / 8.0), scale);
            frame.rect(
                Rect::new(x0, yt, x1 - x0, (y1 - yt).max(1.0 / scale)),
                color,
            );
        }
        // █ Full block
        0x2588 => frame.rect(Rect::new(x0, y0, x1 - x0, y1 - y0), color),
        // ▉..▏ Left 7/8..1/8 blocks
        0x2589..=0x258F => {
            let k = (8 - (cp - 0x2588)) as f32;
            let xr = snap_edge_to_pixel(x0 + w * (k / 8.0), scale);
            frame.rect(
                Rect::new(x0, y0, (xr - x0).max(1.0 / scale), y1 - y0),
                color,
            );
        }
        // ▐ Right half block
        0x2590 => frame.rect(Rect::new(xm, y0, (x1 - xm).max(1.0 / scale), y1 - y0), color),
        // ░▒▓ Shade blocks (25%, 50%, 75%)
        0x2591 => frame.rect(Rect::new(x0, y0, x1 - x0, y1 - y0), color.alpha(color.a * 0.25)),
        0x2592 => frame.rect(Rect::new(x0, y0, x1 - x0, y1 - y0), color.alpha(color.a * 0.50)),
        0x2593 => frame.rect(Rect::new(x0, y0, x1 - x0, y1 - y0), color.alpha(color.a * 0.75)),
        // ▔ Upper 1/8 block
        0x2594 => {
            let yb = snap_edge_to_pixel(y0 + h / 8.0, scale);
            frame.rect(
                Rect::new(x0, y0, x1 - x0, (yb - y0).max(1.0 / scale)),
                color,
            );
        }
        // ▕ Right 1/8 block
        0x2595 => {
            let xl = snap_edge_to_pixel(x1 - w / 8.0, scale);
            frame.rect(
                Rect::new(xl, y0, (x1 - xl).max(1.0 / scale), y1 - y0),
                color,
            );
        }
        // ▖..▟ Quadrant blocks (bit0=UL, bit1=UR, bit2=LL, bit3=LR)
        0x2596..=0x259F => {
            const QUADRANTS: [u8; 10] = [
                0b0100, // ▖ LL
                0b1000, // ▗ LR
                0b0001, // ▘ UL
                0b1101, // ▙ UL|LL|LR
                0b1001, // ▚ UL|LR
                0b0111, // ▛ UL|UR|LL
                0b1011, // ▜ UL|UR|LR
                0b0010, // ▝ UR
                0b0110, // ▞ UR|LL
                0b1110, // ▟ UR|LL|LR
            ];
            let mask = QUADRANTS[(cp - 0x2596) as usize];
            if (mask & 0b0001) != 0 {
                frame.rect(Rect::new(x0, y0, xm - x0, ym - y0), color);
            }
            if (mask & 0b0010) != 0 {
                frame.rect(Rect::new(xm, y0, x1 - xm, ym - y0), color);
            }
            if (mask & 0b0100) != 0 {
                frame.rect(Rect::new(x0, ym, xm - x0, y1 - ym), color);
            }
            if (mask & 0b1000) != 0 {
                frame.rect(Rect::new(xm, ym, x1 - xm, y1 - ym), color);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_braille_pattern(
    frame: &mut Frame<'_>,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    scale: f32,
    bits: u8,
    color: Color,
) {
    if bits == 0 {
        return;
    }
    let cell_px_w = (w * scale).round().max(2.0);
    let cell_px_h = (h * scale).round().max(4.0);
    let dot_px_w = (cell_px_w * 0.34)
        .round()
        .clamp(1.0, (cell_px_w * 0.45).floor().max(1.0));
    let dot_px_h = (cell_px_h * 0.17)
        .round()
        .clamp(1.0, (cell_px_h * 0.22).floor().max(1.0));
    let dw = dot_px_w / scale;
    let dh = dot_px_h / scale;

    // Standard Unicode Braille 2×4 dot mapping: (bit_mask, col 0..2, row 0..4)
    const DOTS: [(u8, u8, u8); 8] = [
        (0x01, 0, 0),
        (0x02, 0, 1),
        (0x04, 0, 2),
        (0x40, 0, 3),
        (0x08, 1, 0),
        (0x10, 1, 1),
        (0x20, 1, 2),
        (0x80, 1, 3),
    ];
    for (mask, c, r) in DOTS {
        if (bits & mask) != 0 {
            let px_cx = (c as f32 + 0.5) * cell_px_w * 0.5;
            let px_cy = (r as f32 + 0.5) * cell_px_h * 0.25;
            let dx = (x0 * scale + px_cx - dot_px_w * 0.5).round() / scale;
            let dy = (y0 * scale + px_cy - dot_px_h * 0.5).round() / scale;
            frame.rect(Rect::new(dx, dy, dw, dh), color);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoxArm {
    None,
    Light,
    Heavy,
    Double,
}

fn box_drawing_arms(cp: u32) -> Option<(BoxArm, BoxArm, BoxArm, BoxArm)> {
    use BoxArm::{Double as D, Heavy as H, Light as L, None as N};
    let arms = match cp {
        0x2500 => (L, L, N, N), // ─
        0x2501 => (H, H, N, N), // ━
        0x2502 => (N, N, L, L), // │
        0x2503 => (N, N, H, H), // ┃
        0x250C => (N, L, N, L), // ┌
        0x250D => (N, H, N, L), // ┍
        0x250E => (N, L, N, H), // ┎
        0x250F => (N, H, N, H), // ┏
        0x2510 => (L, N, N, L), // ┐
        0x2511 => (H, N, N, L), // ┑
        0x2512 => (L, N, N, H), // ┒
        0x2513 => (H, N, N, H), // ┓
        0x2514 => (N, L, L, N), // └
        0x2515 => (N, H, L, N), // ┕
        0x2516 => (N, L, H, N), // ┖
        0x2517 => (N, H, H, N), // ┗
        0x2518 => (L, N, L, N), // ┘
        0x2519 => (H, N, L, N), // ┙
        0x251A => (L, N, H, N), // ┚
        0x251B => (H, N, H, N), // ┛
        0x251C => (N, L, L, L), // ├
        0x251D => (N, H, L, L), // ┝
        0x251E => (N, L, H, L), // ┞
        0x251F => (N, L, L, H), // ┟
        0x2520 => (N, L, H, H), // ┠
        0x2521 => (N, H, H, L), // ┡
        0x2522 => (N, H, L, H), // ┢
        0x2523 => (N, H, H, H), // ┣
        0x2524 => (L, N, L, L), // ┤
        0x2525 => (H, N, L, L), // ┥
        0x2526 => (L, N, H, L), // ┦
        0x2527 => (L, N, L, H), // ┧
        0x2528 => (L, N, H, H), // ┨
        0x2529 => (H, N, H, L), // ┩
        0x252A => (H, N, L, H), // ┪
        0x252B => (H, N, H, H), // ┫
        0x252C => (L, L, N, L), // ┬
        0x252D => (H, L, N, L), // ┭
        0x252E => (L, H, N, L), // ┮
        0x252F => (H, H, N, L), // ┯
        0x2530 => (L, L, N, H), // ┰
        0x2531 => (H, L, N, H), // ┱
        0x2532 => (L, H, N, H), // ┲
        0x2533 => (H, H, N, H), // ┳
        0x2534 => (L, L, L, N), // ┴
        0x2535 => (H, L, L, N), // ┵
        0x2536 => (L, H, L, N), // ┶
        0x2537 => (H, H, L, N), // ┷
        0x2538 => (L, L, H, N), // ┸
        0x2539 => (H, L, H, N), // ┹
        0x253A => (L, H, H, N), // ┺
        0x253B => (H, H, H, N), // ┻
        0x253C => (L, L, L, L), // ┼
        0x253D => (H, L, L, L), // ┽
        0x253E => (L, H, L, L), // ┾
        0x253F => (H, H, L, L), // ┿
        0x2540 => (L, L, H, L), // ╀
        0x2541 => (L, L, L, H), // ╁
        0x2542 => (L, L, H, H), // ╂
        0x2543 => (H, L, H, L), // ╃
        0x2544 => (L, H, H, L), // ╄
        0x2545 => (H, L, L, H), // ╅
        0x2546 => (L, H, L, H), // ╆
        0x2547 => (H, H, H, L), // ╇
        0x2548 => (H, H, L, H), // ╈
        0x2549 => (H, L, H, H), // ╉
        0x254A => (L, H, H, H), // ╊
        0x254B => (H, H, H, H), // ╋
        0x2550 => (D, D, N, N), // ═
        0x2551 => (N, N, D, D), // ║
        0x2552 => (N, D, N, L), // ╒
        0x2553 => (N, L, N, D), // ╓
        0x2554 => (N, D, N, D), // ╔
        0x2555 => (D, N, N, L), // ╕
        0x2556 => (L, N, N, D), // ╖
        0x2557 => (D, N, N, D), // ╗
        0x2558 => (N, D, L, N), // ╘
        0x2559 => (N, L, D, N), // ╙
        0x255A => (N, D, D, N), // ╚
        0x255B => (D, N, L, N), // ╛
        0x255C => (L, N, D, N), // ╜
        0x255D => (D, N, D, N), // ╝
        0x255E => (N, D, L, L), // ╞
        0x255F => (N, L, D, D), // ╟
        0x2560 => (N, D, D, D), // ╠
        0x2561 => (D, N, L, L), // ╡
        0x2562 => (L, N, D, D), // ╢
        0x2563 => (D, N, D, D), // ╣
        0x2564 => (D, D, N, L), // ╤
        0x2565 => (L, L, N, D), // ╥
        0x2566 => (D, D, N, D), // ╦
        0x2567 => (D, D, L, N), // ╧
        0x2568 => (L, L, D, N), // ╨
        0x2569 => (D, D, D, N), // ╩
        0x256A => (D, D, L, L), // ╪
        0x256B => (L, L, D, D), // ╫
        0x256C => (D, D, D, D), // ╬
        0x2574 => (L, N, N, N), // ╴
        0x2575 => (N, N, L, N), // ╵
        0x2576 => (N, L, N, N), // ╶
        0x2577 => (N, N, N, L), // ╷
        0x2578 => (H, N, N, N), // ╸
        0x2579 => (N, N, H, N), // ╹
        0x257A => (N, H, N, N), // ╺
        0x257B => (N, N, N, H), // ╻
        0x257C => (L, H, N, N), // ╼
        0x257D => (N, N, L, H), // ╽
        0x257E => (H, L, N, N), // ╾
        0x257F => (N, N, H, L), // ╿
        _ => return None,
    };
    Some(arms)
}

#[allow(clippy::too_many_arguments)]
fn paint_box_drawing(
    frame: &mut Frame<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    w: f32,
    h: f32,
    scale: f32,
    cp: u32,
    color: Color,
    clip: Rect,
) {
    let tl_px = (w * scale * 0.13).round().clamp(1.0, (2.0 * scale).max(2.0));
    let tl = tl_px / scale;
    let th = (tl_px * 2.0).min((w * scale * 0.36).max(tl_px + 1.0)) / scale;
    let cx = snap_edge_to_pixel((x0 + x1) * 0.5, scale);
    let cy = snap_edge_to_pixel((y0 + y1) * 0.5, scale);
    let cell_clip = Rect::new(x0, y0, w, h).intersect(clip);

    // 1. Rounded corners (╭ ╮ ╯ ╰): circular quarter-arc with seamless flush edge tails.
    if matches!(cp, 0x256D..=0x2570) {
        let r = ((x1 - cx).min(y1 - cy)).min((cx - x0).min(cy - y0)).max(1.0 / scale);
        let k = r * BEZIER_ARC_KAPPA;
        let mut path = Path::new();
        match cp {
            // ╭ right -> down
            0x256D => {
                path.move_to(x1, cy)
                    .line_to(cx + r, cy)
                    .cubic_to(cx + r - k, cy, cx, cy + r - k, cx, cy + r)
                    .line_to(cx, y1);
            }
            // ╮ left -> down
            0x256E => {
                path.move_to(x0, cy)
                    .line_to(cx - r, cy)
                    .cubic_to(cx - r + k, cy, cx, cy + r - k, cx, cy + r)
                    .line_to(cx, y1);
            }
            // ╯ left -> up
            0x256F => {
                path.move_to(x0, cy)
                    .line_to(cx - r, cy)
                    .cubic_to(cx - r + k, cy, cx, cy - r + k, cx, cy - r)
                    .line_to(cx, y0);
            }
            // ╰ right -> up
            0x2570 => {
                path.move_to(x1, cy)
                    .line_to(cx + r, cy)
                    .cubic_to(cx + r - k, cy, cx, cy - r + k, cx, cy - r)
                    .line_to(cx, y0);
            }
            _ => {}
        }
        frame.stroke_path(
            &path,
            StrokeStyle::new(tl).cap(LineCap::Butt).join(LineJoin::Round),
            color,
            cell_clip,
        );
        return;
    }

    // 2. Diagonals (╱ ╲ ╳)
    if matches!(cp, 0x2571..=0x2573) {
        let mut path = Path::new();
        if cp == 0x2571 || cp == 0x2573 {
            path.move_to(x0, y1).line_to(x1, y0);
        }
        if cp == 0x2572 || cp == 0x2573 {
            path.move_to(x0, y0).line_to(x1, y1);
        }
        frame.stroke_path(
            &path,
            StrokeStyle::new(tl).cap(LineCap::Butt),
            color,
            cell_clip,
        );
        return;
    }

    // 3. Dashed box lines (┄┅┆┇┈┉┊┋╌╍╎╏)
    let dashed = match cp {
        0x2504 => Some((true, 3usize, tl)),
        0x2505 => Some((true, 3, th)),
        0x2506 => Some((false, 3, tl)),
        0x2507 => Some((false, 3, th)),
        0x2508 => Some((true, 4, tl)),
        0x2509 => Some((true, 4, th)),
        0x250A => Some((false, 4, tl)),
        0x250B => Some((false, 4, th)),
        0x254C => Some((true, 2, tl)),
        0x254D => Some((true, 2, th)),
        0x254E => Some((false, 2, tl)),
        0x254F => Some((false, 2, th)),
        _ => None,
    };
    if let Some((horiz, count, thick)) = dashed {
        let half = thick * 0.5;
        if horiz {
            let seg = w / count as f32;
            let dash = (seg * 0.62).max(1.0 / scale);
            let sy = snap_edge_to_pixel(cy - half, scale);
            for i in 0..count {
                let dx = snap_edge_to_pixel(x0 + i as f32 * seg, scale);
                let ex = snap_edge_to_pixel(dx + dash, scale).min(x1);
                if ex > dx {
                    frame.rect(Rect::new(dx, sy, ex - dx, thick), color);
                }
            }
        } else {
            let seg = h / count as f32;
            let dash = (seg * 0.62).max(1.0 / scale);
            let sx = snap_edge_to_pixel(cx - half, scale);
            for i in 0..count {
                let dy = snap_edge_to_pixel(y0 + i as f32 * seg, scale);
                let ey = snap_edge_to_pixel(dy + dash, scale).min(y1);
                if ey > dy {
                    frame.rect(Rect::new(sx, dy, thick, ey - dy), color);
                }
            }
        }
        return;
    }

    // 4. All solid Light / Heavy / Double arms & junctions via exact 4-arm model.
    let Some((left, right, up, down)) = box_drawing_arms(cp) else {
        return;
    };

    let arm_thick = |a: BoxArm| match a {
        BoxArm::Heavy => th,
        BoxArm::Light | BoxArm::Double => tl,
        BoxArm::None => 0.0,
    };
    let max_v_half = arm_thick(up).max(arm_thick(down)) * 0.5;
    let max_h_half = arm_thick(left).max(arm_thick(right)) * 0.5;

    let d_off_px = ((tl_px * 1.5).round()).max(2.0).min((w * scale * 0.28).floor().max(1.5));
    let d_off = d_off_px / scale;
    let half_tl = tl * 0.5;

    let h_rect = |frame: &mut Frame<'_>, sx: f32, ex: f32, center_y: f32, thick: f32| {
        if ex > sx {
            let ry = snap_edge_to_pixel(center_y - thick * 0.5, scale);
            frame.rect(Rect::new(sx, ry, ex - sx, thick), color);
        }
    };
    let v_rect = |frame: &mut Frame<'_>, center_x: f32, sy: f32, ey: f32, thick: f32| {
        if ey > sy {
            let rx = snap_edge_to_pixel(center_x - thick * 0.5, scale);
            frame.rect(Rect::new(rx, sy, thick, ey - sy), color);
        }
    };

    // Left arm
    match left {
        BoxArm::Light | BoxArm::Heavy => {
            let t = arm_thick(left);
            let ex = if up == BoxArm::Double || down == BoxArm::Double {
                cx - d_off + half_tl
            } else if right != BoxArm::None {
                cx
            } else {
                cx + max_v_half.max(t * 0.5)
            };
            h_rect(frame, x0, ex, cy, t);
        }
        BoxArm::Double => {
            let top_ex = if up == BoxArm::Double {
                cx - d_off + half_tl
            } else if right == BoxArm::None && down == BoxArm::Double {
                cx + d_off + half_tl
            } else if right == BoxArm::None {
                cx + max_v_half.max(half_tl)
            } else {
                cx
            };
            let bot_ex = if down == BoxArm::Double {
                cx - d_off + half_tl
            } else if right == BoxArm::None && up == BoxArm::Double {
                cx + d_off + half_tl
            } else if right == BoxArm::None {
                cx + max_v_half.max(half_tl)
            } else {
                cx
            };
            h_rect(frame, x0, top_ex, cy - d_off, tl);
            h_rect(frame, x0, bot_ex, cy + d_off, tl);
        }
        BoxArm::None => {}
    }

    // Right arm
    match right {
        BoxArm::Light | BoxArm::Heavy => {
            let t = arm_thick(right);
            let sx = if up == BoxArm::Double || down == BoxArm::Double {
                cx + d_off - half_tl
            } else if left != BoxArm::None {
                cx
            } else {
                cx - max_v_half.max(t * 0.5)
            };
            h_rect(frame, sx, x1, cy, t);
        }
        BoxArm::Double => {
            let top_sx = if up == BoxArm::Double {
                cx + d_off - half_tl
            } else if left == BoxArm::None && down == BoxArm::Double {
                cx - d_off - half_tl
            } else if left == BoxArm::None {
                cx - max_v_half.max(half_tl)
            } else {
                cx
            };
            let bot_sx = if down == BoxArm::Double {
                cx + d_off - half_tl
            } else if left == BoxArm::None && up == BoxArm::Double {
                cx - d_off - half_tl
            } else if left == BoxArm::None {
                cx - max_v_half.max(half_tl)
            } else {
                cx
            };
            h_rect(frame, top_sx, x1, cy - d_off, tl);
            h_rect(frame, bot_sx, x1, cy + d_off, tl);
        }
        BoxArm::None => {}
    }

    // Up arm
    match up {
        BoxArm::Light | BoxArm::Heavy => {
            let t = arm_thick(up);
            let ey = if left == BoxArm::Double || right == BoxArm::Double {
                cy - d_off + half_tl
            } else if down != BoxArm::None {
                cy
            } else {
                cy + max_h_half.max(t * 0.5)
            };
            v_rect(frame, cx, y0, ey, t);
        }
        BoxArm::Double => {
            let left_ey = if left == BoxArm::Double {
                cy - d_off + half_tl
            } else if down == BoxArm::None && right == BoxArm::Double {
                cy + d_off + half_tl
            } else if down == BoxArm::None {
                cy + max_h_half.max(half_tl)
            } else {
                cy
            };
            let right_ey = if right == BoxArm::Double {
                cy - d_off + half_tl
            } else if down == BoxArm::None && left == BoxArm::Double {
                cy + d_off + half_tl
            } else if down == BoxArm::None {
                cy + max_h_half.max(half_tl)
            } else {
                cy
            };
            v_rect(frame, cx - d_off, y0, left_ey, tl);
            v_rect(frame, cx + d_off, y0, right_ey, tl);
        }
        BoxArm::None => {}
    }

    // Down arm
    match down {
        BoxArm::Light | BoxArm::Heavy => {
            let t = arm_thick(down);
            let sy = if left == BoxArm::Double || right == BoxArm::Double {
                cy + d_off - half_tl
            } else if up != BoxArm::None {
                cy
            } else {
                cy - max_h_half.max(t * 0.5)
            };
            v_rect(frame, cx, sy, y1, t);
        }
        BoxArm::Double => {
            let left_sy = if left == BoxArm::Double {
                cy + d_off - half_tl
            } else if up == BoxArm::None && right == BoxArm::Double {
                cy - d_off - half_tl
            } else if up == BoxArm::None {
                cy - max_h_half.max(half_tl)
            } else {
                cy
            };
            let right_sy = if right == BoxArm::Double {
                cy + d_off - half_tl
            } else if up == BoxArm::None && left == BoxArm::Double {
                cy - d_off - half_tl
            } else if up == BoxArm::None {
                cy - max_h_half.max(half_tl)
            } else {
                cy
            };
            v_rect(frame, cx - d_off, left_sy, y1, tl);
            v_rect(frame, cx + d_off, right_sy, y1, tl);
        }
        BoxArm::None => {}
    }
}

#[inline]
fn round_half_up_i32(v: f32) -> i32 {
    let floor = v.floor();
    let rounded = if v - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded as i32
}

fn is_valid_wallpaper(wp: &WallpaperBackdrop, frame_scale: f32) -> bool {
    if wp.width_px == 0
        || wp.height_px == 0
        || wp.width_px > 65_536
        || wp.height_px > 65_536
        || !wp.scale.is_finite()
        || wp.scale <= 0.0
        || !wp.origin_logical.0.is_finite()
        || !wp.origin_logical.1.is_finite()
    {
        return false;
    }

    let ox_px = (wp.origin_logical.0 * frame_scale).round();
    let oy_px = (wp.origin_logical.1 * frame_scale).round();
    if !ox_px.is_finite()
        || !oy_px.is_finite()
        || ox_px.abs() > 10_000_000.0
        || oy_px.abs() > 10_000_000.0
    {
        return false;
    }

    let Some(expected_bytes) = (wp.width_px as usize)
        .checked_mul(wp.height_px as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return false;
    };
    wp.rgba.len() >= expected_bytes
}

/// 1-pass opaque wallpaper blit fast-path: when `wp` is pre-tinted (`tint.a <= 0.001`),
/// matches `frame_scale` 1:1, and covers every physical pixel of `rect`, overwrite `rect`
/// directly via one `frame.pixels(...)` call without redundant background fill or tint blend.
fn try_blit_pre_tinted_opaque_wallpaper(
    frame: &mut Frame<'_>,
    rect: Rect,
    wp: &WallpaperBackdrop,
    frame_scale: f32,
) -> bool {
    if !is_valid_wallpaper(wp, frame_scale)
        || !wp.tint.a.is_finite()
        || wp.tint.a > 0.001
        || (wp.scale - frame_scale).abs() >= 0.001
    {
        return false;
    }

    let wp_x0 = round_half_up_i32(wp.origin_logical.0 * frame_scale);
    let wp_y0 = round_half_up_i32(wp.origin_logical.1 * frame_scale);
    let wp_x1 = wp_x0 + wp.width_px as i32;
    let wp_y1 = wp_y0 + wp.height_px as i32;
    let r_x0 = round_half_up_i32(rect.x * frame_scale);
    let r_y0 = round_half_up_i32(rect.y * frame_scale);
    let r_x1 = round_half_up_i32((rect.x + rect.w) * frame_scale);
    let r_y1 = round_half_up_i32((rect.y + rect.h) * frame_scale);

    if wp_x0 > r_x0 || wp_y0 > r_y0 || wp_x1 < r_x1 || wp_y1 < r_y1 {
        return false;
    }

    frame.pixels(wp.origin_logical, wp.width_px, wp.height_px, &wp.rgba, rect);
    true
}
/// Blit the aligned sub-rectangle of `wp.rgba` covering `rect` relative to `wp.origin_logical`,
/// then overlay `wp.tint` for guaranteed text legibility in both dark and light themes.
fn blit_wallpaper_backdrop(
    frame: &mut Frame<'_>,
    rect: Rect,
    wp: &WallpaperBackdrop,
    frame_scale: f32,
) {
    if !is_valid_wallpaper(wp, frame_scale) {
        return;
    }

    if (wp.scale - frame_scale).abs() < 0.001 {
        frame.pixels(wp.origin_logical, wp.width_px, wp.height_px, &wp.rgba, rect);
    } else {
        let dst = Rect::new(
            wp.origin_logical.0,
            wp.origin_logical.1,
            wp.width_px as f32 / wp.scale,
            wp.height_px as f32 / wp.scale,
        );
        frame.pixels_scaled(dst, wp.width_px, wp.height_px, &wp.rgba, rect);
    }

    if wp.tint.a.is_finite() && wp.tint.a > 0.001 {
        frame.rect(rect, wp.tint);
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_ascii_run(
    frame: &mut Frame<'_>,
    ascii_buf: &mut String,
    run_style: &mut Option<(Font, Color)>,
    run_start: usize,
    grid_x: f32,
    baseline_y: f32,
    cell_w: f32,
    clip: Rect,
) {
    if let Some((font, fg)) = run_style.take() {
        let trimmed = ascii_buf.trim_end_matches(' ');
        if !trimmed.is_empty() {
            let run_x = grid_x + run_start as f32 * cell_w;
            frame.cell_ascii_run(font, (run_x, baseline_y), cell_w, trimmed, fg, clip);
        }
    }
    ascii_buf.clear();
}

fn resolve_cell_bg(
    cell: &lovely_term::RenderCell,
    tokens: &UiTokens,
    palette: &ThemePalette,
) -> Option<Color> {
    if cell.search_current {
        return Some(tokens.search_current_bg);
    }
    if cell.search_match {
        return Some(tokens.search_match_bg);
    }
    if cell.selected {
        return Some(tokens.selection_bg);
    }

    let inv = cell.flags.is_inverse();
    let effective_bg_term = if inv { cell.fg } else { cell.bg };
    if !inv && effective_bg_term.is_default_bg() {
        if let Some(hl) = cell.highlight
            && let Some(hl_bg) = hl.bg
        {
            return Some(rgba_to_cpui(hl_bg));
        }
        return None;
    }

    let rgb = effective_bg_term.resolve_rgb(palette, false, false, false);
    Some(rgb_to_cpui(rgb))
}

fn resolve_cell_font_and_fg(
    cell: &lovely_term::RenderCell,
    base_font: Font,
    palette: &ThemePalette,
) -> (Font, Color) {
    let inv = cell.flags.is_inverse();
    let bold = cell.flags.is_bold() || cell.highlight.is_some_and(|h| h.bold);
    let italic = cell.flags.is_italic();
    let dim = cell.flags.is_dim();

    let mut font = base_font;
    if bold {
        font = font.bold();
    }
    if italic {
        font = font.italic();
    }

    if !inv
        && let Some(hl) = cell.highlight
        && let Some(hl_fg) = hl.fg
    {
        return (font, rgb_to_cpui(hl_fg));
    }

    let fg_term = if inv { cell.bg } else { cell.fg };
    let rgb = fg_term.resolve_rgb(palette, true, bold, dim);
    (font, rgb_to_cpui(rgb))
}

fn is_oversized_icon_glyph(c: char) -> bool {
    matches!(
        c as u32,
        0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x2600..=0x27BF
    )
}

fn cpui_mods_to_term(m: Mods) -> InputModifiers {
    InputModifiers {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
    }
}

fn is_paste_shortcut(sc: Shortcut) -> bool {
    matches!(sc.key, CpuiKeyCode::Char('v') if sc.mods.ctrl && !sc.mods.alt)
        || matches!(sc.key, CpuiKeyCode::Named(Key::Insert) if sc.mods.shift && !sc.mods.ctrl)
}

fn cpui_key_to_term(key: Key) -> Option<TermKey> {
    match key {
        Key::Up => Some(TermKey::Up),
        Key::Down => Some(TermKey::Down),
        Key::Left => Some(TermKey::Left),
        Key::Right => Some(TermKey::Right),
        Key::Home => Some(TermKey::Home),
        Key::End => Some(TermKey::End),
        Key::Insert => Some(TermKey::Insert),
        Key::Delete => Some(TermKey::Delete),
        Key::PageUp => Some(TermKey::PageUp),
        Key::PageDown => Some(TermKey::PageDown),
        Key::Enter => Some(TermKey::Enter),
        Key::Backspace => Some(TermKey::Backspace),
        Key::Tab => Some(TermKey::Tab),
        Key::Escape => Some(TermKey::Escape),
        Key::F1 => Some(TermKey::F(1)),
        Key::F2 => Some(TermKey::F(2)),
        Key::F3 => Some(TermKey::F(3)),
        Key::F4 => Some(TermKey::F(4)),
        Key::F5 => Some(TermKey::F(5)),
        Key::F6 => Some(TermKey::F(6)),
        Key::F7 => Some(TermKey::F(7)),
        Key::F8 => Some(TermKey::F(8)),
        Key::F9 => Some(TermKey::F(9)),
        Key::F10 => Some(TermKey::F(10)),
        Key::F11 => Some(TermKey::F(11)),
        Key::F12 => Some(TermKey::F(12)),
        _ => None,
    }
}
