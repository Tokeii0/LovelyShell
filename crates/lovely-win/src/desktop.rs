//! Windows desktop integration via `cpui-desktop 0.4.3`:
//! single-instance guard, system tray icon + Simplified Chinese menu, and Quake global hotkeys.

use std::ffi::OsString;
use std::path::PathBuf;

use cpui::{AppControl, Bitmap, Key, KeyCode, Mods, Shortcut, Waker, Window};
use cpui_desktop::{
    Acquired, Event as DesktopHotkeyEvent, GlobalShortcuts, SingleInstance, Tray,
    TrayEvent as DesktopTrayEvent, TrayItem, TrayMenu,
};

use crate::error::{Result, WinError};

/// Default Windows AppUserModelID / desktop identifier for LovelyShell.
pub const DEFAULT_APP_ID: &str = "com.lovelyshell.app";

/// Arguments and working directory forwarded by a secondary launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleInstanceActivation {
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub activation_token: Option<String>,
}

/// Outcome of acquiring the single-instance lock at process startup.
#[derive(Debug)]
pub enum SingleInstanceOutcome {
    /// This process owns the single-instance endpoint. Keep the guard alive until exit.
    Primary(SingleInstanceGuard),
    /// Another instance is running and received this launch's arguments. Exit cleanly.
    ForwardedToExisting,
}

/// Keeps LovelyShell to a single running instance and receives secondary launch activations.
#[derive(Debug)]
pub struct SingleInstanceGuard {
    inner: SingleInstance,
}

impl SingleInstanceGuard {
    /// Acquire the single-instance lock using `app_id`, forwarding current CLI args if running.
    pub fn acquire(app_id: &str) -> Result<SingleInstanceOutcome> {
        match SingleInstance::acquire(app_id)? {
            Acquired::Held(inner) => Ok(SingleInstanceOutcome::Primary(Self { inner })),
            Acquired::Forwarded => Ok(SingleInstanceOutcome::ForwardedToExisting),
        }
    }

    /// Acquire using [`DEFAULT_APP_ID`].
    pub fn acquire_default() -> Result<SingleInstanceOutcome> {
        Self::acquire(DEFAULT_APP_ID)
    }

    /// Register the CPUI `Waker` invoked whenever a secondary launch forwards arguments.
    pub fn wake_with(&self, waker: Waker) {
        self.inner.wake_with(waker);
    }

    /// Drain all forwarded activations received since the last call.
    pub fn poll_activations(&self) -> Vec<SingleInstanceActivation> {
        self.inner
            .activations()
            .map(|act| SingleInstanceActivation {
                args: act.args().to_vec(),
                cwd: act.cwd().to_path_buf(),
                activation_token: act.activation_token().map(str::to_owned),
            })
            .collect()
    }
}

/// Toggle visibility of `window` for Tray click or Quake drop-down hotkey.
///
/// Hides the window if currently visible and not minimized (returning `false`);
/// otherwise shows/restores and focuses it (returning `true`).
pub fn toggle_window_visibility(app: &mut AppControl<'_>, window: Window) -> bool {
    if app.is_window_visible(window) && !app.is_window_minimized(window) {
        app.hide_window(window);
        false
    } else {
        app.focus_window(window);
        true
    }
}

/// High-level actions emitted by the system tray icon and its context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    ToggleWindow,
    NewTab,
    OpenSettings,
    Quit,
}

const MENU_ID_TOGGLE: &str = "toggle";
const MENU_ID_NEW_TAB: &str = "new-tab";
const MENU_ID_SETTINGS: &str = "settings";
const MENU_ID_QUIT: &str = "quit";

/// Programmatically render a crisp Win11-style rounded terminal icon (`size` × `size` RGBA).
///
/// Features a softly rounded dark slate tile (`#1A1D23`) with a 1px `#6EA8FE` border and
/// clean `>_` prompt glyph so the tray and window icon require zero external asset files.
pub fn generate_tray_icon_rgba(size: u32) -> Vec<u8> {
    let size = size.max(1);
    let s = size as f32;
    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];

    let pad = s * 0.0625;
    let half = (s - 2.0 * pad) * 0.5;
    let cx = s * 0.5;
    let cy = s * 0.5;
    let radius = (s * 0.22).max(2.0);
    let border_w = (s * 0.055).max(1.0);

    // Prompt glyph geometry in normalized [0..1] coordinates
    let stroke = (s * 0.075).max(1.2);
    let chevron_a = (s * 0.27, s * 0.34);
    let chevron_b = (s * 0.46, s * 0.50);
    let chevron_c = (s * 0.27, s * 0.66);
    let bar_a = (s * 0.52, s * 0.64);
    let bar_b = (s * 0.74, s * 0.64);

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            // Signed distance to rounded rectangle
            let dx = (px - cx).abs() - (half - radius);
            let dy = (py - cy).abs() - (half - radius);
            let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
            let inside = dx.max(dy).min(0.0);
            let sdf = outside + inside - radius;

            let tile_alpha = (0.5 - sdf).clamp(0.0, 1.0);
            if tile_alpha <= 0.0 {
                continue;
            }

            // Base slate fill (#1A1D23) with subtle top-to-bottom depth
            let t = py / s;
            let mut r = 26.0 + (20.0 - 26.0) * t;
            let mut g = 29.0 + (23.0 - 29.0) * t;
            let mut b = 35.0 + (30.0 - 35.0) * t;

            // Subtle accent-tinted inner rim (#6EA8FE @ 45%)
            let border_t = ((sdf + border_w) / border_w).clamp(0.0, 1.0);
            if border_t > 0.0 {
                let mix = border_t * 0.45;
                r = r + (110.0 - r) * mix;
                g = g + (168.0 - g) * mix;
                b = b + (254.0 - b) * mix;
            }

            // Chevron `>` in bright mist foreground (#E2E6EE)
            let d_chev = dist_segment((px, py), chevron_a, chevron_b)
                .min(dist_segment((px, py), chevron_b, chevron_c));
            let chev_alpha = (stroke * 0.5 + 0.5 - d_chev).clamp(0.0, 1.0);
            if chev_alpha > 0.0 {
                r = r + (226.0 - r) * chev_alpha;
                g = g + (230.0 - g) * chev_alpha;
                b = b + (238.0 - b) * chev_alpha;
            }

            // Cursor underscore `_` in soft blue accent (#6EA8FE)
            let d_bar = dist_segment((px, py), bar_a, bar_b);
            let bar_alpha = (stroke * 0.5 + 0.5 - d_bar).clamp(0.0, 1.0);
            if bar_alpha > 0.0 {
                r = r + (110.0 - r) * bar_alpha;
                g = g + (168.0 - g) * bar_alpha;
                b = b + (254.0 - b) * bar_alpha;
            }

            let idx = ((y as usize) * (size as usize) + (x as usize)) * 4;
            rgba[idx] = r.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (tile_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    rgba
}

/// Create a CPUI [`Bitmap`] from [`generate_tray_icon_rgba`].
pub fn generate_tray_icon_bitmap(size: u32) -> Option<Bitmap> {
    let size = size.max(1);
    Bitmap::from_rgba(size, size, generate_tray_icon_rgba(size))
}

fn dist_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let len_sq = vx * vx + vy * vy;
    if len_sq <= 1e-6 {
        return ((p.0 - a.0).powi(2) + (p.1 - a.1).powi(2)).sqrt();
    }
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len_sq).clamp(0.0, 1.0);
    let (qx, qy) = (a.0 + t * vx, a.1 + t * vy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

/// Builds the Simplified Chinese tray context menu.
pub fn build_tray_menu() -> TrayMenu {
    TrayMenu::new()
        .item(TrayItem::new(MENU_ID_TOGGLE, "显示 / 隐藏"))
        .item(TrayItem::new(MENU_ID_NEW_TAB, "新建标签"))
        .separator()
        .item(TrayItem::new(MENU_ID_SETTINGS, "设置"))
        .separator()
        .item(TrayItem::new(MENU_ID_QUIT, "退出"))
}

/// Manages the Windows notification area icon and its Simplified Chinese menu.
///
/// Create on the main UI thread (inside `App::update`) and keep alive for the app lifetime.
#[derive(Debug)]
pub struct TrayManager {
    inner: Tray,
}

impl TrayManager {
    /// Create and register the tray icon with a generated 32×32 RGBA Win11 terminal icon.
    pub fn new(app_id: &str, waker: Waker) -> Result<Self> {
        let icon = generate_tray_icon_bitmap(32)
            .ok_or_else(|| WinError::Desktop("无法生成托盘图标".into()))?;
        let inner = Tray::new(app_id, &icon)?;
        inner.wake_with(waker);
        inner.set_tooltip("LovelyShell");
        inner.set_menu(&build_tray_menu());
        Ok(Self { inner })
    }

    /// Update the CPUI wakeup handle.
    pub fn wake_with(&self, waker: Waker) {
        self.inner.wake_with(waker);
    }

    /// Update the tray hover tooltip (Windows truncates past 127 UTF-16 units).
    pub fn set_tooltip(&self, tooltip: &str) {
        self.inner.set_tooltip(tooltip);
    }

    /// Drain tray clicks and menu picks since the previous frame.
    pub fn poll_events(&self) -> Vec<TrayEvent> {
        self.inner
            .events()
            .filter_map(|ev| match ev {
                DesktopTrayEvent::Clicked => Some(TrayEvent::ToggleWindow),
                DesktopTrayEvent::Menu(id) => match id.as_str() {
                    MENU_ID_TOGGLE => Some(TrayEvent::ToggleWindow),
                    MENU_ID_NEW_TAB => Some(TrayEvent::NewTab),
                    MENU_ID_SETTINGS => Some(TrayEvent::OpenSettings),
                    MENU_ID_QUIT => Some(TrayEvent::Quit),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }
}

/// Global hotkey actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    QuakeToggle,
}

/// Parse a user-configured Quake hotkey string (e.g. ``"Ctrl+`"``, `"Alt+Space"`,
/// `"Ctrl+Shift+Space"`, `"Alt+F12"`) into a [`cpui::Shortcut`] compatible with
/// `cpui-desktop` `GlobalShortcuts`.
pub fn parse_quake_hotkey(spec: &str) -> Result<Shortcut> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(WinError::InvalidHotkey("空快捷键".into()));
    }

    let parts = split_hotkey_tokens(trimmed);
    if parts.is_empty() {
        return Err(WinError::InvalidHotkey(trimmed.into()));
    }

    let mut mods = Mods::default();
    let (mod_parts, key_part) = parts.split_at(parts.len() - 1);
    for m in mod_parts {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods.ctrl = true,
            "alt" | "option" => mods.alt = true,
            "shift" => mods.shift = true,
            "mod" => {
                if cfg!(target_vendor = "apple") {
                    mods.cmd = true;
                } else {
                    mods.ctrl = true;
                }
            }
            "cmd" | "win" | "super" | "meta" => {
                return Err(WinError::HotkeyUnsupported);
            }
            _ => return Err(WinError::InvalidHotkey(trimmed.into())),
        }
    }

    let key = parse_hotkey_key(key_part[0])
        .ok_or_else(|| WinError::InvalidHotkey(trimmed.into()))?;

    Ok(Shortcut { mods, key })
}

fn split_hotkey_tokens(spec: &str) -> Vec<&str> {
    // Support both `+`-delimited (`Ctrl+\``, `Ctrl+Shift+Plus`) and `-`-delimited (`ctrl-\``) specs.
    if spec.contains('+') {
        if let Some(prefix) = spec.strip_suffix("++") {
            let mut tokens: Vec<&str> = prefix
                .split('+')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if !tokens.is_empty() {
                tokens.push("+");
            }
            return tokens;
        }
        spec.split('+')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else if spec.contains('-') && spec.len() > 1 {
        if let Some(prefix) = spec.strip_suffix("--") {
            let mut tokens: Vec<&str> = prefix
                .split('-')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if !tokens.is_empty() {
                tokens.push("-");
            }
            return tokens;
        }
        spec.split('-')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        vec![spec]
    }
}

fn parse_hotkey_key(token: &str) -> Option<KeyCode> {
    const ALLOWED_PUNCT: &str = "`-=[]\\;',./";

    let lower = token.to_ascii_lowercase();
    let named = match lower.as_str() {
        "backquote" | "grave" | "tilde" => return Some(KeyCode::Char('`')),
        "minus" => return Some(KeyCode::Char('-')),
        "equal" | "equals" | "plus" | "+" => return Some(KeyCode::Char('=')),
        "comma" => return Some(KeyCode::Char(',')),
        "period" | "dot" => return Some(KeyCode::Char('.')),
        "slash" => return Some(KeyCode::Char('/')),
        "backslash" => return Some(KeyCode::Char('\\')),
        "semicolon" => return Some(KeyCode::Char(';')),
        "quote" | "apostrophe" => return Some(KeyCode::Char('\'')),
        "bracketleft" => return Some(KeyCode::Char('[')),
        "bracketright" => return Some(KeyCode::Char(']')),
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" | "ins" => Key::Insert,
        "left" | "arrowleft" => Key::Left,
        "right" | "arrowright" => Key::Right,
        "up" | "arrowup" => Key::Up,
        "down" | "arrowdown" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "space" => Key::Space,
        "escape" | "esc" => Key::Escape,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        _ => {
            let mut chars = token.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let lc = c.to_ascii_lowercase();
            if lc.is_ascii_alphanumeric() || ALLOWED_PUNCT.contains(lc) {
                return Some(KeyCode::Char(lc));
            }
            return None;
        }
    };
    Some(KeyCode::Named(named))
}

/// Manages system-wide global hotkeys (used for Quake drop-down toggle).
#[derive(Debug)]
pub struct GlobalHotkeyManager {
    inner: GlobalShortcuts,
    quake_shortcut: Option<Shortcut>,
}

impl GlobalHotkeyManager {
    /// Initialize the system global shortcut backend.
    pub fn new(app_id: &str) -> Result<Self> {
        let inner = GlobalShortcuts::new(app_id)?;
        Ok(Self {
            inner,
            quake_shortcut: None,
        })
    }

    /// Register the CPUI wakeup handle invoked whenever a registered hotkey fires.
    pub fn wake_with(&self, waker: Waker) {
        self.inner.wake_with(waker);
    }

    /// Parse and register the configured Quake hotkey, replacing any previous registration.
    pub fn register_quake_hotkey(&mut self, spec: &str) -> Result<Shortcut> {
        let shortcut = parse_quake_hotkey(spec)?;
        if self.quake_shortcut == Some(shortcut) {
            return Ok(shortcut);
        }
        let previous = self.quake_shortcut.take();
        if let Some(old) = previous {
            self.inner.unregister(old);
        }
        match self.inner.register(shortcut, "唤出/隐藏终端") {
            Ok(()) => {
                self.quake_shortcut = Some(shortcut);
                Ok(shortcut)
            }
            Err(err) => {
                // Attempt to restore previous hotkey on failure.
                if let Some(old) = previous
                    && self.inner.register(old, "唤出/隐藏终端").is_ok()
                {
                    self.quake_shortcut = Some(old);
                }
                Err(err.into())
            }
        }
    }

    /// Unregister the active Quake hotkey, if any.
    pub fn unregister_quake_hotkey(&mut self) {
        if let Some(old) = self.quake_shortcut.take() {
            self.inner.unregister(old);
        }
    }

    /// Currently registered Quake shortcut, if any.
    pub fn active_quake_shortcut(&self) -> Option<Shortcut> {
        self.quake_shortcut
    }

    /// Drain global hotkey events since the last call.
    pub fn poll_events(&mut self) -> Vec<HotkeyEvent> {
        let mut out = Vec::new();
        for ev in self.inner.events() {
            match ev {
                DesktopHotkeyEvent::Pressed(sc) if self.quake_shortcut == Some(sc) => {
                    out.push(HotkeyEvent::QuakeToggle);
                }
                DesktopHotkeyEvent::Rejected(sc) if self.quake_shortcut == Some(sc) => {
                    self.quake_shortcut = None;
                }
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_quake_hotkey_supports_standard_configs() {
        let sc = parse_quake_hotkey("Ctrl+`").unwrap();
        assert_eq!(
            sc,
            Shortcut {
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
                key: KeyCode::Char('`'),
            }
        );

        let sc = parse_quake_hotkey("Alt+Shift+Space").unwrap();
        assert_eq!(
            sc,
            Shortcut {
                mods: Mods {
                    alt: true,
                    shift: true,
                    ..Mods::default()
                },
                key: KeyCode::Named(Key::Space),
            }
        );

        let sc = parse_quake_hotkey("ctrl-shift-f12").unwrap();
        assert_eq!(
            sc,
            Shortcut {
                mods: Mods {
                    ctrl: true,
                    shift: true,
                    ..Mods::default()
                },
                key: KeyCode::Named(Key::F12),
            }
        );

        let sc = parse_quake_hotkey("Alt+Backquote").unwrap();
        assert_eq!(sc.key, KeyCode::Char('`'));
        assert!(sc.mods.alt);

        let sc = parse_quake_hotkey("Ctrl++").unwrap();
        assert_eq!(sc.key, KeyCode::Char('='));
        assert!(sc.mods.ctrl);

        let sc = parse_quake_hotkey("Ctrl+-").unwrap();
        assert_eq!(sc.key, KeyCode::Char('-'));
        assert!(sc.mods.ctrl);

        assert!(matches!(
            parse_quake_hotkey("Win+`"),
            Err(WinError::HotkeyUnsupported)
        ));
        assert!(matches!(
            parse_quake_hotkey(""),
            Err(WinError::InvalidHotkey(_))
        ));
        assert!(matches!(
            parse_quake_hotkey("++"),
            Err(WinError::InvalidHotkey(_))
        ));
        assert!(matches!(
            parse_quake_hotkey("Ctrl+中文"),
            Err(WinError::InvalidHotkey(_))
        ));
    }

    #[test]
    fn tray_icon_rgba_has_valid_dimensions_and_visible_pixels() {
        let rgba = generate_tray_icon_rgba(32);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        // Corner pixel should be transparent (rounded corners).
        assert_eq!(rgba[3], 0);
        // Center pixel should be opaque.
        let center = (16 * 32 + 16) * 4;
        assert_eq!(rgba[center + 3], 255);
        // Bitmap construction must succeed.
        let bmp = generate_tray_icon_bitmap(32).unwrap();
        assert_eq!(bmp.size(), (32, 32));
    }
}
