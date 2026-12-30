//! UI-decoupled terminal render snapshot types.
//!
//! Produced once per frame under a brief lock on `TerminalSession` so CPUI software
//! rendering never blocks the background PTY reader thread.

use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags as AlacrittyFlags;
use alacritty_terminal::term::color::Colors as AlacrittyColors;
use alacritty_terminal::vte::ansi::{
    Color as VteColor, CursorShape as VteCursorShape, NamedColor, Rgb,
};
use lovely_config::{ColorRgb, ColorRgba, ThemePalette};

/// Resolved or palette-indexed terminal cell color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermColor {
    DefaultFg,
    DefaultBg,
    /// Standard 16-color ANSI palette index (`0..=15`).
    Named(u8),
    /// Extended 256-color palette index (`0..=255`).
    Indexed(u8),
    /// Explicit 24-bit truecolor RGB.
    Rgb(u8, u8, u8),
}

impl TermColor {
    /// Convert an `alacritty_terminal` VTE color + runtime OSC 4/10/11/12 overrides into [`TermColor`].
    pub fn from_vte(color: VteColor, overrides: &AlacrittyColors) -> Self {
        match color {
            VteColor::Spec(Rgb { r, g, b }) => Self::Rgb(r, g, b),
            VteColor::Indexed(idx) => {
                if let Some(Rgb { r, g, b }) = overrides[idx as usize] {
                    Self::Rgb(r, g, b)
                } else {
                    Self::Indexed(idx)
                }
            }
            VteColor::Named(named) => {
                if let Some(Rgb { r, g, b }) = overrides[named] {
                    return Self::Rgb(r, g, b);
                }
                match named {
                    NamedColor::Foreground | NamedColor::BrightForeground => Self::DefaultFg,
                    NamedColor::Background => Self::DefaultBg,
                    NamedColor::DimForeground => Self::DefaultFg,
                    NamedColor::Cursor => Self::DefaultFg,
                    NamedColor::Black | NamedColor::DimBlack => Self::Named(0),
                    NamedColor::Red | NamedColor::DimRed => Self::Named(1),
                    NamedColor::Green | NamedColor::DimGreen => Self::Named(2),
                    NamedColor::Yellow | NamedColor::DimYellow => Self::Named(3),
                    NamedColor::Blue | NamedColor::DimBlue => Self::Named(4),
                    NamedColor::Magenta | NamedColor::DimMagenta => Self::Named(5),
                    NamedColor::Cyan | NamedColor::DimCyan => Self::Named(6),
                    NamedColor::White | NamedColor::DimWhite => Self::Named(7),
                    NamedColor::BrightBlack => Self::Named(8),
                    NamedColor::BrightRed => Self::Named(9),
                    NamedColor::BrightGreen => Self::Named(10),
                    NamedColor::BrightYellow => Self::Named(11),
                    NamedColor::BrightBlue => Self::Named(12),
                    NamedColor::BrightMagenta => Self::Named(13),
                    NamedColor::BrightCyan => Self::Named(14),
                    NamedColor::BrightWhite => Self::Named(15),
                }
            }
        }
    }

    /// Resolve this color to concrete RGB against `theme`, applying optional bold-as-bright & dim.
    pub fn resolve_rgb(
        self,
        theme: &ThemePalette,
        bold_as_bright: bool,
        bold: bool,
        dim: bool,
    ) -> ColorRgb {
        let mut rgb = match self {
            Self::DefaultFg => theme.terminal_fg,
            Self::DefaultBg => theme.terminal_bg,
            Self::Named(idx) => {
                let effective = if bold_as_bright && bold && idx < 8 {
                    idx + 8
                } else {
                    idx
                };
                theme.ansi.resolve_256(effective)
            }
            Self::Indexed(idx) => {
                let effective = if bold_as_bright && bold && idx < 8 {
                    idx + 8
                } else {
                    idx
                };
                theme.ansi.resolve_256(effective)
            }
            Self::Rgb(r, g, b) => ColorRgb::new(r, g, b),
        };
        if dim {
            rgb = ColorRgb::new(
                (f32::from(rgb.r) * 0.66).round() as u8,
                (f32::from(rgb.g) * 0.66).round() as u8,
                (f32::from(rgb.b) * 0.66).round() as u8,
            );
        }
        rgb
    }

    /// True if this color represents the unstyled default terminal background.
    #[inline]
    pub const fn is_default_bg(self) -> bool {
        matches!(self, Self::DefaultBg)
    }
}

/// Compact bitflags wrapper describing terminal cell style and layout attributes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CellStyleFlags(pub u16);

impl CellStyleFlags {
    pub const EMPTY: Self = Self(0);
    pub const INVERSE: u16 = 1 << 0;
    pub const BOLD: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const WRAPLINE: u16 = 1 << 4;
    pub const WIDE_CHAR: u16 = 1 << 5;
    pub const WIDE_CHAR_SPACER: u16 = 1 << 6;
    pub const DIM: u16 = 1 << 7;
    pub const HIDDEN: u16 = 1 << 8;
    pub const STRIKEOUT: u16 = 1 << 9;
    pub const LEADING_WIDE_CHAR_SPACER: u16 = 1 << 10;
    pub const DOUBLE_UNDERLINE: u16 = 1 << 11;
    pub const UNDERCURL: u16 = 1 << 12;
    pub const DOTTED_UNDERLINE: u16 = 1 << 13;
    pub const DASHED_UNDERLINE: u16 = 1 << 14;
    pub const ALL_UNDERLINES: u16 = Self::UNDERLINE
        | Self::DOUBLE_UNDERLINE
        | Self::UNDERCURL
        | Self::DOTTED_UNDERLINE
        | Self::DASHED_UNDERLINE;

    pub fn from_alacritty(flags: AlacrittyFlags) -> Self {
        let mut bits = 0u16;
        if flags.contains(AlacrittyFlags::INVERSE) {
            bits |= Self::INVERSE;
        }
        if flags.contains(AlacrittyFlags::BOLD) {
            bits |= Self::BOLD;
        }
        if flags.contains(AlacrittyFlags::ITALIC) {
            bits |= Self::ITALIC;
        }
        if flags.contains(AlacrittyFlags::UNDERLINE) {
            bits |= Self::UNDERLINE;
        }
        if flags.contains(AlacrittyFlags::WRAPLINE) {
            bits |= Self::WRAPLINE;
        }
        if flags.contains(AlacrittyFlags::WIDE_CHAR) {
            bits |= Self::WIDE_CHAR;
        }
        if flags.contains(AlacrittyFlags::WIDE_CHAR_SPACER) {
            bits |= Self::WIDE_CHAR_SPACER;
        }
        if flags.contains(AlacrittyFlags::DIM) {
            bits |= Self::DIM;
        }
        if flags.contains(AlacrittyFlags::HIDDEN) {
            bits |= Self::HIDDEN;
        }
        if flags.contains(AlacrittyFlags::STRIKEOUT) {
            bits |= Self::STRIKEOUT;
        }
        if flags.contains(AlacrittyFlags::LEADING_WIDE_CHAR_SPACER) {
            bits |= Self::LEADING_WIDE_CHAR_SPACER;
        }
        if flags.contains(AlacrittyFlags::DOUBLE_UNDERLINE) {
            bits |= Self::DOUBLE_UNDERLINE;
        }
        if flags.contains(AlacrittyFlags::UNDERCURL) {
            bits |= Self::UNDERCURL;
        }
        if flags.contains(AlacrittyFlags::DOTTED_UNDERLINE) {
            bits |= Self::DOTTED_UNDERLINE;
        }
        if flags.contains(AlacrittyFlags::DASHED_UNDERLINE) {
            bits |= Self::DASHED_UNDERLINE;
        }
        Self(bits)
    }

    #[inline]
    pub const fn contains(self, mask: u16) -> bool {
        (self.0 & mask) == mask
    }

    #[inline]
    pub const fn intersects(self, mask: u16) -> bool {
        (self.0 & mask) != 0
    }

    #[inline]
    pub const fn is_bold(self) -> bool {
        self.contains(Self::BOLD)
    }

    #[inline]
    pub const fn is_italic(self) -> bool {
        self.contains(Self::ITALIC)
    }

    #[inline]
    pub const fn is_dim(self) -> bool {
        self.contains(Self::DIM)
    }

    #[inline]
    pub const fn is_inverse(self) -> bool {
        self.contains(Self::INVERSE)
    }

    #[inline]
    pub const fn is_hidden(self) -> bool {
        self.contains(Self::HIDDEN)
    }

    #[inline]
    pub const fn is_strikeout(self) -> bool {
        self.contains(Self::STRIKEOUT)
    }

    #[inline]
    pub const fn has_underline(self) -> bool {
        self.intersects(Self::ALL_UNDERLINES)
    }

    #[inline]
    pub const fn is_wide(self) -> bool {
        self.contains(Self::WIDE_CHAR)
    }

    #[inline]
    pub const fn is_spacer(self) -> bool {
        self.intersects(Self::WIDE_CHAR_SPACER | Self::LEADING_WIDE_CHAR_SPACER)
    }

    #[inline]
    pub const fn is_wrapline(self) -> bool {
        self.contains(Self::WRAPLINE)
    }
}

/// Optional live log-highlighter color/weight override applied to a cell on non-TUI rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightOverride {
    pub fg: Option<ColorRgb>,
    pub bg: Option<ColorRgba>,
    pub bold: bool,
}

/// Single visible terminal cell in a [`TerminalSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderCell {
    pub c: char,
    pub zerowidth: Option<Vec<char>>,
    pub fg: TermColor,
    pub bg: TermColor,
    pub underline_color: Option<TermColor>,
    pub hyperlink: Option<String>,
    pub flags: CellStyleFlags,
    pub selected: bool,
    pub search_match: bool,
    pub search_current: bool,
    pub highlight: Option<HighlightOverride>,
}

impl Default for RenderCell {
    fn default() -> Self {
        Self {
            c: ' ',
            zerowidth: None,
            fg: TermColor::DefaultFg,
            bg: TermColor::DefaultBg,
            underline_color: None,
            hyperlink: None,
            flags: CellStyleFlags::EMPTY,
            selected: false,
            search_match: false,
            search_current: false,
            highlight: None,
        }
    }
}

/// Rendered cursor shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

impl From<VteCursorShape> for CursorKind {
    fn from(value: VteCursorShape) -> Self {
        match value {
            VteCursorShape::Block => Self::Block,
            VteCursorShape::Underline => Self::Underline,
            VteCursorShape::Beam => Self::Beam,
            VteCursorShape::HollowBlock => Self::HollowBlock,
            VteCursorShape::Hidden => Self::Hidden,
        }
    }
}

/// Viewport-relative cursor state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub row: usize,
    pub col: usize,
    pub shape: CursorKind,
    pub visible: bool,
}

/// Visual status for an OSC 133 left-gutter command dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterCommandStatus {
    Running,
    Success,
    Failed(i32),
    Cancelled,
}

/// Visible OSC 133 gutter indicator positioned at `viewport_row`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GutterCommandMark {
    pub command_id: u64,
    pub viewport_row: usize,
    pub status: GutterCommandStatus,
    pub duration_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub command_text: String,
}

/// Decoupled copy of active `alacritty_terminal::term::TermMode` flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TermModeFlags {
    pub alt_screen: bool,
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub mouse_report_click: bool,
    pub mouse_drag: bool,
    pub mouse_motion: bool,
    pub sgr_mouse: bool,
    pub focus_in_out: bool,
    pub alternate_scroll: bool,
    pub line_feed_new_line: bool,
    pub show_cursor: bool,
    /// Kitty keyboard protocol flag 1 (`DISAMBIGUATE_ESC_CODES`).
    pub kitty_disambiguate_esc_codes: bool,
    /// Kitty keyboard protocol flag 2 (`REPORT_EVENT_TYPES`).
    pub kitty_report_event_types: bool,
    /// Kitty keyboard protocol flag 4 (`REPORT_ALTERNATE_KEYS`).
    pub kitty_report_alternate_keys: bool,
    /// Kitty keyboard protocol flag 8 (`REPORT_ALL_KEYS_AS_ESC`).
    pub kitty_report_all_keys_as_esc: bool,
    /// Kitty keyboard protocol flag 16 (`REPORT_ASSOCIATED_TEXT`).
    pub kitty_report_associated_text: bool,
}

impl TermModeFlags {
    pub fn from_term_mode(mode: TermMode) -> Self {
        Self {
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse_report_click: mode.contains(TermMode::MOUSE_REPORT_CLICK),
            mouse_drag: mode.contains(TermMode::MOUSE_DRAG),
            mouse_motion: mode.contains(TermMode::MOUSE_MOTION),
            sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
            focus_in_out: mode.contains(TermMode::FOCUS_IN_OUT),
            alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
            line_feed_new_line: mode.contains(TermMode::LINE_FEED_NEW_LINE),
            show_cursor: mode.contains(TermMode::SHOW_CURSOR),
            kitty_disambiguate_esc_codes: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            kitty_report_event_types: mode.contains(TermMode::REPORT_EVENT_TYPES),
            kitty_report_alternate_keys: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
            kitty_report_all_keys_as_esc: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
            kitty_report_associated_text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
        }
    }

    /// True if any PTY mouse reporting protocol (`?1000`, `?1002`, `?1003`) is active.
    #[inline]
    pub const fn mouse_mode_active(self) -> bool {
        self.mouse_report_click || self.mouse_drag || self.mouse_motion
    }

    /// True if any Kitty keyboard protocol enhancement flag is active.
    #[inline]
    pub const fn kitty_keyboard_active(self) -> bool {
        self.kitty_disambiguate_esc_codes
            || self.kitty_report_event_types
            || self.kitty_report_alternate_keys
            || self.kitty_report_all_keys_as_esc
            || self.kitty_report_associated_text
    }

    /// Bitmask of active Kitty keyboard protocol flags (`0..=31`).
    #[inline]
    pub const fn kitty_flags_bits(self) -> u8 {
        (if self.kitty_disambiguate_esc_codes { 1 } else { 0 })
            | (if self.kitty_report_event_types { 2 } else { 0 })
            | (if self.kitty_report_alternate_keys { 4 } else { 0 })
            | (if self.kitty_report_all_keys_as_esc { 8 } else { 0 })
            | (if self.kitty_report_associated_text { 16 } else { 0 })
    }
}

/// Immutable per-frame terminal render snapshot consumed by `lovely-ui`.
#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub display_offset: usize,
    pub history_size: usize,
    pub cursor: CursorSnapshot,
    /// Row-major cell array (`rows * cols`).
    pub cells: Vec<RenderCell>,
    /// Visible OSC 133 gutter marks (empty when `mode.alt_screen` is true).
    pub gutter_marks: Vec<GutterCommandMark>,
    pub mode: TermModeFlags,
    pub title: Option<String>,
    pub cwd: Option<String>,
    /// Monotonically increasing revision counter for CPUI canvas invalidation.
    pub revision: u64,
    pub exited: bool,
    pub exit_code: Option<u32>,
}

impl TerminalSnapshot {
    /// Access a single cell at viewport `(row, col)`.
    #[inline]
    pub fn cell(&self, row: usize, col: usize) -> Option<&RenderCell> {
        if row < self.rows && col < self.cols {
            self.cells.get(row * self.cols + col)
        } else {
            None
        }
    }

    /// Slice of cells for a viewport `row`.
    #[inline]
    pub fn row_slice(&self, row: usize) -> &[RenderCell] {
        if row < self.rows {
            let start = row * self.cols;
            let end = (start + self.cols).min(self.cells.len());
            &self.cells[start..end]
        } else {
            &[]
        }
    }

    /// Extract visible text of viewport `row` (skipping wide spacers and trailing spaces).
    pub fn line_text(&self, row: usize) -> String {
        let slice = self.row_slice(row);
        let mut s = String::with_capacity(slice.len());
        for cell in slice {
            if cell.flags.is_spacer() {
                continue;
            }
            s.push(cell.c);
            if let Some(ref zw) = cell.zerowidth {
                for &ch in zw {
                    s.push(ch);
                }
            }
        }
        s.trim_end().to_string()
    }
}
