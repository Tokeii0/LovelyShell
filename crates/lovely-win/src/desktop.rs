//! Windows desktop integration via `cpui-desktop 0.4.3`:
//! single-instance guard, system tray icon + Simplified Chinese menu, and Quake global hotkeys.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;

use cpui::{AppControl, Bitmap, Key, KeyCode, Mods, Shortcut, Waker, Window};
use cpui_desktop::{
    Acquired, Event as DesktopHotkeyEvent, GlobalShortcuts, SingleInstance, Tray,
    TrayEvent as DesktopTrayEvent, TrayItem, TrayMenu,
};

use crate::error::{Result, WinError};

/// Default Windows AppUserModelID / desktop identifier for LovelyShell.
pub const DEFAULT_APP_ID: &str = "com.lovelyshell.app";

/// Separate Windows AppUserModelID / single-instance identifier for elevated (Administrator) runs.
pub const ADMIN_APP_ID: &str = "com.lovelyshell.app.admin";

/// Returns `true` when the current process is running with an elevated (Administrator) Win32 token.
///
/// Cached in a `OnceLock` because process token elevation is immutable for the process lifetime.
pub fn is_current_process_elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(query_current_process_elevated)
}

/// Returns [`ADMIN_APP_ID`] when running elevated, or [`DEFAULT_APP_ID`] otherwise.
pub fn effective_app_id() -> &'static str {
    if is_current_process_elevated() {
        ADMIN_APP_ID
    } else {
        DEFAULT_APP_ID
    }
}

#[cfg(windows)]
fn query_current_process_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: Queries the current process's access token with read-only `TOKEN_QUERY`.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0
        || token.is_null()
    {
        return false;
    }

    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned: u32 = 0;
    // SAFETY: Valid token handle and exact `TOKEN_ELEVATION` output buffer.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    // SAFETY: Close opened token handle.
    unsafe { CloseHandle(token) };
    ok != 0 && elevation.TokenIsElevated != 0
}

#[cfg(not(windows))]
fn query_current_process_elevated() -> bool {
    false
}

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

/// Embedded 64×64 RGBA PNG of LovelyShell's chibi mascot icon.
static APP_ICON_64_PNG: &[u8] = include_bytes!("../../../assets/icon_64.png");
static APP_ICON_64_CACHE: OnceLock<Bitmap> = OnceLock::new();
static APP_ICON_32_CACHE: OnceLock<Bitmap> = OnceLock::new();

/// Return LovelyShell's cached 64×64 RGBA mascot [`Bitmap`] for `Options::icon` and the custom titlebar.
pub fn app_icon_bitmap() -> Bitmap {
    APP_ICON_64_CACHE
        .get_or_init(|| {
            Bitmap::from_png(APP_ICON_64_PNG)
                .expect("embedded assets/icon_64.png must be a valid PNG")
        })
        .clone()
}

/// Return LovelyShell's cached 32×32 RGBA mascot [`Bitmap`] for the Windows system tray.
pub fn app_icon_small_bitmap() -> Bitmap {
    APP_ICON_32_CACHE
        .get_or_init(|| {
            let rgba = generate_tray_icon_rgba(32);
            Bitmap::from_rgba(32, 32, rgba).expect("32×32 mascot icon bitmap")
        })
        .clone()
}

/// Resample LovelyShell's embedded 64×64 mascot RGBA icon to `size × size` non-premultiplied RGBA
/// using premultiplied-alpha filtering so transparent edges stay crisp with zero color halos.
pub fn generate_tray_icon_rgba(size: u32) -> Vec<u8> {
    let size = size.max(1);
    let src = app_icon_bitmap();
    let (src_w, src_h) = src.size();
    let src_rgba = src.rgba();

    if size == src_w && size == src_h {
        return src_rgba.to_vec();
    }

    resample_rgba_premultiplied(src_rgba, src_w, src_h, size, size)
}

/// Create a CPUI [`Bitmap`] from [`generate_tray_icon_rgba`].
pub fn generate_tray_icon_bitmap(size: u32) -> Option<Bitmap> {
    let size = size.max(1);
    if size == 64 {
        return Some(app_icon_bitmap());
    }
    if size == 32 {
        return Some(app_icon_small_bitmap());
    }
    Bitmap::from_rgba(size, size, generate_tray_icon_rgba(size))
}

fn resample_rgba_premultiplied(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let sw = src_w as usize;
    let sh = src_h as usize;

    // Area box filter when downscaling (e.g. 64->32 or 64->16) for sharp icon detail;
    // premultiplied bilinear when upscaling.
    if dst_w <= src_w && dst_h <= src_h {
        let scale_x = src_w as f32 / dst_w as f32;
        let scale_y = src_h as f32 / dst_h as f32;
        for y in 0..dst_h as usize {
            let y0 = y as f32 * scale_y;
            let y1 = (y as f32 + 1.0) * scale_y;
            let sy_start = (y0.floor() as usize).min(sh - 1);
            let sy_end = (y1.ceil() as usize).min(sh).max(sy_start + 1);
            for x in 0..dst_w as usize {
                let x0 = x as f32 * scale_x;
                let x1 = (x as f32 + 1.0) * scale_x;
                let sx_start = (x0.floor() as usize).min(sw - 1);
                let sx_end = (x1.ceil() as usize).min(sw).max(sx_start + 1);

                let mut acc_r = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_b = 0.0f32;
                let mut acc_a = 0.0f32;
                let mut acc_w = 0.0f32;

                for sy in sy_start..sy_end {
                    let wy = ((sy as f32 + 1.0).min(y1) - (sy as f32).max(y0)).max(0.0);
                    for sx in sx_start..sx_end {
                        let wx = ((sx as f32 + 1.0).min(x1) - (sx as f32).max(x0)).max(0.0);
                        let w = wx * wy;
                        if w <= 0.0 {
                            continue;
                        }
                        let i = (sy * sw + sx) * 4;
                        let a = src[i + 3] as f32 / 255.0;
                        acc_r += (src[i] as f32) * a * w;
                        acc_g += (src[i + 1] as f32) * a * w;
                        acc_b += (src[i + 2] as f32) * a * w;
                        acc_a += a * w;
                        acc_w += w;
                    }
                }

                let out = (y * (dst_w as usize) + x) * 4;
                if acc_w > 0.0 && acc_a > 1e-6 {
                    let inv_a = 1.0 / acc_a;
                    dst[out] = (acc_r * inv_a).round().clamp(0.0, 255.0) as u8;
                    dst[out + 1] = (acc_g * inv_a).round().clamp(0.0, 255.0) as u8;
                    dst[out + 2] = (acc_b * inv_a).round().clamp(0.0, 255.0) as u8;
                    dst[out + 3] = ((acc_a / acc_w) * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    } else {
        for y in 0..dst_h as usize {
            let fy = ((y as f32 + 0.5) * (src_h as f32) / (dst_h as f32) - 0.5)
                .clamp(0.0, (src_h - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let ty = fy - y0 as f32;
            for x in 0..dst_w as usize {
                let fx = ((x as f32 + 0.5) * (src_w as f32) / (dst_w as f32) - 0.5)
                    .clamp(0.0, (src_w - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let tx = fx - x0 as f32;

                let samples = [
                    ((y0 * sw + x0) * 4, (1.0 - tx) * (1.0 - ty)),
                    ((y0 * sw + x1) * 4, tx * (1.0 - ty)),
                    ((y1 * sw + x0) * 4, (1.0 - tx) * ty),
                    ((y1 * sw + x1) * 4, tx * ty),
                ];
                let mut acc_r = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_b = 0.0f32;
                let mut acc_a = 0.0f32;
                for (idx, w) in samples {
                    let a = src[idx + 3] as f32 / 255.0;
                    acc_r += (src[idx] as f32) * a * w;
                    acc_g += (src[idx + 1] as f32) * a * w;
                    acc_b += (src[idx + 2] as f32) * a * w;
                    acc_a += a * w;
                }
                let out = (y * (dst_w as usize) + x) * 4;
                if acc_a > 1e-6 {
                    let inv_a = 1.0 / acc_a;
                    dst[out] = (acc_r * inv_a).round().clamp(0.0, 255.0) as u8;
                    dst[out + 1] = (acc_g * inv_a).round().clamp(0.0, 255.0) as u8;
                    dst[out + 2] = (acc_b * inv_a).round().clamp(0.0, 255.0) as u8;
                    dst[out + 3] = (acc_a * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    dst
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
    /// Create and register the tray icon with the embedded 32×32 RGBA mascot icon.
    pub fn new(app_id: &str, waker: Waker) -> Result<Self> {
        let icon = app_icon_small_bitmap();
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
        let bmp64 = app_icon_bitmap();
        assert_eq!(bmp64.size(), (64, 64));
        assert_eq!(bmp64.rgba()[3], 0, "top-left corner should be transparent");
        let center64 = (32 * 64 + 32) * 4;
        assert!(
            bmp64.rgba()[center64 + 3] >= 240,
            "mascot center pixel should be opaque"
        );

        let bmp32 = app_icon_small_bitmap();
        assert_eq!(bmp32.size(), (32, 32));
        assert_eq!(bmp32.rgba()[3], 0);
        let center32 = (16 * 32 + 16) * 4;
        assert!(bmp32.rgba()[center32 + 3] >= 240);

        let rgba = generate_tray_icon_rgba(32);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert_eq!(rgba[3], 0);
        assert!(rgba[center32 + 3] >= 240);

        let bmp = generate_tray_icon_bitmap(32).unwrap();
        assert_eq!(bmp.size(), (32, 32));
        let bmp16 = generate_tray_icon_bitmap(16).unwrap();
        assert_eq!(bmp16.size(), (16, 16));
    }

    #[test]
    fn effective_app_id_matches_elevation_state() {
        let expected = if is_current_process_elevated() {
            ADMIN_APP_ID
        } else {
            DEFAULT_APP_ID
        };
        assert_eq!(effective_app_id(), expected);
        assert_ne!(DEFAULT_APP_ID, ADMIN_APP_ID);
    }
}
