# CPUI 0.4.3 API Reference for LovelyShell (Windows)

> Verified directly against the Rust source code of `cpui 0.4.3`, `cpui-render 0.4.3`, `cpui-desktop 0.4.3`, `cpui-notify 0.4.3`, `cpui-icons 0.4.3`, and `cpui-test 0.4.3`.
> `cpui` re-exports most commonly used items from `cpui-render`, `cpui-icons`, `accesskit`, and `winit::raw_window_handle` at crate root (`cpui::*`).

---

## 1. App Entry, Window Options & Background Wakeup

### 1.1 Entry Points & `App` Trait

```rust
// Entry points (cpui::*)
pub fn run(options: Options, app: impl App) -> Result<(), cpui::Error>;
pub fn run_in_background(options: Options, app: impl App) -> Result<(), cpui::Error>;

pub trait App: 'static {
    /// Immediate-mode UI declaration for the current window (check `ui.window()` if multi-window).
    fn ui(&mut self, ui: &mut Ui<'_>);

    /// Direct CPU rendering callback for areas declared via `ui.custom_area(tag, w, h)`.
    /// Only runs when damaged; must be pure drawing (keep state mutation in `ui()`/`update()`).
    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) { /* no-op */ }

    /// Return `false` to cancel closing `window` (e.g., hide to tray or prompt for confirmation).
    fn close_requested(&mut self, window: Window) -> bool { true }

    /// Runs on startup (before first draw), on every `Waker::wake()`, and after a window closes
    /// — even when zero windows are open. Default quits when `app.windows().is_empty()`.
    fn update(&mut self, app: &mut AppControl<'_>) {
        if app.windows().is_empty() { app.quit(); }
    }
}
```

### 1.2 `Options` (Window Creation & Startup Config)

`cpui::Options` uses builder chaining (`Options::new("LovelyShell")...`):

| Method | Signature / Default | Notes (Windows) |
|---|---|---|
| `Options::new` | `(title: impl Into<String>) -> Options` | Default size `(800.0, 600.0)` logical px |
| `.size` | `(w: impl Length, h: impl Length)` | Content size in logical px (`f32`/`f64`/`i32`/`u32`/`usize`) |
| `.position` / `.centered` | `(x, y)` / `()` | `centered()` centers in primary monitor work area (or parent) |
| `.min_size` / `.max_size` | `(w, h)` | Logical content size bounds |
| `.resizable` | `(bool)` (default `true`) | Enables edge resize |
| `.fullscreen` / `.maximized` | `(bool)` (default `false`) | `fullscreen` uses borderless fullscreen |
| `.always_on_top` | `(bool)` (default `false`) | Sets `WindowLevel::AlwaysOnTop` |
| `.decorations` | `(bool)` (default `true`) | See **Windows Frameless vs Transparent** below |
| `.transparent` | `(bool)` (default `false`) | Per-pixel alpha via `WS_EX_LAYERED` + `UpdateLayeredWindow` |
| `.click_through` | `(bool)` (default `false`) | Passes pointer through window |
| `.focused` / `.visible` | `(bool)` (default `true`) | `visible(false)` starts hidden (e.g., tray/Quake preload) |
| `.skip_taskbar` | `(bool)` (default `false`) | Windows-specific (`WindowAttributesExtWindows::with_skip_taskbar`) |
| `.parent` | `(Window)` | Sets Win32 owner HWND (`with_owner_window`), hides taskbar button |
| `.integrated_title_bar` | `(bool)` (default `false`) | **macOS only**; ignored on Windows (`TitleBarInsets` stays all 0) |
| `.icon` | `(Bitmap)` | Taskbar & title bar icon (`Bitmap::from_rgba` / `Bitmap::from_png`) |
| `.app_id` | `(impl Into<String>)` | Calls `SetCurrentProcessExplicitAppUserModelID` before window creation (shared by taskbar & `cpui-notify`!) |
| `.appearance` | `(Appearance::System \| Light \| Dark)` | Watches Windows registry for system light/dark changes |
| `.theme` / `.themes` | `(Theme)` / `(light: Theme, dark: Theme)` | Global themes across all windows |
| `.text_scale` | `(TextScale::System \| Fixed(f32))` | `Fixed(1.0)` ignores Windows text scaling if desired |
| `.zoom` | `(f32)` (default `1.0`, `0.5..=3.0`) | Interface zoom factor across all windows |
| `.font` / `.mono_font` | `(FontSpec)` | Appends to `fonts.ui` / `fonts.mono` |
| `.fonts` | `(FontSet)` | Full font configuration including custom `FontStack`s & `cjk_language` |
| `.keymap` / `.locale` | `(Keymap)` / `(Locale)` | Global keymap & built-in dialog strings (`Locale::zh_cn()`, `Locale::en()`) |

### 1.3 Windows Frameless, Transparency, Snap Layouts & Raw `HWND`

1. **Recommended Frameless Mode (`decorations(false)` + `transparent(false)`)**:
   - CPUI installs a Win32 `WM_NCCALCSIZE` subclass (`cpui/src/platform/windows/frame.rs`) that **preserves the system drop shadow, Windows 11 rounded corners, and invisible outside sizing frame** on left/right/bottom (plus 5px top edge resize inside content).
   - **Title bar dragging, double-click maximize, right-click system menu**: call `.drag_window()` on your custom title bar `Container` (`ui.row().w_fill().h(36).drag_window()`). Interactive child widgets (tabs, buttons) keep their clicks.
   - **Windows 11 Snap Layouts**: mark your custom maximize button with `.maximize_button()` (`Element::maximize_button`). CPUI installs a `WM_NCHITTEST` subclass (`cpui/src/platform/windows/caption.rs`) returning `HTMAXBUTTON` while forwarding clicks to your CPUI button! Also add `.tab_stop(false)` on window control buttons.
2. **Per-Pixel Alpha Transparent Mode (`transparent(true)`) on Windows**:
   - Implemented via `WS_EX_LAYERED` + `UpdateLayeredWindow(ULW_ALPHA)` (`cpui-render/src/present/layered.rs`).
   - **Trade-offs on Windows**:
     - Forces `decorations = false`; `ui.set_decorations(true)` is ignored.
     - **No** system drop shadow, **no** Windows 11 rounded corners, **no** outside sizing frame (resized from 5px inner edges / 14px corners instead).
     - Pixels with `alpha == 0` are click-through.
     - **Important for Mica/Acrylic**: `WS_EX_LAYERED` + `UpdateLayeredWindow` does **not** compose with DWM `DWMWA_SYSTEMBACKDROP_TYPE` (Mica/Acrylic). If you want Win11 native Mica/Acrylic via DWM, use `transparent(false)` or raw Win32 DWM attributes via `HWND`, OR use `transparent(true)` purely for custom RGBA translucent software compositing (`Color::hex(...).alpha(0.88)`).
3. **Raw Win32 `HWND` Access**:
   `Ui<'_>` implements `cpui::raw_window_handle::HasWindowHandle` and `HasDisplayHandle`:
   ```rust
   use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};

   if let Ok(handle) = ui.window_handle() {
       if let RawWindowHandle::Win32(win32) = handle.as_raw() {
           let hwnd: isize = win32.hwnd.get(); // NonZeroIsize -> cast to HWND
       }
   }
   ```
   *(Returns `Err(HandleError::Unavailable)` in headless `cpui-test` / `Offscreen` runs.)*

4. **Window Control Methods**:
   - Inside `App::ui(&mut self, ui: &mut Ui<'_>)`:
     - `ui.window() -> Window` (`Window::MAIN` or `Window::named(key)`)
     - `ui.window_size() -> (f32, f32)` (logical px), `ui.scale_factor() -> f32`
     - `ui.window_position() -> Option<(f32, f32)>`, `ui.window_focused() -> bool`, `ui.window_maximized() -> bool`
     - `ui.monitors() -> &[Monitor]`, `ui.window_monitor() -> Option<Monitor>` (`Monitor { bounds: Rect, work_area: Rect, scale: f32, primary: bool }`)
     - `ui.set_title(impl Display)`, `ui.set_window_position(x, y)`, `ui.set_window_size(w, h)`
     - `ui.minimize_window()`, `ui.set_window_maximized(bool)`, `ui.set_fullscreen(bool)`, `ui.set_always_on_top(bool)`
     - `ui.set_decorations(bool)`, `ui.set_click_through(bool)`, `ui.drag_window()` (for custom drag handles), `ui.show_window_menu(x, y)`
     - `ui.hide_window()`, `ui.focus_window()`, `ui.close_window()` (skips `close_requested`), `ui.request_close()` (calls `close_requested`), `ui.quit()`
     - `ui.open_window(window, options)`, `ui.is_window_open(window)`
     - `ui.request_attention(Attention::Informational | Attention::Critical)`, `ui.cancel_attention()`
     - `ui.set_badge(impl Display)` (taskbar overlay badge on Windows), `ui.clear_badge()`
   - Inside `App::update(&mut self, app: &mut AppControl<'_>)` (works even when hidden/minimized/no window):
     - `app.windows() -> &[Window]`, `app.is_window_visible(Window) -> bool`, `app.is_window_minimized(Window) -> bool`
     - `app.open_window(Window, Options)`, `app.close_window(Window)`, `app.request_close(Window)`
     - `app.hide_window(Window)`, `app.show_window(Window)`, `app.focus_window(Window)`, `app.focus_window_with_token(Window, Option<&str>)`, `app.minimize_window(Window)`
     - `app.quit()`, `app.waker() -> Waker`

### 1.4 Background Thread Wakeup (`cpui::Waker`) & Timed Redraws

- `cpui::Waker` is `Clone + Send + Sync` wrapping `EventLoopProxy::send_event(Event::Wake)`.
- Obtain it once in `App::update(&mut self, app: &mut AppControl<'_>)` via `app.waker()` (runs on startup before first frame) OR in `App::ui` via `ui.waker()`.
- Calling `waker.wake()` from **any** background thread (ConPTY reader, Git watcher, AI HTTP/SSE streaming thread, SSH reader):
  1. Wakes the winit event loop immediately.
  2. Runs `App::update(&mut self, app)` (drain channels / update state / open or show windows).
  3. Calls `redraw_all()` on every open visible window (runs `App::ui` + `App::paint`).
- **Coalescing tip for high-throughput PTY output**: use an `Arc<AtomicBool>` dirty flag or bounded channel so the PTY thread calls `waker.wake()` only on the `false -> true` transition (reset in `update()`), avoiding flooding the Win32 message queue under `cat huge_file`.
- **Timers & Animations** (inside `App::ui`):
  - `ui.request_repaint()` — redraw on every display refresh (DWM frame clock on Windows).
  - `ui.request_repaint_after(Duration)` — wake once after delay (ideal for cursor blink, debounced git status, status bar clock).
  - `ui.elapsed() -> Duration` — monotonic time since first frame.

```rust
use std::sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc};
use cpui::{App, AppControl, Options, Ui, Waker};

struct ShellApp {
    rx: mpsc::Receiver<Vec<u8>>,
    waker_slot: Arc<std::sync::OnceLock<Waker>>,
    wake_pending: Arc<AtomicBool>,
    terminal_rev: u64,
}

impl App for ShellApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        let _ = self.waker_slot.set(app.waker());
        self.wake_pending.store(false, Ordering::Release);
        while let Ok(bytes) = self.rx.try_recv() {
            // feed bytes to VT parser...
            let _ = bytes;
            self.terminal_rev += 1;
        }
        if app.windows().is_empty() {
            app.quit();
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        // ...
    }
}
// Background PTY thread:
// tx.send(chunk).ok();
// if !wake_pending.swap(true, Ordering::AcqRel) {
//     if let Some(w) = waker_slot.get() { w.wake(); }
// }
```

---

## 2. Layout & Styling

### 2.1 Containers & `Style`

Containers are created on `Ui` and finalized with `.children(|ui| ...)` or `.children_with_response(|ui| ...)`:
- `ui.row()` (`Direction::Row`, default `cross: Align::Center`)
- `ui.column()` (`Direction::Column`, default `cross: Align::Start`)
- `ui.stack()` (`Direction::Stack`, children overlap; later children on top)
- `ui.flow()` (wrapping row)
- `ui.grid(column_min)` / `ui.grid_cols(n)` (supports `.col_weights(&[...])`, `.row_weights(&[...])`, child `.col_span(n)`)
- `ui.container(style: Style)` (reusable `Style`)
- `ui.scroll()` (clipping scrollable container)
- `ui.card()` (themed surface container)

All `Style` builder methods work on both `Style` and `Container`:

- **Sizing** (`cpui::Sizing`: `Fit`, `Grow(f32)`, `Sizing::FILL` = `Grow(1.0)`, `Fixed(f32)`, `Percent(f32)`; plain numbers implement `Into<Sizing>` as `Fixed`):
  `.w(s)`, `.h(s)`, `.size(w, h)`, `.w_fill()`, `.h_fill()`, `.fill()`, `.min_w(l)`, `.max_w(l)`, `.min_h(l)`, `.max_h(l)`, `.aspect_ratio(f32)`, `.layout_priority(f32)`
- **Spacing**:
  `.p(l)`, `.px(l)`, `.py(l)`, `.pt(l)`, `.pr(l)`, `.pb(l)`, `.pl(l)`, `.padding(Edges::all(l) | Edges::xy(x, y))`
  `.m(l)`, `.mx(l)`, `.my(l)`, `.mt(l)`, `.mr(l)`, `.mb(l)`, `.ml(l)`, `.margin(Edges)`
  `.gap(l)`, `.gap_x(l)`, `.gap_y(l)`, `ui.spacer()`, `ui.separator()`, `ui.vertical_separator()`
- **Alignment**:
  `.justify_start()`, `.justify_center()`, `.justify_end()`, `.justify_between()`, `.justify_around()`, `.justify_evenly()`
  `.items_start()`, `.items_center()`, `.items_end()`, `.items_stretch()`, `.items_baseline()`, `.center()`
  Child overrides (on `Container` and `Element`): `.self_start()`, `.self_center()`, `.self_end()`, `.self_stretch()`, `.justify_self_start()`, `.justify_self_center()`, `.justify_self_end()`
- **Colors & Backgrounds**:
  `Color::hex(0x1e1e2e)`, `Color::hex(0x1e1e2e).alpha(0.85)`, `Color { r, g, b, a }`, `color.mix(other, 0.2)`
  `.bg(color)`, `.bg_surface()`, `.bg_muted()`, `.bg_gradient(Gradient::linear(deg, from, to).via(mid))`, `.opacity(0.0..=1.0)`
- **Borders, Radius & Shadows**:
  `.border(width, color)`, `.bordered()`, `.border_solid()`, `.border_dashed()`, `.border_dotted()`
  `.rounded(r)`, `.rounded_sm()`, `.rounded_md()`, `.rounded_lg()`, `.rounded_full()`
  Per-side/corner: `.rounded_t/r/b/l/tl/tr/br/bl(r)` (and `*_sm/md/lg/full`)
  `.shadow(blur, offset_y, color)`, `.shadow_sm/md/lg()`, `.box_shadow(BoxShadow::new(blur, color).offset(x, y).spread(s))`, `.ring(width, color)`
- **Clipping & Positioning**:
  `.overflow_hidden()` (sets `Style.clip = true`)
  `.absolute()`, `.top(l)`, `.right(l)`, `.bottom(l)`, `.left(l)`, `.inset(l)`, `.inset_x(l)`, `.inset_y(l)`, `.offset(dx, dy)`
- **Interactive Container States & Text Inheritance**:
  `.hover(|s| s.bg(t.muted))`, `.active(|s| ...)`, `.focus_within(|s| s.ring(2, t.ring))`
  `.text_color(c)`, `.muted()`, `.text_sm()`, `.text_size(l)`, `.font_bold()`, `.mono()`, `.font(FontKind)`, `.disabled(bool)`
  `.when(cond, |c| ...)`, `.when_some(opt, |c, v| ...)`

### 2.2 Scroll Containers

```rust
let (_, area) = ui.scroll()
    .fill()                              // must fix or fill along scroll axis!
    .scrollbar(cpui::Scrollbar::Hover)   // Hover (default) | Scroll | Auto | Never
    .scrollbar_gutter()                  // reserve gutter so scrollbar never covers buttons
    .stick_to_end()                      // auto-follow bottom (chat / logs)
    // .flex_row()                       // horizontal scroll
    // .both_axes()                      // 2D scroll
    .children_with_response(|ui| { /* ... */ });

let metrics: Option<cpui::ScrollMetrics> = ui.scroll_metrics(&area); // { offset, viewport, extent }
let at_end: bool = ui.is_scrolled_to_end(&area);
ui.set_scroll_offset(&area, 0.0);
ui.scroll_to_end(&area);
ui.scroll_into_view(&child_resp);
```

### 2.3 Mouse-Drag Splitters (`Ui::resizable`)

Built-in, keyboard-accessible (`Role::Splitter`), and freely **nestable** for terminal split panes:

```rust
// Horizontal split (left | right). Use `.vertical()` for top / bottom.
// Use `.size_second()` when `size` tracks the right/bottom pane (e.g. AI sidebar).
ui.resizable(&mut self.split_px)
    .min(180)
    .max(600)
    .min_rest(240)
    .first(|ui| { /* Pane A (clipping column) */ })
    .second(|ui| { /* Pane B (clipping column) */ });
```

### 2.4 Floating Overlays, Modals, Popovers & Z-Order

- **Z-order rule**: Floating layers paint and hit-test in **declaration order** (later declarations sit on top). Modals install a full-window scrim (`Place::Fill`) that blocks pointer and keyboard input to everything beneath it and traps `Tab` focus inside the modal.
- **Custom Overlay**:
  - `ui.overlay(place: Place)` / `ui.overlay_for(&anchor_resp, place: Place)`
  - `cpui::Place`: `Below(Rect)`, `Anchored { anchor: Rect, side: Side, align: Align }`, `At(f32, f32)`, `Center`, `Fill`, `Edge(Side)`
  - `cpui::Side`: `Top | Right | Bottom | Left`
- **Movable/Resizable Non-Modal Panel** (e.g., floating Find bar or Inspector):
  ```rust
  let (_, resp) = ui.floating_panel(&mut self.panel_pos)
      .title("Quick Info")
      .w(320)
      .resizable(&mut self.panel_size)
      .min_size(220, 120)
      .closable()
      .children_with_response(|ui| { /* ... */ });
  if resp.closed() { self.show_panel = false; }
  ```
- **Modal Dialogs, Sheets & Drawers** (managed by hashable key):
  - `ui.open_dialog("settings")`, `ui.close_dialog("settings")`, `ui.is_dialog_open("settings")`, `ui.dialog_dismissed("settings")`
  - `ui.dialog("settings").title("Settings").children(|ui| { ... })` (centered modal; `ui.focus_on_open(&resp)` sets initial focus)
  - `ui.alert_dialog("close", "Close running tab?").description("...").confirm("Close").danger().confirmed()`
  - `ui.sheet("ai").title("AI Assistant").side(Side::Right).size(420).children(|ui| { ... })` (edge-docked modal drawer)
  - `ui.drawer("cmd").title("...").w(560).children(|ui| { ... })` (bottom swipe-to-dismiss modal)
- **Popovers & Toasts**:
  - `ui.popover(&trigger_resp).side(Side::Bottom).align(Align::Start).w(280).children(|ui| { ... })` (`ui.close_popover()`)
  - `ui.hover_card(&trigger_resp).w(280).children(|ui| { ... })`
  - `ui.toast("Copied to clipboard").description("...").tone(Tone::Success)` (`ui.set_toast_position(ToastPosition::BottomRight)`, `ui.set_toast_insets(Edges { top: 36.0, ..Default::default() })`)

---

## 3. Custom Canvas & Monospace Text Rendering

CPUI provides **two** custom drawing APIs. **Use `Ui::custom_area` + `App::paint` for terminal grids**!

| API | Coordinates | Redraw Trigger | Best For |
|---|---|---|---|
| `ui.canvas(w, h).paint(\|p: &mut Painter\| ...)` | Local `(0, 0)..(w, h)` | Only when recorded `Cmd` list changes | Small custom chrome, status dots, sparklines |
| `ui.custom_area(tag, w, h)` + `App::paint(&mut self, tag, frame: &mut Frame, rect: Rect)` | **Window** logical coords (`rect.x, rect.y`) | Every frame, OR only when `.revision(u64)` / rect / damage changes | **Terminal grid** (zero command-buffer allocs, direct CPU compositing, built-in `cell_*` API!) |

> **CRITICAL COORDINATE DIFFERENCE**:
> - `Painter::text(font, (x, top_y), text, color)` takes the **top-left** of the text box (in local canvas coordinates).
> - `Frame::text(font, (x, baseline_y), text, color, clip)` and all `Frame::cell_*` methods take `(x, baseline_y)` in **window logical coordinates** (offset from `rect.x`, `rect.y`)!

### 3.1 `Painter` API (`Ui::canvas`)

```rust
let resp = ui.canvas(Sizing::FILL, 24)
    .focusable()             // or .keys(&[...]) or .ime()
    .rounded(4)
    .track_pointer()         // request frame on mouse move inside
    .paint(|p: &mut cpui::Painter<'_>| {
        let (w, h) = p.size();
        let theme = *p.theme();
        p.opaque(); // skip parent bg fill if covering entire box
        p.rect(Rect::new(0.0, 0.0, w, h), theme.surface);
        p.rounded(Rect::new(2.0, 2.0, w - 4.0, h - 4.0), 4.0, theme.muted);
        p.line((0.0, h - 1.0), (w, h - 1.0), 1.0, theme.border);
        p.circle((12.0, 12.0), 5.0, 1.5, theme.accent);
        p.icon(IconName::Terminal, Rect::new(4.0, 4.0, 16.0, 16.0), theme.foreground);
        let tw = p.measure(Font::mono(13.0), "ready");
        p.text(Font::mono(13.0), (w - tw - 8.0, 4.0), "ready", theme.foreground);
        // Also: p.fill_gradient(...), p.fill_path(...), p.fill_path_gradient(...), p.stroke_path(...)
        // If .ime(): p.ime() -> Option<Ime<'_>>, p.ime_caret(local_rect)
    });
```

### 3.2 `CustomArea` + `Frame` Drawing API (Recommended for Terminal Grids)

In `App::ui`:
```rust
let pane = ui.custom_area(pane_tag, Sizing::FILL, Sizing::FILL)
    .opaque()              // terminal fills its whole rect (faster)
    .revision(term_rev)    // bump whenever terminal grid/cursor/selection/preedit changes
    .ime()                 // enables focus + text/IME + editing keys
    .track_pointer()       // enables hover cursor / URL hover detection
    .aria_role(cpui::accesskit::Role::Terminal)
    .aria_label("Terminal")
    .response();
```

In `App::paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: cpui::Rect)`:
- **Clipping & Opacity**:
  - `frame.within(rect, |frame| { ... })` — nests hard clip rectangle (all inner calls clipped to `rect`).
  - `frame.with_opacity(alpha, |frame| { ... })`
  - `frame.scale() -> f32` — physical pixels per logical pixel (includes display DPI × `ui.zoom()`). Hairline = `1.0 / frame.scale()`.
- **Primitives**:
  - `frame.rect(rect, color)`
  - `frame.rounded(rect, radius: impl Into<Corners>, color)` (`f32` or `[tl, tr, br, bl]`)
  - `frame.rect_clipped(rect, radius, color, clip)`
  - `frame.stroke(&[Stroke::Line(x0, y0, x1, y1), Stroke::Circle(cx, cy, r), Stroke::Arc(cx, cy, r, start_rad, end_rad)], width, color, clip)`
  - `frame.fill_path(&path, FillRule::NonZero, color, clip)` / `frame.stroke_path(&path, StrokeStyle::new(w), color, clip)` / `frame.stroke_rounded(...)`
  - `frame.fill_gradient(rect, radius, GradientShape::Linear(deg), &stops, clip)`
  - `frame.polygon(&[(x, y), ...], color, clip)`
  - `frame.pixels((x, y), w_px, h_px, &rgba, clip)` / `frame.pixels_scaled(rect, w_px, h_px, &rgba, clip)` (useful for Sixel/inline images!)

### 3.3 Built-in Monospace Terminal Cell Renderer on `Frame`

`cpui_render::Frame` ships first-class monospace cell rendering (`cpui-render/src/draw/frame/cells.rs`):

| Method on `Frame` | Purpose |
|---|---|
| `frame.cell_ascii_run(font, (x, baseline), cell, run: &str, color, clip)` | **Fast path** for contiguous styled ASCII runs (sets up font/color/baseline once for the run) |
| `frame.cell_char(font, (x, baseline), cell, cells: usize, c: char, color, clip)` | Single char in `cells` (1 for narrow, 2 for CJK wide). **Auto-stretches** box-drawing (`U+2500..=257F`), block elements (`U+2580..=259F`), Powerline (`U+E0A0..=E0D7`), and legacy computing (`U+1FB00..=1FBFF`) to exact whole physical cell pixels with **zero seams**! |
| `frame.cell_char_in(font, (x, baseline), cell, CellSpan::new(1).with_spare(1), c, color, clip)` | Lets oversized Nerd Font / symbol glyphs borrow trailing empty cell(s) without shrinking |
| `frame.cell_ligatures(font, (x, baseline), cell, run, color, clip) -> bool` | Renders programming ligatures (e.g. `Cascadia Code` `=>`, `!=`) snapped to cell grid; returns `false` if no ligature or fallback needed |
| `frame.cell_sequence(size, (x, baseline), cell, cells, unit: &str, color, clip) -> bool` | Renders color emoji ZWJ sequences (`👨‍👩‍👧`) from `seguiemj.ttf`; returns `false` to fall back to `cell_char` |
| `frame.cell_text(font, (x, baseline), cell, cells, text: &str, color, clip)` | Renders multi-codepoint grapheme clusters / combining marks / Indic scripts centered in `cells` |

### 3.4 Font Families, Styles, CJK Fallback & Pixel-Grid Metrics

- **`Font` construction (`cpui::Font`)**:
  - `Font::ui(size)`, `Font::mono(size)`, `Font::new(FontKind::Custom(idx), size)`
  - Modifiers: `.bold()`, `.weight(FontWeight::SEMIBOLD)` (`THIN` 100 .. `BLACK` 900), `.italic()`, `.tabular_nums()`, `.letter_spacing(f32)`
  - **Underlines / Strikethrough / Curly underlines**: `Font` has no underline field; draw them directly with `frame.rect(...)` (single/double/strikethrough) or `frame.stroke_path(...)` (curly/dotted/dashed) relative to `baseline` and `metrics.descent`.
- **Windows Default Font Chain** (`cpui-render/src/text/font/candidates/windows.rs`):
  - Default `FontKind::Mono`: `CascadiaMono.ttf` → `consola.ttf`
  - Default `FontKind::Ui`: `segoeui.ttf`
  - Automatic Windows Fallbacks: `msyh.ttc` (Microsoft YaHei) → `simsun.ttc` → `segoeui.ttf` → `arial.ttf` → `seguisym.ttf` → `seguiemj.ttf` (color emoji).
- **Explicit Font Configuration (`FontSet` + `Options::fonts`)**:
  - `Options::fonts(font_set)` is loaded at startup (there is no `Ui::set_fonts` at runtime).
  - **Pro Tip for Runtime Font-Family Switching**: Register up to `FontSet::MAX_STACKS` (8) font stacks at startup via `FontSet::add(FontStack::monospaced(...))` returning `FontKind::Custom(0..7)`, then switch `Font::new(active_kind, font_size)` dynamically at zero cost!
  ```rust
  use cpui::{FontKind, FontSet, FontSpec, FontStack, Options};

  let mut fonts = FontSet::default();
  fonts.mono = vec![
      FontSpec::Name("Cascadia Mono".into()),
      FontSpec::Name("Cascadia Code".into()),
      FontSpec::Name("Consolas".into()),
  ];
  fonts.cjk_language = Some("zh-CN".into()); // picks Simplified Han forms (msyh.ttc)
  // Optional extra switchable stacks:
  let cascadia_code: FontKind = fonts.add(FontStack::monospaced(vec![
      FontSpec::Name("Cascadia Code".into()),
  ]));
  let consolas: FontKind = fonts.add(FontStack::monospaced(vec![
      FontSpec::Name("Consolas".into()),
  ]));
  // Check whether a font is installed before using:
  // FontSpec::Name("Cascadia Code".into()).check() -> Result<(), FontError>
  let options = Options::new("LovelyShell").fonts(fonts);
  ```
- **Accurate High-DPI Monospace Cell Metrics** (identical in `App::ui` and `App::paint`):
  ```rust
  let scale = ui.scale_factor(); // or `frame.scale()` in App::paint
  let font = Font::mono(self.font_size);
  // CRITICAL: `.on_pixel_grid(scale)` rounds `cell` to whole physical pixels so columns
  // never wobble (13px/14px) at 125%/150% Windows DPI scaling and box-drawing joins cleanly!
  let m = ui.font_system().metrics(font).on_pixel_grid(scale);
  let cell_w = m.cell;
  let line_h = ((m.ascent + m.descent) * self.line_height_mult * scale).round().max(1.0) / scale;
  let cols = (pane_rect.w / cell_w).floor().max(1.0) as usize;
  let rows = (pane_rect.h / line_h).floor().max(1.0) as usize;
  // Baseline inside row `r`:
  let baseline_y = rect.y + r as f32 * line_h + m.ascent + (line_h - m.ascent - m.descent) * 0.5;
  ```

---

## 4. Input, Focus & Clipboard

### 4.1 Keyboard Events, Modifiers & Terminal Encoding Gotchas

Access raw frame input via `ui.input() -> &cpui::Input`:
- `input.shortcuts: Vec<Shortcut>` — **every** key press (non-synthetic), each with:
  - `shortcut.mods: Mods { cmd: bool, ctrl: bool, alt: bool, shift: bool }`
    - **Windows note**: `mods.cmd` is always `false` on Windows (`Shortcut::command('c')` and `Shortcut::parse("mod-c")` map to `ctrl: true`). The Windows/Super key is not exposed in `Mods`.
    - **Windows note**: `Alt+Space` is intercepted by CPUI on Windows to open the Win32 system window menu.
  - `shortcut.key: KeyCode` (`KeyCode::Char(char)` lowercase unmodified char | `KeyCode::Named(Key)`)
- `input.keys: Vec<Key>` — named keys & synthesized editing actions:
  `Backspace`, `Delete`, `Insert`, `Left`, `Right`, `Up`, `Down`, `Home`, `End`, `Enter`, `Tab`, `Space`, `Escape`, `PageUp`, `PageDown`, `F1..=F12`, plus synthesized `WordLeft` (`Ctrl+Left`), `WordRight` (`Ctrl+Right`), `SelectAll` (`Ctrl+A`), `Copy` (`Ctrl+C`), `Cut` (`Ctrl+X`), `Undo` (`Ctrl+Z`), `Redo` (`Ctrl+Shift+Z` / `Ctrl+Y`).
- `input.text: String` — typed characters (when `!ctrl && !super` and non-control) AND IME committed strings AND auto-pasted clipboard text on `Ctrl+V` / `Shift+Insert`.
- `input.shift: bool`, `input.command: bool` (equals `Ctrl` on Windows).
- `input.preedit: String`, `input.preedit_cursor: Option<(usize, usize)>` (byte range in `preedit`).

> **3 CRITICAL GOTCHAS FOR TERMINAL INPUT IN CPUI 0.4.3**:
> 1. **`Tab` focus escape**: `Context` runs `move_focus()` on `Key::Tab` at the end of `App::ui` even if `CustomArea::keys(&[Key::Tab])` was set! While a terminal pane is focused, you **MUST** call `if pane.focused() && ui.take_key(Key::Tab)` (check `ui.input().shift` for `Shift+Tab` → `\x1b[Z`, else `\t`). `ui.take_key(key)` removes `key` from both `input.keys` and `input.shortcuts`.
> 2. **`Ctrl+V` / `Shift+Insert` auto-paste**: In `app/view.rs`, pressing `Ctrl+V` automatically reads the clipboard into `input.text` (visible in `ime.text()`) and sets `ime.pasted() == true`. Don't double-paste by handling BOTH `Shortcut { ctrl, 'v' }` and `ime.text()`!
> 3. **`Ctrl+<letter>` encoding**: When `Ctrl` is held, `View::key` does **not** put text into `input.text` (except `Ctrl+V`), and instead pushes `Shortcut { mods: Mods { ctrl: true, .. }, key: KeyCode::Char(c) }` into `ui.input().shortcuts` (also mapping `Ctrl+C`/`A`/`X`/`Z`/`Y` into `input.keys` as `Copy`/`SelectAll`/etc.). Read `ui.input().shortcuts` for `Ctrl`/`Alt`/named keys, and `ime.text()` for plain/IME text!

### 4.2 IME (Chinese / Japanese / Korean) on Terminal `CustomArea`

CPUI handles Windows IME natively, including fixing the Win32 `ImmSetCompositionWindow` position for Chinese/Japanese IMEs (`cpui/src/platform/windows/ime.rs`):

```rust
let pane = ui.custom_area(tag, Sizing::FILL, Sizing::FILL)
    .opaque()
    .revision(self.rev)
    .ime()
    .track_pointer()
    .response();

if pane.focused() {
    // 1. Intercept Tab so CPUI doesn't move focus to the next widget
    if ui.take_key(Key::Tab) {
        let seq = if ui.input().shift { b"\x1b[Z".as_slice() } else { b"\t" };
        pty.write(seq);
    }
    // 2. Read committed text, pasted text, and preedit state
    if let Some(ime) = ui.ime_on(&pane) {
        if !ime.text().is_empty() {
            if ime.pasted() { /* wrap in bracketed paste if enabled */ }
            pty.write(ime.text().as_bytes());
        }
        // Track preedit string & cursor for rendering in App::paint
        let preedit: &str = ime.preedit();
        let preedit_cursor: Option<std::ops::Range<usize>> = ime.preedit_cursor();
        // Position OS candidate window at terminal cursor (LOCAL to pane!)
        ui.set_ime_caret(&pane, Rect::new(cursor_local_x, cursor_local_y, cell_w, line_h));
    }
    // 3. Handle Ctrl/Alt/Function/Arrow/Enter/Backspace/Escape via ui.input().shortcuts
    for &sc in &ui.input().shortcuts {
        // encode shortcut -> VT sequence (skip plain chars handled by ime.text() & Ctrl+V if pasted)
    }
}
```

### 4.3 Focus Management

- Declare focusable custom widgets: `.focusable()`, `.keys(&[Key::...])`, or `.ime()`.
- Programmatic focus: `ui.focus(&response)` (takes effect same frame, scrolls into view), `ui.clear_focus()`, `ui.focus_on_open(&response)` (inside `Dialog`).
- Query focus & keys:
  - `response.focused() -> bool`, `response.lost_focus() -> bool`
  - `ui.key_pressed(Key)` (unclaimed window-level keys), `ui.key_pressed_on(&response, Key)` (keys when `response` has focus), `ui.take_key(Key)` (steal key before widgets/Tab see it), `ui.shortcut_pressed(Shortcut)`
  - Declarative commands: `cpui::actions! { enum Cmd { ... } }` + `Keymap::new().bind("mod-t", Cmd::NewTab)` + `ui.action(Cmd::NewTab)`.

### 4.4 Mouse & Pointer Events

On `Response` (returned by `.response()`, `.paint(...)`, `.children_with_response(...)`):
- `resp.rect() -> Rect` (window logical coords from previous layout)
- `resp.hovered() -> bool`, `resp.pressed() -> bool` (primary button held after press on widget), `resp.released() -> bool` (press ended this frame, anywhere)
- `resp.clicked() -> bool`, `resp.clicks() -> u32` (**`1` = single, `2` = double, `3` = triple click!**), `resp.double_clicked() -> bool`
- `resp.secondary_clicked() -> bool` (right-click press), `resp.middle_clicked() -> bool` (middle-click release — great for closing tabs!)

For drag selection & terminal mouse reporting:
- `ui.pointer() -> Option<(f32, f32)>` (window logical coords; subtract `resp.rect().x/y` for local coords)
- `ui.input().pressed` / `.released` / `.down` / `.secondary` / `.middle_pressed` / `.middle_released` / `.middle_down` / `.back` / `.forward`
- `ui.input().scroll` (vertical logical px, positive = down), `ui.input().scroll_x`, `ui.input().scroll_notches`
- `ui.pinch_on(&resp) -> Option<cpui::Pinch>` (`{ factor, center }` — includes Windows precision touchpad pinch & `Ctrl+Wheel` zoom!)
- `ui.set_cursor(CursorIcon::Text | Pointer | ResizeHorizontal | ResizeVertical | Grab | ...)`
- `ui.grab(&resp)` (claim touch drags)

### 4.5 Clipboard

- `ui.copy_text(text: impl Display)` — writes to Windows clipboard after frame (auto-converts `\n` → `\r\n`).
- `ui.clipboard_text() -> Option<String>` — reads Windows clipboard (normalizes `\r\n` → `\n`). Call only on demand (e.g. paste action), not every frame.
- `ui.copy_image(image: ClipboardImage)` / `ui.clipboard_image() -> Option<ClipboardImage>` (`ClipboardImage::from_png`, `ClipboardImage::from_bitmap`, `.png()`, `.into_png()`, `.size()`).

---

## 5. Built-in Widgets & `cpui-icons`

### 5.1 Quick Reference Table

| Widget | Constructor | Key Builder Methods & Responses |
|---|---|---|
| **Text / Headings** | `ui.text(s)`, `ui.heading(s)`, `ui.title(s)` | `.text_size(l)`, `.text_sm()`, `.text_color(c)`, `.muted()`, `.font_bold/semibold/medium()`, `.italic()`, `.mono()`, `.font(FontKind)`, `.truncate()`, `.selectable()`, `.line_height(l)`, `.text_align(Align)` |
| **Single-line Input** | `ui.text_input(&mut s)` | `.placeholder(s)`, `.w(s)`, `.w_fill()`, `.small()`, `.large()`, `.mono()`, `.autofocus()`, `.unframed()`, `.password()`, `.revealable()`, `.read_only()`, `.clearable()`, `.max_length(n)`, `.icon(IconName)`, `.icon_end(IconName)`, `.highlight(range, color)` → `.submitted()` (Enter), `.changed()`, `.lost_focus()`, `.pasted()` |
| **Multiline Input** | `ui.textarea(&mut s)` or `.multiline(rows)` | `.multiline(rows)`, `.max_rows(rows)`, `.h(s)`, `.h_fill()`, `.no_wrap()`, `.mono()`, `.unframed()`, `.autofocus()` (also `ui.text_selection(&r)`, `ui.replace_text(&r, range, s)`, `ui.select_text(&r, range)`) |
| **Button** | `ui.button(label)` | `.primary()`, `.outline()`, `.ghost()`, `.danger()`, `.link()`, `.variant(ButtonVariant)`, `.small()`, `.large()`, `.w(s)`, `.w_fill()`, `.icon(IconSource)`, `.icon_end(IconSource)`, `.icon_only()`, `.loading(bool)`, `.disabled(bool)`, `.tab_stop(bool)`, `.maximize_button()`, `.tooltip(s)`, `.action(A)` → `.clicked()`, `.double_clicked()`, `.middle_clicked()`, `.secondary_clicked()` |
| **Switch / Checkbox** | `ui.switch(&mut b, label)`, `ui.checkbox(&mut b, label)` | Switch: `.min_w`, `.min_h`; Checkbox: `.indeterminate(bool)` → `.changed()` |
| **Slider / Progress** | `ui.slider(&mut n, lo..=hi)`, `ui.progress(frac)` | Slider: `.step(n)`, `.w(s)`, `.w_fill()`, `.min_h(l)` → `.changed()`, `.released()`. Progress: `frac: impl Into<Option<f64>>` (`None` = indeterminate) |
| **Select / Combobox** | `ui.select(&mut val, &[(val, label)])`, `ui.combobox(...)` | `.w(s)`, `.w_fill()`, `.small()`, `.large()`, `.disabled_options(&[...])` → `.changed()` |
| **Tabs** | `ui.tabs(&mut active, &[(id, label)])` | `.closable(&mut closed_opt)`, `.line()`, `.disabled_tabs(&[...])` → `.changed()` (supports middle-click close + horizontal overflow scroll) |
| **Virtual List** | `ui.list(count)` | `.row_height(l)` or `.estimated_row_height(l)`, `.w(s)`, `.h(s)`, `.h_fill()`, `.fill()`, `.stick_to_end()`, `.scrollbar(Scrollbar)`, `.scrollbar_gutter()`, `.scroll_smooth()`, `.row_key(\|i\| key)`, `.show(\|ui, row\| ...)` (`ui.scroll_to_row`, `ui.top_row`, `ui.set_top_row`) |
| **Menus** | `ui.context_menu(&target)`, `ui.dropdown_menu(&trigger)`, `ui.menu_bar()` / `ui.menu(s)` | Inside `.children(\|ui\| ...)`: `ui.menu_item(s)` (`.icon`, `.shortcut`, `.description`, `.checked(bool)`, `.danger()`, `.action`, `.clicked()`), `ui.submenu(s).children(...)`, `ui.menu_separator()`, `ui.menu_label(s)` |
| **Tooltips** | `.tooltip(s)` on `Element`, `ui.tooltip(&resp, s)`, `ui.tooltip_with(&resp, s)` | `tooltip_with`: `.side(Side)`, `.align(Align)`, `.delay(Duration)`, `.children(\|ui\| ...)` |
| **Misc Built-ins** | `ui.badge(s)`, `ui.kbd(s)`, `ui.spinner()`, `ui.alert(s)`, `ui.empty(title)`, `ui.tree(...)`, `ui.table(...)`, `ui.color_picker(...)`, `ui.form()` / `ui.field(label)` | Standard `Element` builder chaining |

### 5.2 Icons (`cpui-icons` 0.4.3 / `cpui::IconName`)

- **Usage**:
  - Standalone: `ui.icon(IconName::Terminal).size(16).text_color(t.muted_foreground)`
  - On buttons/inputs/menus: `.icon(IconName::Plus)`, `.icon_end(IconName::ChevronDown)` (also accepts `&Bitmap` via `IconSource`)
  - In `Painter`: `p.icon(IconName::Check, Rect::new(x, y, 16.0, 16.0), color)`
  - Raw geometry / SVG (via `cpui_icons`): `IconName::Terminal.shapes()`, `IconName::Terminal.to_svg()`
- **Verified `IconName` variants useful for LovelyShell** (313 total in `IconName::ALL`):
  - **Window / Title Bar**: `Minus` (minimize), `WindowMaximize`, `WindowRestore`, `Close`, `Pin`, `PinOff`, `Menu`, `More`
  - **Terminal & Splits**: `Terminal`, `Prompt`, `FileShell`, `SplitView` (vertical left/right), `SingleColumn` (horizontal top/bottom), `Compare`, `Sidebar`, `SidebarCollapsed`, `PanelRight`, `PanelRightCollapsed`, `PanelBottom`, `PanelBottomCollapsed`, `Expand`, `Shrink`, `FloatingWindow`
  - **Tabs & Actions**: `Plus`, `PlusCircle`, `Copy`, `Clipboard`, `ClipboardCheck`, `Scissors`, `Play`, `Pause`, `Stop`, `Refresh`, `Sync`, `Search`, `FileSearch`, `ClearResults`, `Replace`, `Regex`, `WholeWord`, `Filter`, `Check`, `Edit`, `Save`, `Trash`, `Archive`, `ExternalLink`, `Link`, `Unlink`, `Download`, `Upload`, `ZoomIn`, `ZoomOut`, `Undo`, `Redo`, `ReturnKey`
  - **Navigation & Chevrons**: `ChevronDown`, `ChevronUp`, `ChevronLeft`, `ChevronRight`, `ChevronUpDown`, `ChevronsLeft`, `ChevronsRight`, `ArrowUp`, `ArrowDown`, `ArrowLeft`, `ArrowRight`, `ArrowUpRight`, `ArrowDownLeft`, `Home`, `History`, `GripVertical`, `GripHorizontal`
  - **Settings & Theme**: `Settings`, `Gear`, `Palette`, `Contrast`, `Sun`, `Moon`, `Font`, `Keyboard`, `Bell`, `BellOff`, `Eye`, `EyeOff`, `Lock`, `Unlock`, `Key`, `Shield`, `ShieldCheck`
  - **AI & Remote / SSH**: `Sparkle` (AI generate), `Send`, `MessageSquare`, `MessageCircle`, `Lightbulb`, `Zap`, `Cpu`, `Server`, `Cloud`, `Globe`, `Plug`, `Wifi`, `WifiOff`, `HardDrive`, `Database`, `Containers`, `FileDocker`
  - **Files & Git**: `Folder`, `FolderOpen`, `FolderPlus`, `File`, `FileCode`, `FileText`, `FileConfig`, `FileDiff`, `FileGit`, `FileKey`, `GitBranch`, `GitCommit`, `GitCompare`, `GitFork`, `GitMerge`, `GitPullRequest`, `Commit`, `Worktree`, `Code`, `Bug`, `Wrench`, `Hammer`, `Rocket`, `Package`
  - **Status**: `Info`, `Warning`, `Error`, `Success`, `Alert`, `Help`, `Loader`, `Clock`, `Timer`

---

## 6. `cpui-desktop` 0.4.3 (Single Instance, Tray, Global Hotkeys & Quake Mode)

All three primitives follow the same pull-based mailbox pattern: call `.wake_with(app.waker())` in `App::update` and drain events via iterator.

### 6.1 `SingleInstance` (Windows Named Pipe)

```rust
use cpui_desktop::{Acquired, SingleInstance};

let instance = match SingleInstance::acquire("com.lovelyshell.app") {
    Ok(Acquired::Held(inst)) => inst,
    Ok(Acquired::Forwarded) => return Ok(()), // args + cwd handed to running instance
    Err(err) => { eprintln!("single instance error: {err}"); /* proceed or exit */ }
};
// Keep `instance` alive inside `App` struct! In `App::update`:
self.instance.wake_with(app.waker());
for act in self.instance.activations() {
    let args: &[std::ffi::OsString] = act.args();
    let cwd: &std::path::Path = act.cwd();
    app.focus_window_with_token(Window::MAIN, act.activation_token());
}
```
- Also: `SingleInstance::acquire_with(id, custom_args)`. On Windows, uses a user-scoped named pipe (`Error::Unreachable` if the existing instance is elevated and the new launch is not).

### 6.2 System Tray (`Tray`, `TrayMenu`, `TrayItem`, `TrayEvent`)

- **Important**: Create `Tray::new(app_id, &icon)` inside `App::update` (on the main UI thread; `!Send`). Keep it alive inside your `App` struct (dropping removes the icon).
- Windows backend (`tray/platform/windows.rs`): runs a hidden `WS_EX_TOOLWINDOW` on a dedicated thread using `Shell_NotifyIconW` (`NOTIFYICON_VERSION_4`) and automatically re-adds the icon on `TaskbarCreated` (Explorer restart).
- `set_tooltip`: truncated to 127 UTF-16 chars on Windows.
- `TrayMenu` is a value description — replace it with `tray.set_menu(&menu)` whenever checked/disabled states change.

```rust
use cpui::Bitmap;
use cpui_desktop::{Tray, TrayEvent, TrayItem, TrayMenu};

let tray = Tray::new("com.lovelyshell.app", &icon_bitmap)?; // icon >= 32x32 RGBA
tray.wake_with(app.waker());
tray.set_tooltip("LovelyShell");
tray.set_menu(
    &TrayMenu::new()
        .item(TrayItem::new("show", "Show / Hide"))
        .item(TrayItem::new("quake", "Quake Mode").checked(self.quake_enabled))
        .separator()
        .submenu("Profiles", TrayMenu::new().item(TrayItem::new("pwsh", "PowerShell")))
        .separator()
        .item(TrayItem::new("quit", "Quit")),
);

// In App::update:
for ev in tray.events() {
    match ev {
        TrayEvent::Clicked => { /* toggle window */ }
        TrayEvent::Menu(id) if id == "quit" => app.quit(),
        TrayEvent::Menu(id) => { /* handle id */ }
        _ => {}
    }
}
```

### 6.3 Global Hotkeys (`GlobalShortcuts`) & Quake Mode Recipe

- Windows backend (`global_shortcuts/platform/windows.rs`): spawns a dedicated message-loop thread calling Win32 `RegisterHotKey(None, id, mods | MOD_NOREPEAT, vk)`.
- Supported keys: ASCII letters/digits, `` `-=[]\;',./ ``, and named keys (`Backspace`, `Delete`, `Insert`, arrows, `Home`, `End`, `Enter`, `Tab`, `Space`, `Escape`, `PageUp`, `PageDown`, `F1..=F12`).
- **Windows limitation**: `cmd`/Win modifier is rejected with `Error::Unsupported`. Use `Alt`, `Ctrl`, `Shift` combinations (e.g., `` Shortcut::parse("alt-`").unwrap() `` or `Shortcut::parse("ctrl-shift-space").unwrap()`).
- Returns `Err(cpui_desktop::Error::Taken)` if another app already registered the hotkey.

**Quake Mode Show/Hide Toggle Recipe** (in `App::update` + `App::close_requested`):
```rust
use cpui::{App, AppControl, Options, Shortcut, Ui, Window};
use cpui_desktop::{Event, GlobalShortcuts, Tray};

// Startup:
let shortcuts = GlobalShortcuts::new("com.lovelyshell.app")?;
let quake_key = Shortcut::parse("alt-`").unwrap();
shortcuts.register(quake_key, "Toggle LovelyShell Quake window")?;
// For a dedicated Quake window, use Options::new("LovelyShell")
//     .decorations(false).always_on_top(true).skip_taskbar(true).visible(false)

// In App::update(&mut self, app: &mut AppControl<'_>):
self.shortcuts.wake_with(app.waker());
for ev in self.shortcuts.events() {
    if ev == Event::Pressed(self.quake_key) {
        if app.is_window_visible(Window::MAIN) && !app.is_window_minimized(Window::MAIN) {
            app.hide_window(Window::MAIN);
        } else {
            app.focus_window(Window::MAIN); // shows if hidden, restores if minimized, brings to front
        }
    }
}
// Keep app alive while hidden in tray/Quake mode (do NOT call app.quit() on empty/hidden window
// unless user chose Quit from tray/menu).
```
*(In `App::ui`, position a Quake drop-down window across the top half of the active screen using `ui.window_monitor()` → `monitor.work_area` with `ui.set_window_position(area.x, area.y)` and `ui.set_window_size(area.w, area.h * 0.45)`.)*

---

## 7. `cpui-notify` 0.4.3 (Windows Desktop Notifications)

- Uses WinRT `ToastNotificationManager::CreateToastNotifierWithId` (`cpui-notify/src/platform/windows.rs`).
- **AppUserModelID**: automatically reuses the process `AppUserModelID` if you set `Options::app_id("com.lovelyshell.app")`; otherwise registers the exe stem under `HKCU\Software\Classes\AppUserModelId\<id>` with `DisplayName = app_name`.
- **Thread-safe**: all methods take `&self` and can be shared across threads via `Arc<Notifications>`.
- **Foreground suppression**: by default (`show_in_front: false`), Windows skips showing the toast when any window of this process is foreground (and removes any stale toast with the same `key`). Set `.show_in_front(true)` to always show.

```rust
use cpui_notify::{Error, Notification, Notifications, Permission};

// Initialize once (e.g. in App::update or App::ui using waker):
let notifications = Notifications::new("LovelyShell", app.waker())?;

// Send (same key replaces existing toast; keep key <= 64 chars on Windows):
let note = Notification::new("Build finished")
    .body("cargo test passed (0.8s)")
    .silent(false)
    .show_in_front(false);
match notifications.send("tab-1-done", note) {
    Ok(()) => {}
    Err(Error::Denied) => { /* disabled in Windows Settings */ }
    Err(err) => eprintln!("notify failed: {err}"),
}

// Drain clicks each frame (waker automatically triggers a frame on click):
for key in notifications.clicked() {
    app.focus_window(Window::MAIN);
    // switch to tab matching `key`
}

// Cleanup:
notifications.remove("tab-1-done");
notifications.clear(); // call before app.quit() if you want to retract active toasts
let perm: Permission = notifications.permission(); // Granted | Denied | Undetermined
```

---

## 8. `cpui-test` 0.4.3 (Headless Driving, Queries & Full-Window PNG Screenshots)

### 8.1 Creating a Headless `Harness`

```rust
use cpui::{FontSet, Theme};
use cpui_test::{Harness, Role, Setup};

// Default: 800x600 @ 1.0x, Theme::light(), built-in Inter + Geist Mono fonts, motion off.
let mut h = Harness::new(my_app);

// Custom setup:
let setup = Setup::new()
    .size(1280, 800)             // logical px
    .scale(1.5)                  // HiDPI scale -> 1920x1200 physical PNG
    .theme(Theme::dark())
    .fonts(FontSet::default())   // use real Windows fonts (Cascadia Mono + YaHei for CJK!),
                                 // OR cpui_test::fonts() for deterministic cross-OS Latin/Mono
    .motion(false);              // disable transitions so changes settle immediately
let mut h = Harness::with(setup, my_app);
```
- Public fields: `h.app: A` (mutate state directly, then call `h.frame()`), `h.ctx: cpui::Context` (set raw `h.ctx.input.*`, `h.ctx.set_theme(...)`, etc.).

### 8.2 Simulating Input, Resize & Time

| Action | Signature |
|---|---|
| Pointer by role/name | `h.click(Role::Button, "New Tab")`, `h.double_click(role, name)`, `h.secondary_click(role, name)`, `h.hover(role, name)` |
| Pointer by coords | `h.click_at((x, y))`, `h.secondary_click_at((x, y))`, `h.middle_click_at((x, y))`, `h.press_at((x, y))`, `h.move_to((x, y))`, `h.release_at((x, y))`, `h.drag_at(from, to)`, `h.scroll_at((x, y), dx, dy)`, `h.leave()` |
| Keyboard & IME | `h.key(Key::Enter)`, `h.shortcut(Shortcut::command('t'))`, `h.type_text("ls -la")`, `h.compose("nihao")` (IME preedit), `h.hold_shift(bool)`, `h.hold_command(bool)` |
| Window / Clock | `h.resize(w, h)`, `h.frame()`, `h.advance(Duration)`, `h.settle()`, `h.now()`, `h.output() -> &FrameOutput` |

### 8.3 Querying Widgets (Accessibility Tree)

`Role` is re-exported from `cpui::accesskit::Role` (`Button`, `TextInput`, `Label`, `CheckBox`, `Switch`, `Slider`, `Tab`, `MenuItem`, `Dialog`, `Splitter`, `Terminal`, ...):
- `h.get(role, name) -> Element` (panics if 0 or >1 match)
- `h.find(role, name) -> Option<Element>` (panics if >1 match)
- `h.only(role) -> Element` (panics unless exactly 1)
- `h.all(role) -> Vec<Element>`
- `h.focused() -> Option<Element>`
- `Element`: `.id`, `.node` (`accesskit::Node`: `.value()`, `.toggled()`, `.is_disabled()`, etc.), `.name() -> Option<&str>`, `.rect() -> Rect`, `.center() -> (f32, f32)`.

### 8.4 Capturing & Saving Full-Window PNG Screenshots to Disk

**Recipe A — Arbitrary Path on Disk (zero external PNG crate needed!):**
`h.snapshot()` returns `&cpui::Snapshot` (`{ pixels: Vec<u32>, width: u32, height: u32 }`, packed `0xAARRGGBB`).
`cpui` includes a built-in PNG encoder exposed publicly via `Bitmap::from_rgba` + `ClipboardImage::from_bitmap` (or `cpui_render::png::encode` if `cpui-render` is a direct dev-dependency):

```rust
use std::path::Path;
use cpui::{Bitmap, ClipboardImage, Snapshot};

pub fn save_snapshot_png(snap: &Snapshot, path: impl AsRef<Path>) -> std::io::Result<()> {
    let rgba: Vec<u8> = snap
        .pixels
        .iter()
        .flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, 0xff])
        .collect();
    let bitmap = Bitmap::from_rgba(snap.width, snap.height, rgba)
        .expect("snapshot dimensions match pixel buffer");
    let png_bytes = ClipboardImage::from_bitmap(&bitmap)
        .expect("non-empty snapshot")
        .into_png();
    if let Some(parent) = path.as_ref().parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png_bytes)
}

// Usage in a visual verification test:
// let mut h = Harness::with(Setup::new().size(1280, 800).theme(Theme::dark()).fonts(FontSet::default()), app);
// save_snapshot_png(h.snapshot(), "target/screenshots/main_window.png").unwrap();
```
*(If using `cpui-render` directly, `cpui_render::png::encode(snap.width, snap.height, &rgba)` performs the exact same PNG encoding without the intermediate `Bitmap` allocation.)*

**Recipe B — Built-in Golden Snapshot Testing:**
```rust
h.assert_snapshot("main-window");
// Compares against `tests/snapshots/windows/main-window.png`.
// Run with `CPUI_UPDATE_SNAPSHOTS=1` to record/update reference PNGs.
// On mismatch, writes `main-window.new.png` and `main-window.diff.png` beside the reference.
```
