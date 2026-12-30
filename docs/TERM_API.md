# LovelyShell Terminal & ConPTY API Reference

> Verified directly against local crates.io source:
> - `alacritty_terminal 0.26.0` (Edition 2024, MSRV 1.85.0, default features = `["serde"]`)
> - `vte 0.15.0` (re-exported by `alacritty_terminal` as `pub use vte;` with `features = ["std", "ansi"]`)
> - `portable-pty 0.9.0` (Windows ConPTY backend `win::conpty::ConPtySystem`)

---

## 1. `alacritty_terminal 0.26.0` & `vte 0.15.0` API

### 1.1 Crate Re-exports & Dependencies

`alacritty_terminal 0.26.0` (`src/lib.rs`) declares:

```rust
pub mod event;
pub mod event_loop;
pub mod grid;
pub mod index;
pub mod selection;
pub mod sync;
pub mod term;
pub mod thread;
pub mod tty;
pub mod vi_mode;

pub use crate::grid::Grid;
pub use crate::term::Term;
pub use vte; // vte 0.15.0 with features = ["std", "ansi"]
```

> **Gotcha (vte version)**: Always import VTE types through `alacritty_terminal::vte::ansi::*` to guarantee zero version skew. If adding `vte` explicitly to `Cargo.toml`, pin `vte = { version = "0.15.0", features = ["ansi"] }`.

---

### 1.2 Creating & Resizing `Term<T>`

```rust
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, Osc52, Term};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle};

// Exact signatures (src/term/mod.rs)
impl<T> Term<T> {
    pub fn new<D: Dimensions>(config: Config, dimensions: &D, event_proxy: T) -> Term<T>;
    pub fn resize<S: Dimensions>(&mut self, size: S);
    pub fn set_options(&mut self, options: Config) where T: EventListener;
    pub fn mode(&self) -> &TermMode;
    pub fn grid(&self) -> &Grid<Cell>;
    pub fn grid_mut(&mut self) -> &mut Grid<Cell>;
    pub fn colors(&self) -> &Colors;
    pub fn cursor_style(&self) -> CursorStyle;
    pub fn swap_alt(&mut self);
    pub fn exit(&mut self) where T: EventListener;
}
```

**Public fields on `Term<T>`**:
- `pub is_focused: bool` — set on pane focus changes (controls hollow-block cursor rendering in UI).
- `pub vi_mode_cursor: ViModeCursor`
- `pub selection: Option<Selection>`

**`alacritty_terminal::term::Config` (exact fields & `Default` values)**:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub scrolling_history: usize,                  // Default: 10_000
    pub default_cursor_style: CursorStyle,         // Default: { shape: Block, blinking: false }
    pub vi_mode_cursor_style: Option<CursorStyle>, // Default: None
    pub semantic_escape_chars: String,             // Default: ",│`|:\"' ()[]{}<>\t"
    pub kitty_keyboard: bool,                      // Default: false
    pub osc52: Osc52,                              // Default: Osc52::OnlyCopy
}

pub enum Osc52 {
    Disabled,
    #[default]
    OnlyCopy,
    OnlyPaste,
    CopyPaste,
}
```

**`Dimensions` & `TermSize`**:

```rust
// alacritty_terminal::grid::Dimensions (src/grid/mod.rs)
pub trait Dimensions {
    fn total_lines(&self) -> usize;
    fn screen_lines(&self) -> usize;
    fn columns(&self) -> usize;

    // Provided defaults:
    fn last_column(&self) -> Column { Column(self.columns() - 1) }
    fn topmost_line(&self) -> Line { Line(-(self.history_size() as i32)) }
    fn bottommost_line(&self) -> Line { Line(self.screen_lines() as i32 - 1) }
    fn history_size(&self) -> usize { self.total_lines().saturating_sub(self.screen_lines()) }
}
```

- `TermSize` exists publicly at `alacritty_terminal::term::test::TermSize` (`TermSize::new(columns, screen_lines)` — note `pub mod test` is NOT `#[cfg(test)]`), or define a small production struct:
  ```rust
  #[derive(Debug, Clone, Copy)]
  pub struct TermDimensions {
      pub columns: usize,
      pub screen_lines: usize,
  }
  impl Dimensions for TermDimensions {
      fn total_lines(&self) -> usize { self.screen_lines }
      fn screen_lines(&self) -> usize { self.screen_lines }
      fn columns(&self) -> usize { self.columns }
  }
  ```
- **Dimension Clamping Gotcha**: `MIN_COLUMNS = 2`, `MIN_SCREEN_LINES = 1` (`src/term/mod.rs`). Passing `columns < 2` or `screen_lines < 1` will panic during `Row::new` or wide-char placement! Always clamp `cols.max(2)` and `rows.max(1)` before `Term::new` and `Term::resize`.

---

### 1.3 `EventListener` & `Event` Variants

```rust
// alacritty_terminal::event (src/event.rs)
pub trait EventListener {
    fn send_event(&self, _event: Event) {}
}

pub struct VoidListener;
impl EventListener for VoidListener {}

#[derive(Clone)]
pub enum Event {
    MouseCursorDirty,
    Title(String),
    ResetTitle,
    ClipboardStore(ClipboardType, String),
    ClipboardLoad(ClipboardType, Arc<dyn Fn(&str) -> String + Sync + Send + 'static>),
    ColorRequest(usize, Arc<dyn Fn(Rgb) -> String + Sync + Send + 'static>),
    PtyWrite(String),
    TextAreaSizeRequest(Arc<dyn Fn(WindowSize) -> String + Sync + Send + 'static>),
    CursorBlinkingChange,
    Wakeup,
    Bell,
    Exit,
    ChildExit(std::process::ExitStatus),
}

pub struct WindowSize {
    pub num_lines: u16,
    pub num_cols: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

pub enum ClipboardType {
    Clipboard,
    Selection,
}
```

**Mandatory Event Handlers for LovelyShell**:
1. **`Event::PtyWrite(text)` — CRITICAL ON WINDOWS CONPTY**:
   - Triggered by DSR `\x1b[6n` (CPR cursor position report), DSR `\x1b[5n`, DA1 `\x1b[c`, DA2 `\x1b[>c`, DECRPM `\x1b[?Ps$p`, XTWINOPS `\x1b[18t`.
   - `portable-pty 0.9.0` creates ConPTY with `PSUEDOCONSOLE_INHERIT_CURSOR`, which immediately queries `\x1b[6n`. **You MUST write `text.as_bytes()` back to the PTY writer** (preferably asynchronously via a writer channel, NOT while holding the `Term` mutex if the pipe buffer could block!) or ConPTY startup / TUI apps will stall.
2. **`Event::ColorRequest(index, formatter)`**:
   - Triggered by OSC `4;idx;?`, OSC `10;?` (fg = 256), OSC `11;?` (bg = 257), OSC `12;?` (cursor = 258).
   - Resolve theme/palette `Rgb` for `index`, call `let seq = formatter(rgb);`, write `seq.as_bytes()` to PTY! Required by Neovim, `bat`, `delta`, `fzf`, and CLI tools that auto-detect dark/light themes.
3. **`Event::TextAreaSizeRequest(formatter)`**:
   - Triggered by CSI `14 t`. Call `formatter(window_size)` and write to PTY.
4. **`Event::Title(title)` / `Event::ResetTitle`**: Update tab title (OSC 0 / OSC 2).
5. **`Event::ClipboardStore(ClipboardType::Clipboard, text)`**: Write to Windows clipboard (OSC 52 copy from remote SSH/tmux/Neovim).
6. **`Event::Bell`**: Optional visual flash / toast.
7. **`Event::Wakeup`**: Trigger UI redraw via CPUI wakeup handle. Note: `Term`'s `Handler` methods do **not** emit `Event::Wakeup` themselves — your PTY reader loop should emit a UI redraw wakeup after draining each read batch (unless all bytes were buffered inside a `?2026h` synchronized update!).

---

### 1.4 Feeding PTY Bytes: `vte::ansi::Processor`

```rust
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

// Default type parameter when `std` feature is active (vte 0.15.0 src/ansi.rs):
// pub struct Processor<T: Timeout = StdSyncHandler> { ... }
let mut processor: Processor = Processor::new();

// Feed raw PTY bytes (Term<T> implements vte::ansi::Handler when T: EventListener):
processor.advance(&mut *term, bytes);
```

**Synchronized Update (`CSI ? 2026 h` / `CSI ? 2026 l`) Gotcha**:
- `vte 0.15.0`'s `Processor` natively buffers output between `\x1b[?2026h` (BSU) and `\x1b[?2026l` (ESU) up to 2 MiB (`SYNC_BUFFER_SIZE`), setting a 150 ms deadline in `StdSyncHandler`.
- **`Processor::advance` does NOT auto-expire the 150 ms timeout** if no more bytes arrive!
- Check in your PTY reader / tick loop:
  ```rust
  if let Some(deadline) = processor.sync_timeout().sync_timeout() {
      if std::time::Instant::now() >= deadline {
          processor.stop_sync(&mut *term);
          // trigger UI wakeup
      }
  }
  // Skip redundant redraw if all bytes in this read were buffered inside BSU:
  // if processor.sync_bytes_count() < processed { wake_ui(); }
  ```

---

### 1.5 Thread Synchronization: `FairMutex`

`alacritty_terminal::sync::FairMutex<T>` (backed by `parking_lot::Mutex`) prevents PTY output floods (e.g., `cat huge.log`) from starving the UI render thread:

```rust
use alacritty_terminal::sync::FairMutex;

let term = Arc::new(FairMutex::new(Term::new(config, &dims, listener)));

// UI thread: fair lock (never starved by PTY reader)
let guard = term.lock();

// PTY reader thread: acquire lease + try_lock_unfair, or lock_unfair when buffer full
let _lease = term.lease();
let mut guard = term.lock_unfair();
```

---

### 1.6 Reading the Grid for Rendering

```rust
use alacritty_terminal::grid::{Dimensions, GridIterator, Indexed, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{
    RenderableContent, RenderableCursor, TermMode, point_to_viewport, viewport_to_point,
};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
```

**`Term::renderable_content(&self) -> RenderableContent<'_>`** (`where T: EventListener`):

```rust
pub struct RenderableContent<'a> {
    pub display_iter: GridIterator<'a, Cell>, // Yields Indexed<&'a Cell> over visible viewport rows
    pub selection: Option<SelectionRange>,    // Clamped grid coordinates, None if empty
    pub cursor: RenderableCursor,             // { shape: CursorShape, point: Point }
    pub display_offset: usize,                // 0 = live bottom, >0 = scrolled up N lines into history
    pub colors: &'a Colors,                   // OSC 4/10/11/12 runtime color overrides
    pub mode: TermMode,
}

pub struct RenderableCursor {
    pub shape: CursorShape, // Block | Underline | Beam | HollowBlock | Hidden
    pub point: Point,       // Grid coordinate (NOT viewport coordinate!)
}

pub struct Indexed<T> {
    pub point: Point, // Line(i32) + Column(usize); Line < 0 means scrollback history!
    pub cell: T,      // Derefs to &Cell
}
```

**Coordinate Mapping (CRITICAL)**:
- `display_iter` yields `Indexed { point, cell }` where `point.line` is a **grid `Line(i32)`**:
  - `Line(0)..Line(screen_lines - 1)` = live screen.
  - `Line(-1)..Line(-(history_size as i32))` = scrollback history.
- Convert grid `Point` → viewport row `0..screen_lines`:
  ```rust
  // alacritty_terminal::term::point_to_viewport
  // viewport_line = point.line.0 + display_offset as i32
  if let Some(vp) = point_to_viewport(content.display_offset, indexed.point) {
      let row: usize = vp.line;       // 0 .. screen_lines
      let col: usize = vp.column.0;   // 0 .. columns
  }
  ```
- Convert mouse viewport `(row, col)` → grid `Point`:
  ```rust
  // alacritty_terminal::term::viewport_to_point
  // grid_line = Line(row as i32) - display_offset
  let grid_point = viewport_to_point(display_offset, Point::new(row, Column(col)));
  ```
- **Cursor visibility when scrolled**: `content.cursor.point` is in grid coords. Use `point_to_viewport(content.display_offset, content.cursor.point)`: if `None` or `vp.line >= screen_lines` or `content.cursor.shape == CursorShape::Hidden`, do not draw cursor. When `!term.is_focused` and shape is `CursorShape::Block`, draw `HollowBlock` outline.
- **Note**: `RenderableCursor::new` already shifts `point.column -= 1` if cursor sits on a `WIDE_CHAR_SPACER`, and automatically sets `shape = CursorShape::Hidden` when `!VI && !SHOW_CURSOR`.

**`Cell` & `Flags` (`src/term/cell.rs`)**:

```rust
pub struct Cell {
    pub c: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    pub extra: Option<Arc<CellExtra>>, // Rare data: zerowidth, underline_color, hyperlink
}

impl Cell {
    pub fn zerowidth(&self) -> Option<&[char]>;      // Combining marks / ZWJ sequences
    pub fn underline_color(&self) -> Option<Color>;  // SGR 58 custom underline color
    pub fn hyperlink(&self) -> Option<Hyperlink>;    // OSC 8 hyperlink (.id(), .uri())
}
```

Exact `Flags` (`bitflags! u16`):

| Flag | Rendering Meaning |
|---|---|
| `Flags::INVERSE` | Swap resolved `fg` and `bg` |
| `Flags::BOLD` | Bold font weight (and optionally brighten `NamedColor::Black..=White` via `.to_bright()`) |
| `Flags::ITALIC` | Italic font style |
| `Flags::BOLD_ITALIC` | `BOLD \| ITALIC` |
| `Flags::DIM` | Dim intensity (`named.to_dim()` or `rgb * 0.66`) |
| `Flags::DIM_BOLD` | `DIM \| BOLD` |
| `Flags::UNDERLINE` | Single underline |
| `Flags::DOUBLE_UNDERLINE` | Double underline (`SGR 4:2`) |
| `Flags::UNDERCURL` | Wavy underline (`SGR 4:3`, used by Neovim/LSP diagnostics) |
| `Flags::DOTTED_UNDERLINE` | Dotted underline (`SGR 4:4`) |
| `Flags::DASHED_UNDERLINE` | Dashed underline (`SGR 4:5`) |
| `Flags::ALL_UNDERLINES` | Bitwise OR of all 5 underline flags |
| `Flags::STRIKEOUT` | Strikethrough (`SGR 9`) |
| `Flags::HIDDEN` | Invisible text (`fg = bg` / skip glyph draw) |
| `Flags::WIDE_CHAR` | Fullwidth CJK/Emoji glyph spanning `2 * cell_width` |
| `Flags::WIDE_CHAR_SPACER` | Trailing dummy cell of wide char — **skip glyph draw** |
| `Flags::LEADING_WIDE_CHAR_SPACER` | Dummy padding cell at end of line before wrapped wide char — **skip glyph draw** |
| `Flags::WRAPLINE` | Logical line continues onto next row (no hard newline) |

**`Color`, `NamedColor`, `Colors` Resolution Recipe**:

```rust
pub enum Color {
    Named(NamedColor),
    Spec(Rgb),      // Rgb { r: u8, g: u8, b: u8 }
    Indexed(u8),    // 0..=255
}
// NamedColor discriminants:
// 0..=7    : Black, Red, Green, Yellow, Blue, Magenta, Cyan, White
// 8..=15   : BrightBlack .. BrightWhite
// 256      : Foreground
// 257      : Background
// 258      : Cursor
// 259..=266: DimBlack .. DimWhite
// 267      : BrightForeground
// 268      : DimForeground
// Colors([Option<Rgb>; 269]) implements Index<usize> and Index<NamedColor>
```

Exact cell color resolution order:
1. Resolve raw `fg` and `bg`:
   - `Color::Spec(rgb)` → `rgb`
   - `Color::Indexed(idx)` → `colors[idx as usize].unwrap_or_else(|| resolve_256(idx, theme))`
     - `0..16`: theme ANSI 16 palette
     - `16..=231`: `n = idx - 16`, `r = n / 36`, `g = (n / 6) % 6`, `b = n % 6`, `chan(v) = if v == 0 { 0 } else { 55 + v * 40 }`
     - `232..=255`: gray `v = 8 + (idx - 232) * 10`
   - `Color::Named(named)` →
     - If bold-is-bright enabled and `flags.contains(Flags::BOLD)` (on fg only) and `named` is `Black..=White`: `named = named.to_bright()`.
     - Check `colors[named]` first (runtime OSC 4/10/11/12 override), else fall back to theme color.
2. If `flags.contains(Flags::DIM)`: scale `fg` by `0.66` (`fg * 0.66`, `vte::ansi::Rgb` implements `Mul<f32>`!).
3. If `flags.contains(Flags::INVERSE)`: swap `fg` and `bg`.
4. Selection check:
   ```rust
   let selected = content.selection.as_ref().is_some_and(|sel| {
       sel.contains_cell(&indexed, content.cursor.point, content.cursor.shape)
   });
   ```
   (When selected, paint theme selection background / inverted fg.)
5. Background transparency optimization: If `bg` equals the default background (`cell.bg == Color::Named(NamedColor::Background)` and NOT `INVERSE` and NOT selected), skip painting the opaque cell background rect so the translucent Win11 Mica/acrylic backdrop shows through!

**Scrolling & History APIs**:

```rust
// Scroll enum (alacritty_terminal::grid::Scroll):
pub enum Scroll {
    Delta(i32), // POSITIVE scrolls UP into history; NEGATIVE scrolls DOWN toward live bottom!
    PageUp,
    PageDown,
    Top,
    Bottom,
}

term.scroll_display(Scroll::Delta(3));  // Scroll UP 3 lines into scrollback
term.scroll_display(Scroll::Delta(-3)); // Scroll DOWN 3 lines toward live output
term.scroll_display(Scroll::Bottom);    // Snap back to live bottom (display_offset = 0)
term.scroll_to_point(point);            // Scroll minimally so `point` is visible

let history = term.grid().history_size(); // Lines currently in scrollback
let total   = term.grid().total_lines();  // history_size + screen_lines
let offset  = term.grid().display_offset();
```

> **Gotcha (Scroll::Delta sign)**: Positive `Scroll::Delta(+n)` increases `display_offset` (scrolls **UP** into older history). Negative `Scroll::Delta(-n)` decreases `display_offset` (scrolls **DOWN** toward newest output).

**Damage Tracking (Optional Incremental Redraw)**:
- `term.damage() -> TermDamage<'_>` (`TermDamage::Full` or `TermDamage::Partial(TermDamageIterator)` yielding `LineDamageBounds { line, left, right }`)
- Call `term.reset_damage()` after rendering each frame. Note: `Selection` and `Vi` cursor changes are not tracked in `TermDamage`.

---

### 1.7 Selection & Regex Search

**Selection (`alacritty_terminal::selection`)**:

```rust
use alacritty_terminal::index::Side; // Direction::{Left, Right}
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};

pub enum SelectionType {
    Simple,   // Character-by-character drag
    Block,    // Alt+drag rectangular column selection
    Semantic, // Double-click word / matching bracket pair ()[]{}<>
    Lines,    // Triple-click whole logical (wrapped) lines
}

// Start selection on mouse press (side = Left if click_x_in_cell < cell_w/2 else Right):
term.selection = Some(Selection::new(SelectionType::Simple, grid_point, side));

// Update on mouse drag:
if let Some(sel) = term.selection.as_mut() {
    sel.update(grid_point, side);
}

// Extract selected text (joins WRAPLINE rows, strips spacers, includes zerowidth chars):
let selected_text: Option<String> = term.selection_to_string();

// Extract arbitrary grid range directly (useful for OSC 133 command/output capture!):
let text: String = term.bounds_to_string(start_point, end_point);
```

**Regex Search (`alacritty_terminal::term::search`)**:

```rust
use alacritty_terminal::index::{Direction, Point, Side};
use alacritty_terminal::term::search::{BuildError, Match, RegexIter, RegexSearch};

pub type Match = std::ops::RangeInclusive<Point>;

// Build DFA search engine:
let mut regex: RegexSearch = RegexSearch::new(pattern)?; // Result<RegexSearch, Box<BuildError>>

// Search backward / forward between inclusive grid points:
let m_left:  Option<Match> = term.regex_search_left(&mut regex, start, end);
let m_right: Option<Match> = term.regex_search_right(&mut regex, start, end);

// High-level next/prev match with wrap-around across entire scrollback:
let next: Option<Match> = term.search_next(
    &mut regex,
    origin,
    Direction::Right, // or Direction::Left
    Side::Left,       // match anchor side
    None,             // max_lines: Option<usize>
);

// Enumerate ALL matches across a range (e.g. visible viewport or entire grid):
let start = Point::new(term.topmost_line(), Column(0));
let end   = Point::new(term.bottommost_line(), term.last_column());
let matches: Vec<Match> = RegexIter::new(start, end, Direction::Right, &term, &mut regex).collect();
```

> **Gotcha (Smart-Case Built Into `RegexSearch::new`)**: Look at `src/term/search.rs:36`:
> `let has_uppercase = search.chars().any(|c| c.is_uppercase());`
> `SyntaxConfig::new().case_insensitive(!has_uppercase);`
> `RegexSearch::new` automatically uses **smart-case** (all-lowercase query is case-insensitive; any uppercase letter forces case-sensitive). To support an explicit UI "Case Sensitive" toggle, prepend `(?-i)` when forced case-sensitive or `(?i)` when forced case-insensitive; to support literal (non-regex) search, escape with `regex::escape(query)` before passing to `RegexSearch::new`.

---

### 1.8 `TermMode` Flags (`alacritty_terminal::term::TermMode`)

Exact `bitflags! u32` constants (`src/term/mod.rs`):

| Constant | DEC Private / ANSI Mode | Default | Usage |
|---|---|---|---|
| `SHOW_CURSOR` | `?25` | **On** | Render cursor |
| `LINE_WRAP` | `?7` | **On** | Auto-wrap at right margin |
| `ALTERNATE_SCROLL` | `?1007` | **On** | Map mouse wheel to Up/Down arrows on alt screen when `!MOUSE_MODE` |
| `URGENCY_HINTS` | `?1042` | **On** | Bell urgency |
| `ALT_SCREEN` | `?1049` | Off | Full-screen TUI active (`vim`, `htop`, `less`) — disable scrollback & OSC 133 gutter |
| `APP_CURSOR` | `?1` | Off | Arrow/Home/End keys emit SS3 `\x1bO...` instead of CSI `\x1b[...` |
| `APP_KEYPAD` | `DECKPAM` | Off | Application keypad mode |
| `BRACKETED_PASTE` | `?2004` | Off | Wrap pasted text in `\x1b[200~` ... `\x1b[201~` |
| `MOUSE_REPORT_CLICK` | `?1000` | Off | Report press, release, wheel |
| `MOUSE_DRAG` | `?1002` | Off | Report 1000 + motion while button held |
| `MOUSE_MOTION` | `?1003` | Off | Report 1000 + all mouse motion |
| `MOUSE_MODE` | `1000\|1002\|1003` | Off | Any mouse reporting active |
| `SGR_MOUSE` | `?1006` | Off | SGR 1006 mouse coordinates (`\x1b[<cb;cx;cyM/m`) |
| `UTF8_MOUSE` | `?1005` | Off | Legacy UTF-8 mouse encoding |
| `FOCUS_IN_OUT` | `?1004` | Off | Send `\x1b[I` on focus gain, `\x1b[O` on focus loss |
| `LINE_FEED_NEW_LINE` | `20` | Off | Enter sends `\r\n` instead of `\r` |
| `ORIGIN` | `?6` | Off | Cursor origin relative to scroll region |
| `INSERT` | `4` | Off | Insert mode (IRM) |
| `VI` | internal | Off | Vi keyboard-selection mode |
| `KITTY_KEYBOARD_PROTOCOL` | CSI u | Off | Only enabled if `Config.kitty_keyboard = true` |

---

## 2. `portable-pty 0.9.0` on Windows ConPTY

### 2.1 Exact Public API Signatures

```rust
use portable_pty::{
    Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtyPair, PtySize, PtySystem,
    SlavePty, native_pty_system,
};

// 1. Acquire Windows ConPtySystem
let pty_system: Box<dyn PtySystem + Send> = native_pty_system();

// 2. Open ConPTY pair
let pair: PtyPair = pty_system.openpty(PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 0,
    pixel_height: 0,
})?;

// 3. Configure CommandBuilder
let mut cmd = CommandBuilder::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
cmd.arg("-NoLogo");
cmd.args(["-NoExit", "-Command", "..."]);
cmd.cwd(r"C:\Users\me");
cmd.env("TERM", "xterm-256color");
cmd.env("COLORTERM", "truecolor");
cmd.env("TERM_PROGRAM", "LovelyShell");
cmd.env("LOVELYSHELL", "1");
cmd.env("WT_SESSION", uuid_str);

// 4. Spawn child into slave PTY
let mut child: Box<dyn Child + Send + Sync> = pair.slave.spawn_command(cmd)?;
let child_killer: Box<dyn ChildKiller + Send + Sync> = child.clone_killer();
let pid: Option<u32> = child.process_id();

// 5. IMMEDIATELY drop slave! (Critical on Windows — see Gotcha #2 below)
drop(pair.slave);

// 6. Obtain reader (cloneable) & writer (ONCE ONLY!)
let reader: Box<dyn std::io::Read + Send>  = pair.master.try_clone_reader()?;
let writer: Box<dyn std::io::Write + Send> = pair.master.take_writer()?;

// 7. Resize PTY later
pair.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
```

### 2.2 Critical Windows ConPTY Quirks & Verified `portable-pty 0.9.0` Source Gotchas

1. **`PSUEDOCONSOLE_INHERIT_CURSOR` (`0x1`) Forces Immediate `\x1b[6n` Handshake**:
   - In `portable-pty-0.9.0/src/win/psuedocon.rs:84`, `CreatePseudoConsole` is called with flags `0x1 | 0x2 | 0x4` (`PSUEDOCONSOLE_INHERIT_CURSOR | PSEUDOCONSOLE_RESIZE_QUIRK | PSEUDOCONSOLE_WIN32_INPUT_MODE`).
   - ConPTY immediately emits DSR `\x1b[6n` on stdout and waits for CPR `\x1b[row;colR` on stdin.
   - **Requirement**: Start the reader thread immediately after `spawn_command` and wire `Event::PtyWrite(s)` → PTY `writer.write_all(s.as_bytes())` + `flush()`. Do NOT block waiting for initial output before wiring `Event::PtyWrite`.
   - `PSEUDOCONSOLE_WIN32_INPUT_MODE` may emit `\x1b[?9001h` (safely ignored by `vte 0.15.0`); standard VT input sequences continue to work normally.

2. **Clean Shutdown Without Deadlocking `ClosePseudoConsole` or Hanging the Reader Thread**:
   - In `portable-pty-0.9.0/src/win/conpty.rs`, `ConPtyMasterPty` and `ConPtySlavePty` share `Arc<Mutex<Inner>>` containing `{ con: PsuedoCon, readable: FileDescriptor, writable: Option<FileDescriptor> }`.
   - `PsuedoCon::drop` calls `ClosePseudoConsole(self.con)`. Per Microsoft ConPTY docs, `ClosePseudoConsole` **blocks until `conout` is drained**; if nobody is reading `readable`, `ClosePseudoConsole` can deadlock! Conversely, if `pair.slave` is not dropped, `Inner` never drops and `conhost.exe` leaks forever!
   - **Exact safe lifecycle**:
     1. Drop `pair.slave` immediately after `spawn_command()`.
     2. Keep the PTY reader thread looping `reader.read(&mut buf)` until `Ok(0)` (EOF) or `Err(_)`.
     3. When closing a pane/tab (user clicks Close or app exits):
        - Drop the PTY `writer` (closes `conin`).
        - Call `let _ = child_killer.kill();` (terminates shell process).
        - Drop `pair.master` **while the reader thread is still running** (and ideally on a tiny background cleanup task so UI never stutters if `ClosePseudoConsole` takes ~20 ms to flush!).
        - Dropping `master` triggers `ClosePseudoConsole` → `conhost.exe` flushes (drained by the reader thread) and closes the write end of `conout` → `reader.read()` returns `Ok(0)` → reader thread terminates cleanly!
        - **NEVER** drop `reader` before `master`, and **NEVER** `join()` the reader thread before dropping `master`.

3. **BUG in `portable-pty 0.9.0` `WinChildKiller::kill()` (Inverted `TerminateProcess` Check!)**:
   - In `portable-pty-0.9.0/src/win/mod.rs:66-74`:
     ```rust
     let res = unsafe { TerminateProcess(self.proc.as_raw_handle() as _, 1) };
     let err = IoError::last_os_error();
     if res != 0 { Err(err) } else { Ok(()) } // INVERTED! Win32 returns non-zero on SUCCESS!
     ```
   - Calling `child_killer.kill()` returns `Err(os error 0: The operation completed successfully)` when `TerminateProcess` **succeeded**! (`WinChild::kill()` swallows it with `self.do_kill().ok(); Ok(())`.)
   - **Workaround**: Treat `let _ = child_killer.kill();` as best-effort (or treat `err.raw_os_error() == Some(0)` as `Ok(())`).

4. **`take_writer()` Is Single-Use**:
   - Calling `master.take_writer()` a second time fails with `anyhow!("writer already taken")`.
   - Wrap the writer in an `mpsc::Sender<Vec<u8>>` backed by a lightweight writer thread (or `Arc<Mutex<Box<dyn Write + Send>>>`), so UI input, paste, and `Event::PtyWrite` responses from the reader thread never deadlock against each other.

5. **Environment Propagation & `CommandBuilder` Registry Behavior**:
   - `CommandBuilder::new` reads `std::env::vars_os()` and then refreshes from Windows Registry (`HKLM\...\Environment` + `HKCU\Environment`), automatically picking up user PATH edits without restarting LovelyShell.
   - Keys are deduplicated case-insensitively.
   - **Path search bug**: `CommandBuilder::search_path` uses `path.join(&exe).with_extension(...)` which corrupts names containing dots. **Always pass the full resolved executable path** (e.g. `C:\Program Files\PowerShell\7\pwsh.exe`).
   - **Recommended standard environment variables**:
     - `TERM=xterm-256color`
     - `COLORTERM=truecolor`
     - `TERM_PROGRAM=LovelyShell`
     - `TERM_PROGRAM_VERSION=<crate version>`
     - `LOVELYSHELL=1`
     - `WT_SESSION=<uuid v4>` (many Windows CLI tools—`cargo`, `git`, `starship`, `oh-my-posh`, `lsd`, `eza`, `bat`—check `WT_SESSION` to enable truecolor & Unicode glyphs!)
     - `WSL_UTF8=1` (makes `wsl.exe` emit UTF-8 instead of UTF-16LE!)
     - For WSL profiles, propagate vars via `WSLENV` (e.g. `LOVELYSHELL:COLORTERM:TERM_PROGRAM:LOVELYSHELL_INIT_DIR/p`, appending to any existing `WSLENV` separated by `:`).

6. **Sideloaded `conpty.dll` Support**:
   - `portable-pty 0.9.0` checks for `conpty.dll` next to the executable before falling back to `kernel32.dll`. Packaging Windows Terminal's `conpty.dll` + `OpenConsole.exe` alongside `lovelyshell.exe` is an optional future upgrade that works automatically with zero code changes.

---

## 3. OSC 133 / OSC 7 / OSC 633 Streaming Parser & Command Tracking Design

### 3.1 Exact Escape Sequence Formats

All OSC sequences are **7-bit framed** (`ESC ]` = `0x1B 0x5D`), terminated by either **BEL** (`0x07`) or **ST** (`ESC \` = `0x1B 0x5C`):

| Protocol | Format | Meaning |
|---|---|---|
| **OSC 133;A** | `ESC ] 133 ; A [;params] (BEL\|ST)` | Fresh prompt start (`FTCS_PROMPT`) |
| **OSC 133;B** | `ESC ] 133 ; B [;params] (BEL\|ST)` | Prompt end / command input start (`FTCS_COMMAND_START`) |
| **OSC 133;C** | `ESC ] 133 ; C [;params] (BEL\|ST)` | Command input end / execution & output start (`FTCS_COMMAND_EXECUTED`) |
| **OSC 133;D** | `ESC ] 133 ; D [;<exit_code>[;params]] (BEL\|ST)` | Command finished (`FTCS_COMMAND_FINISHED`). Omitted `<exit_code>` = empty/cancelled prompt |
| **OSC 7** | `ESC ] 7 ; file://<host>/<encoded_path> (BEL\|ST)` | Current working directory notification |
| **OSC 633;A/B/C/D** | `ESC ] 633 ; A\|B\|C\|D[;<exit>] (BEL\|ST)` | VS Code alias for OSC 133 A/B/C/D (support for shells with existing VS Code hooks) |
| **OSC 633;E** | `ESC ] 633 ; E ; <escaped_cmd> [;<nonce>] (BEL\|ST)` | Explicit command line text (`\\`→`\`, `\xNN` hex-unescaped, e.g. `\x3b`→`;`, `\x0a`→`\n`) |
| **OSC 633;P** | `ESC ] 633 ; P ; Cwd=<path> (BEL\|ST)` | VS Code CWD property notification (optional bonus CWD source) |

> **CRITICAL UTF-8 / CJK Gotcha**: NEVER treat 8-bit C1 bytes `0x9D` (OSC) or `0x9C` (ST) as control characters! In UTF-8, `0x9C` and `0x9D` occur constantly inside common Chinese characters (`本`=`E6 9C AC`, `机`=`E6 9C BA`, `未`=`E6 9C AA`, `来`=`E6 9D A5`, `条`=`E6 9D A1`). Only parse 7-bit `0x1B 0x5D` (`ESC ]`), `0x07` (`BEL`), and `0x1B 0x5C` (`ESC \`).

---

### 3.2 Chunk-Boundary-Safe Streaming Interceptor Architecture

**CRITICAL TIMING RULE**: Never scan an entire 4 KiB PTY read buffer for OSC 133 and then call `processor.advance(&mut term, whole_chunk)` once! A single ConPTY read frequently contains 20 lines of command output followed by `OSC 133;D;0`, `OSC 7`, `OSC 133;A`, prompt text, and `OSC 133;B`. If you don't split at OSC boundaries, `term.grid().cursor.point.line` will be off by dozens of rows!

Instead, split the incoming stream into ordered segments so `processor.advance` updates `Term` **up to the exact byte before each OSC 133/7/633**:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    PromptStart,                        // 133;A / 633;A
    PromptEnd,                          // 133;B / 633;B
    CommandStart,                       // 133;C / 633;C
    CommandEnd { exit_code: Option<i32> }, // 133;D[;code] / 633;D[;code]
    CommandLine(String),                // 633;E;<cmd>
    Cwd(String),                        // 7;file://... or 633;P;Cwd=...
}

enum State {
    Ground,
    SawEsc,      // Saw 0x1B; buffered in `pending`
    OscCode,     // Saw 0x1B 0x5D; reading ASCII digits of OSC number into `pending`
    OscTracked,  // Matched 7 / 133 / 633 + ';'; collecting payload into `payload` (cap 64 KiB)
    OscTrackedEsc, // Saw 0x1B inside OscTracked; expecting '\' (ST)
}

pub struct OscInterceptor {
    state: State,
    pending: Vec<u8>,   // Holds at most ~8 bytes while deciding if ESC sequence is tracked OSC
    code: u16,          // Parsed numeric OSC code (7, 133, 633)
    payload: Vec<u8>,   // Payload bytes after "<code>;"
}
```

**State Transitions (`feed(&mut self, chunk: &[u8], mut on_bytes: impl FnMut(&[u8]), mut on_osc: impl FnMut(OscEvent))`)**:
1. **`Ground`**:
   - Use `memchr(0x1B, &chunk[i..])` fast path!
   - Emit `&chunk[i..esc_pos]` immediately via `on_bytes` (zero copy, zero allocation on bulk output).
   - Push `0x1B` into `pending`, set `state = SawEsc`.
2. **`SawEsc`**:
   - If byte == `b']'`: push `b']'` to `pending`, `code = 0`, `state = OscCode`.
   - Else (e.g. CSI `[`, SS3 `O`, etc.): flush `pending` via `on_bytes`, clear `pending`, return to `Ground` and re-process current byte (if current byte != `0x1B`, it merges into the next `Ground` slice!).
3. **`OscCode`**:
   - If `b.is_ascii_digit()` and `pending.len() < 8`: `code = code * 10 + (b - b'0') as u16`, push `b` to `pending`.
   - Else if `b == b';'` and `matches!(code, 7 | 133 | 633)`:
     - Discard `pending` (tracked OSCs are ignored by `vte 0.15.0` anyway — stripping them eliminates wasted debug logging and keeps `Term` clean).
     - Clear `payload`, `state = OscTracked`.
   - Else (non-tracked OSC such as `0`, `2`, `4`, `8`, `10`, `11`, `52`, or invalid):
     - Flush `pending` via `on_bytes`, clear `pending`, `state = Ground`, re-process `b` (pass-through untouched to `alacritty_terminal`!).
4. **`OscTracked`**:
   - If `b == 0x07` (BEL): parse `(code, &payload)` → `on_osc(ev)`, clear `payload`, `state = Ground`.
   - Else if `b == 0x1B` (ESC): `state = OscTrackedEsc`.
   - Else if `b == 0x18 || b == 0x1A` (CAN/SUB abort): clear `payload`, `state = Ground`, emit `&[b]` via `on_bytes`.
   - Else: if `payload.len() < 65_536` { `payload.push(b);` }.
5. **`OscTrackedEsc`**:
   - If `b == b'\\'` (ST): parse `(code, &payload)` → `on_osc(ev)`, clear `payload`, `state = Ground`.
   - Else: malformed OSC interrupted by a new escape! Clear `payload`, put `[0x1B]` in `pending`, `state = SawEsc`, re-process `b`.

**OSC 7 URI Decoding on Windows (`parse_osc7_cwd`)**:
1. Strip `file://` prefix (case-insensitive).
2. Find the first `/` after `<host>`:
   - `file://MYPC/C:/Users/foo%20bar` → host = `MYPC`, path = `/C:/Users/foo%20bar`.
   - `file:///C:/Users/foo%20bar` → host = `""`, path = `/C:/Users/foo%20bar`.
3. Percent-decode `%XX` bytes as UTF-8 (`String::from_utf8_lossy`).
4. Normalize Windows/MSYS/WSL paths:
   - If path matches `/[A-Za-z]:/...` (e.g. `/C:/Users/me`): strip leading `/` and convert `/` → `\` → `C:\Users\me`.
   - If path matches `/mnt/[a-z]/...` (WSL DrvFs): optionally convert to `<DRIVE>:\...` for Windows file ops while keeping display CWD clean; for Linux-native WSL paths (`/home/user/...`), preserve POSIX path for display and map to `\\wsl.localhost\<distro>\home\user\...` when opening in Explorer or running host Git checks!
   - Strip trailing slash except drive root (`C:\`) or `/`.

---

### 3.3 Monotonic Absolute Line Tracking & `CommandBlock` Model

In `alacritty_terminal`, `Line(0)` is always the top of the live viewport and lines shift by `-1` whenever the grid scrolls up. To give every command block a stable coordinate:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockPhase {
    Prompting, // Saw 133;A (and optionally 133;B)
    Running,   // Saw 133;C
    Finished,  // Saw 133;D
}

#[derive(Debug, Clone)]
pub struct CommandBlock {
    pub id: u64,
    pub phase: BlockPhase,
    pub prompt_start_line: i64,          // Absolute line of 133;A (for gutter dot & jump!)
    pub prompt_end_point: Option<(i64, usize)>, // (abs_line, col) of 133;B
    pub output_start_line: Option<i64>,  // Absolute line of 133;C (or +1 if cursor moved)
    pub output_end_line: Option<i64>,    // Absolute line of 133;D
    pub command_text: String,            // From 633;E or grid slice [133;B .. 133;C]
    pub output_snapshot: String,         // Captured at 133;D (capped e.g. 64 KiB) for copy/AI
    pub exit_code: Option<i32>,          // None while running or cancelled
    pub cwd: Option<String>,
    pub started_at: Option<std::time::Instant>,
    pub duration: Option<std::time::Duration>,
}
```

**Absolute Line Invariant**:
- Maintain `total_scrolled_lines: i64` (initially `0`).
- Mapping:
  ```rust
  // Grid Line -> Absolute Line:
  fn to_abs(&self, line: Line) -> i64 { self.total_scrolled_lines + line.0 as i64 }

  // Absolute Line -> Current Grid Line (None if evicted from scrollback):
  fn to_grid_line<T>(&self, abs: i64, term: &Term<T>) -> Option<Line> {
      let line = Line((abs - self.total_scrolled_lines) as i32);
      if line >= term.topmost_line() && line <= term.bottommost_line() {
          Some(line)
      } else {
          None
      }
  }
  ```
- **Keeping `total_scrolled_lines` 100% Exact Across Every `processor.advance` & `term.resize`**:
  - Skip tracking while `term.mode().contains(TermMode::ALT_SCREEN)` (alt-screen TUIs never mutate primary scrollback).
  - **Normal regime (`old_history < max_history`)**:
    `delta = new_history as i64 - old_history as i64;`
    - If `new_history == 0 && old_history > 0` during `advance` (user ran `clear` / `CSI 3 J` / `RIS`): mark existing blocks as detached from grid (`total_scrolled_lines += old_history as i64` or reset).
    - Otherwise `total_scrolled_lines += delta`.
  - **Saturated scrollback regime (`old_history == max_history && new_history == max_history`)**:
    - Right before `advance`, compute a lightweight 3-row hash tuple `(hash(Line(-1)), hash(Line(-2)), hash(Line(-3)))`. Note: `Line(-1)` is NEVER edited by cursor commands — it can only shift up by `k` rows to `Line(-1 - k)`!
    - After `advance`, search `k = 0..` until `(hash(Line(-1-k)), hash(Line(-2-k)), hash(Line(-3-k)))` matches (99.9% of calls match at `k = 0` or `k = 1` in O(1)!). Add `k as i64` to `total_scrolled_lines`.
  - **On `term.resize(new_dims)`**:
    - `let old_h = term.grid().history_size() as i64;`
    - `term.resize(new_dims);`
    - `let new_h = term.grid().history_size() as i64;`
    - `total_scrolled_lines += new_h - old_h;` (note: growing height pulls lines *from* history so `new_h < old_h` and `total_scrolled_lines` decreases cleanly!).

**State Machine Rules (Idempotent with Oh My Posh / Starship)**:
- **`PromptStart` (133;A)**:
  - If current block is `Running` (e.g., user hit Ctrl+C and shell missed `D`), auto-finalize it as cancelled (`exit_code = None`, `phase = Finished`).
  - If current block is already `Prompting` on the same line (duplicate `A` from Starship + wrapper), ignore.
  - Else open a new `CommandBlock { prompt_start_line: cur_abs_line, phase: Prompting, .. }`.
- **`PromptEnd` (133;B)**:
  - Record `prompt_end_point = Some((cur_abs_line, cur_col))`.
- **`CommandStart` (133;C)**:
  - If `command_text` wasn't already populated by `633;E`, extract from grid via `term.bounds_to_string(b_point, cur_point)` (trimmed).
  - Record `output_start_line = Some(cur_abs_line)`, `started_at = Some(Instant::now())`, `phase = Running`.
- **`CommandEnd { exit_code }` (133;D)**:
  - Ignore if current block is not `Running` (prevents duplicate `D` from Starship + wrapper).
  - Record `exit_code`, `duration = started_at.map(|t| t.elapsed())`, `output_end_line = Some(cur_abs_line)`, `phase = Finished`.
  - **Capture `output_snapshot` immediately** via `term.bounds_to_string(output_start, output_end)` (clamped to grid bounds and capped to e.g. 64 KiB, preserving tail on overflow for AI error diagnosis!). Because it's snapshotted at `D`, Copy Output and AI Diagnose remain accurate even after window resize reflow or scrollback eviction!
  - If `duration >= notify_threshold` and window is unfocused, fire background command-completion notification via `cpui-notify`.
- **Prev / Next Command Jump**:
  - Find previous/next `CommandBlock` whose `prompt_start_line` maps to `Some(grid_line)` relative to the current viewport top (`Line(-(display_offset as i32))`), then scroll so `grid_line` sits at the top of the viewport (`target_offset = (-grid_line.0).clamp(0, history_size as i32)` → `term.scroll_display(Scroll::Delta(target_offset - display_offset as i32))`).

---

## 4. Zero-Invasive Shell Integration Scripts (Windows)

### 4.1 Design Guarantees

- **Zero user-file mutation**: Init scripts are written exclusively to `%TEMP%\lovelyshell-init\v1\` (atomic write-if-changed using temp file + rename so concurrent tabs never race). User `$PROFILE`, `.bashrc`, `.bash_profile`, `.zshrc` are **NEVER** modified and are **ALWAYS** loaded first.
- **Per-profile toggle**: If `profile.shell_integration == false`, spawn the shell with NO injection args.
- **BEL (`\x07`) terminator everywhere**: Avoids PSReadLine 2.0.0's legacy bug with `ST` (`\x1b\\`) in prompt width calculations on Windows PowerShell 5.1.

---

### 4.2 PowerShell 7 (`pwsh.exe`) & Windows PowerShell 5.1 (`powershell.exe`)

**Launch Command (verified live on both Windows PowerShell 5.1 under `-ExecutionPolicy Restricted` AND PowerShell 7.7.0)**:

```rust
// Do NOT pass -NoProfile (user's $PROFILE MUST load first!)
// Do NOT pass -ExecutionPolicy Bypass (we don't weaken user's session policy!)
let escaped_path = init_script_path.replace('\'', "''");
let bootstrap = format!(
    "try {{ . ([scriptblock]::Create([System.IO.File]::ReadAllText('{escaped_path}', [System.Text.Encoding]::UTF8))) }} catch {{}}"
);
cmd.args(["-NoLogo", "-NoExit", "-Command", &bootstrap]);
```

> **Why this works**: `-Command` executes *after* PowerShell finishes loading `$PROFILE` (including Oh My Posh / Starship / PSReadLine), and `. ([scriptblock]::Create([System.IO.File]::ReadAllText(...)))` executes in the global scope even when Windows PowerShell 5.1's `ExecutionPolicy` is `Restricted`!

**Init Script (`%TEMP%\lovelyshell-init\v1\pwsh.ps1`)**:

```powershell
# LovelyShell Zero-Invasive PowerShell Integration (PS 5.1 & PS 7+)
if ($global:__ls_shell_init_done) { return }
$global:__ls_shell_init_done = $true

$global:__ls_esc = [char]0x1b
$global:__ls_bel = [char]0x07
$global:__ls_first_prompt = $true
$global:__ls_cmd_ran = $false
$global:__ls_err_count = $global:Error.Count
$global:__ls_orig_prompt = $function:prompt

function global:__ls_escape_633([string]$s) {
    if ([string]::IsNullOrEmpty($s)) { return '' }
    $sb = [System.Text.StringBuilder]::new($s.Length)
    foreach ($ch in $s.ToCharArray()) {
        $code = [int]$ch
        if ($ch -eq '\') { [void]$sb.Append('\\') }
        elseif ($ch -eq ';') { [void]$sb.Append('\x3b') }
        elseif ($code -lt 0x20) { [void]$sb.AppendFormat('\x{0:x2}', $code) }
        else { [void]$sb.Append($ch) }
    }
    return $sb.ToString()
}

function global:__ls_osc7() {
    if ($PWD.Provider.Name -eq 'FileSystem') {
        $p = $PWD.ProviderPath -replace '\\', '/'
        $encoded = [System.Uri]::EscapeUriString($p) -replace '#', '%23' -replace '\?', '%3F'
        return "$global:__ls_esc]7;file://$env:COMPUTERNAME/$encoded$global:__ls_bel"
    }
    return ''
}

function global:prompt {
    # 1. Capture exit status FIRST before ANY cmdlet overwrites $?
    $ok = $?
    $ec = $global:LASTEXITCODE

    # 2. Disambiguate native exit code vs PowerShell cmdlet error vs stale $LASTEXITCODE
    if ($ok) {
        $resolved_code = 0
    } elseif ($ec -is [int] -and $ec -ne 0 -and $global:Error.Count -eq $global:__ls_err_count) {
        $resolved_code = $ec
    } else {
        $resolved_code = 1
    }
    $global:__ls_err_count = $global:Error.Count

    # 3. Emit OSC 133;D for previous command (skip on initial prompt)
    $prefix = ''
    if (-not $global:__ls_first_prompt) {
        if ($global:__ls_cmd_ran) {
            $prefix += "$global:__ls_esc]133;D;$resolved_code$global:__ls_bel"
        } else {
            $prefix += "$global:__ls_esc]133;D$global:__ls_bel"
        }
    }
    $global:__ls_first_prompt = $false
    $global:__ls_cmd_ran = $false

    # 4. Emit OSC 7 (CWD)
    $prefix += (& global:__ls_osc7)

    # 5. Invoke user's original prompt (restoring $LASTEXITCODE)
    $global:LASTEXITCODE = $ec
    $user_prompt = if ($null -ne $global:__ls_orig_prompt) {
        & $global:__ls_orig_prompt
    } else {
        "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
    }

    # 6. Wrap with OSC 133;A ... OSC 133;B
    return "$prefix$global:__ls_esc]133;A$global:__ls_bel$user_prompt$global:__ls_esc]133;B$global:__ls_bel"
}

# Wrap PSConsoleHostReadLine to emit OSC 133;C + OSC 633;E on command submission
if (Test-Path Function:\PSConsoleHostReadLine) {
    $global:__ls_orig_readline = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = & $global:__ls_orig_readline
        if (-not [string]::IsNullOrWhiteSpace($line)) {
            $global:__ls_cmd_ran = $true
            $escaped = & global:__ls_escape_633 $line
            [Console]::Write("$global:__ls_esc]633;E;$escaped$global:__ls_bel$global:__ls_esc]133;C$global:__ls_bel")
        }
        return $line
    }
}
```

**PowerShell Gotchas Handled**:
- `$LASTEXITCODE` stays stale after a native exe fails and a subsequent cmdlet succeeds (verified on PS 5.1 & PS 7.7.0) → resolved via `$?` + `$global:Error.Count` check without mutating `$global:LASTEXITCODE`!
- Empty Enter presses & Ctrl+C cancellations return empty string from `PSConsoleHostReadLine` → `$global:__ls_cmd_ran` stays `$false`, avoiding bogus command blocks.
- `$global:prompt` returns `OSC 133;A` + user prompt + `OSC 133;B` with BEL (`\x07`), preserving Oh My Posh / Starship and PSReadLine 2.0.0 cursor alignment.

---

### 4.3 Git Bash (`C:\Program Files\Git\bin\bash.exe`)

**Launch Command**:
- Convert `%TEMP%\lovelyshell-init\v1\bash.sh` to forward slashes (e.g. `C:/Users/.../lovelyshell-init/v1/bash.sh` or `/c/Users/.../bash.sh`).
- Pass `--init-file <path> -i` (**NOT** `--login`, because Bash ignores `--init-file`/`--rcfile` when `--login` is given!).
- Set `cmd.env("LOVELYSHELL_IS_LOGIN", "1")` and ensure `MSYSTEM=MINGW64` (if unset) so `/etc/profile` sets up MSYS2/MinGW `PATH` properly!

**Init Script (`%TEMP%\lovelyshell-init\v1\bash.sh` — shared by Git Bash & WSL Bash)**:

```bash
# LovelyShell Zero-Invasive Bash Integration (Git Bash & WSL2 Bash)
if [[ -n "$__LS_BASH_INIT_DONE" ]]; then return 0 2>/dev/null || exit 0; fi
__LS_BASH_INIT_DONE=1

# 1. Source user's login/interactive rc files faithfully (mimicking bash --login / -i)
if [[ -n "$LOVELYSHELL_IS_LOGIN" ]]; then
    [[ -r /etc/profile ]] && . /etc/profile
    if [[ -r "$HOME/.bash_profile" ]]; then
        . "$HOME/.bash_profile"
    elif [[ -r "$HOME/.bash_login" ]]; then
        . "$HOME/.bash_login"
    elif [[ -r "$HOME/.profile" ]]; then
        . "$HOME/.profile"
    elif [[ -r "$HOME/.bashrc" ]]; then
        . "$HOME/.bashrc"
    fi
else
    [[ -r "$HOME/.bashrc" ]] && . "$HOME/.bashrc"
fi

# 2. Helpers
__ls_in_prompt=1
__ls_in_command=0
__ls_initialized=0

__ls_url_encode() {
    local LC_ALL=C s="$1" i c out=""
    for ((i = 0; i < ${#s}; i++)); do
        c="${s:i:1}"
        case "$c" in
            [a-zA-Z0-9._~:/-]) out+="$c" ;;
            *) printf -v c '%%%02X' "'$c"; out+="$c" ;;
        esac
    done
    printf '%s' "$out"
}

__ls_escape_633() {
    local s="$1"
    s="${s//\\/\\\\}"
    s="${s//;/\\x3b}"
    s="${s//$'\n'/\\x0a}"
    s="${s//$'\r'/\\x0d}"
    printf '%s' "$s"
}

__ls_emit_osc7() {
    local p
    if [[ "$OSTYPE" == msys* || "$OSTYPE" == cygwin* ]]; then
        p="/$(pwd -W 2>/dev/null || printf '%s' "$PWD")"
    else
        p="$PWD"
    fi
    printf '\e]7;file://%s%s\a' "${HOSTNAME:-localhost}" "$(__ls_url_encode "$p")"
}

# 3. Pre-execution hook (DEBUG trap) — fires ONCE per user command, skipped during PROMPT_COMMAND & Tab completion
__ls_preexec() {
    [[ "$__ls_in_prompt" == "1" || "$__ls_in_command" == "1" ]] && return
    [[ -n "$COMP_LINE" ]] && return
    case "$BASH_COMMAND" in
        __ls_*) return ;;
    esac
    __ls_in_command=1
    printf '\e]633;E;%s\a\e]133;C\a' "$(__ls_escape_633 "$BASH_COMMAND")"
}

# 4. Two-bookend PROMPT_COMMAND: __ls_prompt_start runs FIRST, __ls_prompt_end runs LAST
__ls_prompt_start() {
    local ec=$?
    __ls_in_prompt=1
    if [[ "$__ls_initialized" == "1" ]]; then
        if [[ "$__ls_in_command" == "1" ]]; then
            printf '\e]133;D;%d\a' "$ec"
        else
            printf '\e]133;D\a'
        fi
    fi
    __ls_emit_osc7
    return "$ec" # Preserve $? for Starship / Oh My Posh / user PROMPT_COMMAND
}

__ls_prompt_end() {
    # Wrap PS1 idempotently with \[ ... \] so GNU Readline counts width accurately!
    if [[ "$PS1" != *$'\x1b]133;A'* ]]; then
        PS1='\[\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]'
    fi
    __ls_initialized=1
    __ls_in_command=0
    __ls_in_prompt=0
}

# Install bookends supporting BOTH Bash 5.1+ array PROMPT_COMMAND and legacy string PROMPT_COMMAND
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" =~ "declare -a" ]]; then
    PROMPT_COMMAND=(__ls_prompt_start "${PROMPT_COMMAND[@]}" __ls_prompt_end)
elif [[ -n "$PROMPT_COMMAND" ]]; then
    PROMPT_COMMAND="__ls_prompt_start; ${PROMPT_COMMAND%;}; __ls_prompt_end"
else
    PROMPT_COMMAND="__ls_prompt_start; __ls_prompt_end"
fi

trap '__ls_preexec' DEBUG
```

---

### 4.4 WSL2 (`wsl.exe` — Bash & Zsh Auto-Dispatch)

**Important WSL Discovery & Env Notes**:
- `wsl --list --quiet` outputs **UTF-16LE** unless `WSL_UTF8=1` is set! Always set `WSL_UTF8=1`.
- Pass the Windows temp dir `%TEMP%\lovelyshell-init\v1` into WSL using `WSLENV` with the **`/p`** flag (verified live: automatically translates `C:\Users\...\v1` → `/mnt/c/Users/.../v1`!):
  ```rust
  cmd.env("WSL_UTF8", "1");
  cmd.env("LOVELYSHELL_INIT_DIR", &init_dir_win_path);
  cmd.env("LOVELYSHELL_IS_LOGIN", "1");
  // Append to existing WSLENV if present:
  let extra = "LOVELYSHELL:COLORTERM:TERM_PROGRAM:LOVELYSHELL_IS_LOGIN:LOVELYSHELL_INIT_DIR/p";
  ```
- **Launch Command**:
  ```rust
  // Optional: cmd.args(["-d", distro_name]);
  // Optional: cmd.args(["--cd", windows_or_linux_cwd]);
  cmd.args(["--", "sh", "-c", r#"
    USER_SHELL="${SHELL:-$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7)}"
    [ -x "$USER_SHELL" ] || USER_SHELL="/bin/bash"
    case "${USER_SHELL##*/}" in
      bash)
        exec "$USER_SHELL" --rcfile "$LOVELYSHELL_INIT_DIR/bash.sh" -i
        ;;
      zsh)
        export LOVELYSHELL_ORIG_ZDOTDIR="${ZDOTDIR:-$HOME}"
        export ZDOTDIR="$LOVELYSHELL_INIT_DIR/zsh"
        exec "$USER_SHELL" -l
        ;;
      *)
        exec "$USER_SHELL" -l
        ;;
    esac
  "#]);
  ```

**Zsh Init Files (`%TEMP%\lovelyshell-init\v1\zsh\`)** — clean `ZDOTDIR` delegation:
- `.zshenv`:
  ```zsh
  [[ -r "${LOVELYSHELL_ORIG_ZDOTDIR}/.zshenv" ]] && . "${LOVELYSHELL_ORIG_ZDOTDIR}/.zshenv"
  ```
- `.zprofile`:
  ```zsh
  [[ -r "${LOVELYSHELL_ORIG_ZDOTDIR}/.zprofile" ]] && . "${LOVELYSHELL_ORIG_ZDOTDIR}/.zprofile"
  ```
- `.zlogin`:
  ```zsh
  [[ -r "${LOVELYSHELL_ORIG_ZDOTDIR}/.zlogin" ]] && . "${LOVELYSHELL_ORIG_ZDOTDIR}/.zlogin"
  ```
- `.zshrc`:
  ```zsh
  # Restore user's ZDOTDIR before sourcing their .zshrc
  if [[ -n "$LOVELYSHELL_ORIG_ZDOTDIR" && "$LOVELYSHELL_ORIG_ZDOTDIR" != "$HOME" ]]; then
      export ZDOTDIR="$LOVELYSHELL_ORIG_ZDOTDIR"
  else
      unset ZDOTDIR
  fi
  [[ -r "${LOVELYSHELL_ORIG_ZDOTDIR}/.zshrc" ]] && . "${LOVELYSHELL_ORIG_ZDOTDIR}/.zshrc"

  autoload -Uz add-zsh-hook
  typeset -g __ls_zsh_init=0
  typeset -g __ls_zsh_cmd_ran=0

  __ls_zsh_preexec() {
      __ls_zsh_cmd_ran=1
      local escaped="$1"
      escaped="${escaped//\\/\\\\}"
      escaped="${escaped//;/\\x3b}"
      escaped="${escaped//$'\n'/\\x0a}"
      printf '\e]633;E;%s\a\e]133;C\a' "$escaped"
  }

  __ls_zsh_precmd() {
      local ec=$?
      if (( __ls_zsh_init )); then
          if (( __ls_zsh_cmd_ran )); then
              printf '\e]133;D;%d\a' "$ec"
          else
              printf '\e]133;D\a'
          fi
      fi
      __ls_zsh_init=1
      __ls_zsh_cmd_ran=0

      # OSC 7 CWD
      local LC_ALL=C p="$PWD" i c enc=""
      for ((i = 1; i <= ${#p}; i++)); do
          c="${p[i]}"
          case "$c" in
              [a-zA-Z0-9._~:/-]) enc+="$c" ;;
              *) printf -v c '%%%02X' "'$c"; enc+="$c" ;;
          esac
      done
      printf '\e]7;file://%s%s\a' "${HOST:-localhost}" "$enc"

      # Wrap PROMPT idempotently with %{ ... %} so ZLE counts width accurately!
      if [[ "$PROMPT" != *$'\x1b]133;A'* ]]; then
          PROMPT=$'%{\e]133;A\a%}'"${PROMPT}"$'%{\e]133;B\a%}'
      fi
      return "$ec"
  }

  add-zsh-hook precmd __ls_zsh_precmd
  add-zsh-hook preexec __ls_zsh_preexec
  ```

> **Note (CRLF Hazard!)**: Always write `bash.sh` and `zsh/.zsh*` with **LF (`\n`) line endings ONLY**, NEVER Windows CRLF (`\r\n`), or Bash/Zsh inside WSL2 will fail with `\r: command not found`!

---

### 4.5 CMD (`C:\Windows\System32\cmd.exe`)

- **Graceful fallback**: Spawn `cmd.exe` directly with NO script injection (`/K` hooks pollute CMD's prompt/startup).
- `shell_integration_active = false`: gutter dots & command blocks stay cleanly inactive (no error messages, no defensive banners), CWD defaults to initial directory, and normal title (`OSC 0`/`OSC 2` emitted by ConPTY) updates the tab title.

---

## 5. Key & Mouse VT Encoding Spec

### 5.1 Modifier Parameter (`m`)

For xterm CSI modified keys:
```rust
let m: u8 = 1
    + if shift { 1 } else { 0 }
    + if alt   { 2 } else { 0 }
    + if ctrl  { 4 } else { 0 };
// Unmodified: m == 1
// Shift=2, Alt=3, Shift+Alt=4, Ctrl=5, Ctrl+Shift=6, Ctrl+Alt=7, Ctrl+Alt+Shift=8
```

### 5.2 Navigation & Cursor Keys

| Key | Unmodified (`!APP_CURSOR`) | Unmodified (`APP_CURSOR`) | Modified (`m > 1`, both modes) |
|---|---|---|---|
| **Up** | `\x1b[A` | `\x1bOA` | `\x1b[1;{m}A` |
| **Down** | `\x1b[B` | `\x1bOB` | `\x1b[1;{m}B` |
| **Right** | `\x1b[C` | `\x1bOC` | `\x1b[1;{m}C` |
| **Left** | `\x1b[D` | `\x1bOD` | `\x1b[1;{m}D` |
| **Home** | `\x1b[H` | `\x1bOH` | `\x1b[1;{m}H` |
| **End** | `\x1b[F` | `\x1bOF` | `\x1b[1;{m}F` |
| **Insert** | `\x1b[2~` | `\x1b[2~` | `\x1b[2;{m}~` |
| **Delete** | `\x1b[3~` | `\x1b[3~` | `\x1b[3;{m}~` |
| **PageUp** | `\x1b[5~` | `\x1b[5~` | `\x1b[5;{m}~` |
| **PageDown** | `\x1b[6~` | `\x1b[6~` | `\x1b[6;{m}~` |

### 5.3 Function Keys (F1–F12)

> Note the standard VT220 gaps (no `16` and no `22`).

| Key | Unmodified | Modified (`m > 1`) |
|---|---|---|
| **F1** | `\x1bOP` | `\x1b[1;{m}P` |
| **F2** | `\x1bOQ` | `\x1b[1;{m}Q` |
| **F3** | `\x1bOR` | `\x1b[1;{m}R` |
| **F4** | `\x1bOS` | `\x1b[1;{m}S` |
| **F5** | `\x1b[15~` | `\x1b[15;{m}~` |
| **F6** | `\x1b[17~` | `\x1b[17;{m}~` |
| **F7** | `\x1b[18~` | `\x1b[18;{m}~` |
| **F8** | `\x1b[19~` | `\x1b[19;{m}~` |
| **F9** | `\x1b[20~` | `\x1b[20;{m}~` |
| **F10** | `\x1b[21~` | `\x1b[21;{m}~` |
| **F11** | `\x1b[23~` | `\x1b[23;{m}~` |
| **F12** | `\x1b[24~` | `\x1b[24;{m}~` |

### 5.4 Control, Editing, `Ctrl+key`, `Alt+key`

| Key / Combo | Bytes | Notes |
|---|---|---|
| **Enter** | `\r` (`0x0D`) | `\r\n` if `TermMode::LINE_FEED_NEW_LINE`; `Alt+Enter` → `\x1b\r` |
| **Backspace** | `\x7f` (`0x7F` DEL) | `Ctrl+Backspace` → `\x08` (`BS`); `Alt+Backspace` → `\x1b\x7f` |
| **Tab** | `\t` (`0x09`) | |
| **Shift+Tab** | `\x1b[Z` | BackTab (CBT) |
| **Escape** | `\x1b` (`0x1B`) | `Alt+Escape` → `\x1b\x1b` |
| **`Ctrl+A`..`Ctrl+Z`** | `0x01`..`0x1A` | `(c.to_ascii_lowercase() as u8) - b'a' + 1` |
| **`Ctrl+Space` / `Ctrl+@` / `Ctrl+2`** | `\x00` (`NUL`) | |
| **`Ctrl+[` / `Ctrl+3`** | `\x1b` (`ESC`) | |
| **`Ctrl+\` / `Ctrl+4`** | `\x1c` (`FS`) | |
| **`Ctrl+]` / `Ctrl+5`** | `\x1d` (`GS`) | |
| **`Ctrl+^` / `Ctrl+6`** | `\x1e` (`RS`) | |
| **`Ctrl+_` / `Ctrl+/` / `Ctrl+-` / `Ctrl+7`** | `\x1f` (`US`) | |
| **`Ctrl+8`** | `\x7f` (`DEL`) | |
| **`Alt+<char>`** | `\x1b` + UTF-8 bytes | `Ctrl+Alt+A` → `\x1b\x01` |
| **Printable / IME Commit** | Raw UTF-8 bytes | Scroll display to `Scroll::Bottom` on user typing! |

> **Windows AltGr Gotcha**: On non-US keyboards, Windows reports `AltGr` as `Ctrl + Alt`. If `ctrl && alt` arrives alongside a committed printable character (from OS text input), send the committed UTF-8 character instead of an `ESC + Ctrl` sequence!

### 5.5 Bracketed Paste & Focus Events

- **Bracketed Paste (`term.mode().contains(TermMode::BRACKETED_PASTE)`)**:
  - Sanitize pasted string: remove any embedded `\x1b[201~` (prevents paste-breakout injection) and normalize `\r\n` → `\r`.
  - Send `\x1b[200~` + payload + `\x1b[201~`.
  - When `BRACKETED_PASTE` is NOT active: normalize `\r\n` → `\r` and `\n` → `\r`, send directly.
- **Focus Reporting (`term.mode().contains(TermMode::FOCUS_IN_OUT)`)**:
  - Focus gained → `\x1b[I`
  - Focus lost → `\x1b[O`

### 5.6 Mouse VT Encoding (SGR 1006, Legacy X10, & Alternate Scroll)

1. **Shift Override**: If `Shift` is held, bypass PTY mouse reporting and handle selection locally (standard terminal convention).
2. **When `mode.intersects(TermMode::MOUSE_MODE)`**:
   - Event filter:
     - `MOUSE_REPORT_CLICK` (1000): press, release, wheel only.
     - `MOUSE_DRAG` (1002): 1000 + drag motion while button held (only emit when cell `(col, row)` changed!).
     - `MOUSE_MOTION` (1003): 1000 + all motion (only emit when cell `(col, row)` changed!).
   - Compute button/flag byte `cb`:
     ```rust
     let base: u8 = match kind {
         Left       => 0,
         Middle     => 1,
         Right      => 2,
         NoneMotion => 3,  // Motion with no button (1003) or X10 release
         WheelUp    => 64,
         WheelDown  => 65,
         WheelLeft  => 66,
         WheelRight => 67,
     };
     let mut cb = base;
     if shift  { cb |= 4; }
     if alt    { cb |= 8; }
     if ctrl   { cb |= 16; }
     if motion { cb |= 32; }
     ```
   - **SGR 1006 (`mode.contains(TermMode::SGR_MOUSE)`)** — 1-based `(cx = col + 1, cy = row + 1)`, unbounded coords:
     - Press / Motion / Wheel: `format!("\x1b[<{cb};{cx};{cy}M")`
     - Release (keeps original button `0/1/2` in `cb`, lowercase `m`!): `format!("\x1b[<{cb};{cx};{cy}m")`
   - **Legacy X10/Normal fallback (when `!SGR_MOUSE`)**:
     - Clamp `cx = (col + 1).min(223) as u8`, `cy = (row + 1).min(223) as u8`.
     - Release uses `base = 3`.
     - Bytes: `[0x1b, b'[', b'M', 32 + cb, 32 + cx, 32 + cy]`.
3. **Alternate Scroll (`mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)` and `!mode.intersects(TermMode::MOUSE_MODE)`)**:
   - Mouse wheel sends Arrow Up (`\x1bOA` if `APP_CURSOR` else `\x1b[A`) or Arrow Down (`\x1bOB` if `APP_CURSOR` else `\x1b[B`), repeated `lines` times (typically 3 per wheel notch), enabling smooth scrolling in `less`, `man`, `git log`, etc.
4. **Primary Screen Wheel (when `!ALT_SCREEN` and `!MOUSE_MODE`)**:
   - `term.scroll_display(Scroll::Delta(lines))` (positive = up into history, negative = down).
