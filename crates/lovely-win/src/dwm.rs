//! Windows 11 DWM appearance: dark title bar attribute, rounded corners,
//! Mica / MicaAlt / Acrylic backdrop material, and optional window opacity.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use lovely_config::BackdropMode;

static LAST_BACKDROP_BY_HWND: OnceLock<Mutex<HashMap<isize, BackdropMode>>> = OnceLock::new();

/// Minimum supported window opacity (matches `lovely-config`).
pub const MIN_WINDOW_OPACITY: f32 = 0.70;

/// Threshold above which `WS_EX_LAYERED` is cleared so DWM backdrops remain crisp.
pub const OPAQUE_THRESHOLD: f32 = 0.999;

/// Standard `DWMWA_USE_IMMERSIVE_DARK_MODE` attribute ID (Windows 10 2004 / Build 19041+ and Windows 11).
pub const DWMWA_USE_IMMERSIVE_DARK_MODE_ATTR: u32 = 20;

/// Legacy `DWMWA_USE_IMMERSIVE_DARK_MODE` attribute ID (Windows 10 1809–1909 / Build 17763–18363).
pub const DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY_ATTR: u32 = 19;

/// Ordered DWM dark title bar attribute IDs tried on Windows: modern `20` first, then legacy `19`.
pub const DARK_MODE_DWM_ATTRIBUTES: [u32; 2] = [
    DWMWA_USE_IMMERSIVE_DARK_MODE_ATTR,
    DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY_ATTR,
];

/// Try applying dark title bar attributes in preference order (`20` -> `19`), returning the
/// first attribute ID whose `HRESULT` succeeded (`hr >= 0`), or `None` when unsupported
/// (e.g. Windows 10 1507–1803).
pub(crate) fn try_apply_dark_mode_attributes<F>(mut set_attr: F) -> Option<u32>
where
    F: FnMut(u32) -> i32,
{
    DARK_MODE_DWM_ATTRIBUTES
        .into_iter()
        .find(|&attr| set_attr(attr) >= 0)
}

/// Extract the native Win32 `HWND` from a CPUI [`cpui::Ui`] as `isize`.
///
/// Returns `0` when running headless (e.g. `cpui-test`) or on non-Windows platforms.
pub fn extract_hwnd(ui: &cpui::Ui<'_>) -> isize {
    if let Ok(handle) = ui.window_handle()
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        return win32.hwnd.get();
    }
    0
}

/// Map `BackdropMode` to Win11 `DWMWA_SYSTEMBACKDROP_TYPE` (`DWM_SYSTEMBACKDROP_TYPE`) value.
///
/// - `1` = `DWMSBT_DISABLE` (`None`)
/// - `2` = `DWMSBT_MAINWINDOW` (`Mica`)
/// - `3` = `DWMSBT_TRANSIENTWINDOW` (`Acrylic`)
/// - `4` = `DWMSBT_TABBEDWINDOW` (`MicaAlt`)
pub const fn dwm_backdrop_value(backdrop: BackdropMode) -> u32 {
    match backdrop {
        BackdropMode::None => 1,
        BackdropMode::Mica => 2,
        BackdropMode::Acrylic => 3,
        BackdropMode::MicaAlt => 4,
    }
}

/// Compute the sequence of `DWMWA_SYSTEMBACKDROP_TYPE` values required to transition reliably
/// on Windows 11.
///
/// When switching to a different non-`None` material (e.g. `Mica` -> `MicaAlt` -> `Acrylic`),
/// Win11 DWM can ignore direct attribute overwrites unless `DWMSBT_DISABLE` (`1`) is set first.
pub fn backdrop_transition_values(prev: Option<BackdropMode>, next: BackdropMode) -> Vec<u32> {
    let target = dwm_backdrop_value(next);
    if next == BackdropMode::None {
        return vec![target];
    }
    if prev == Some(next) {
        return vec![target];
    }
    vec![dwm_backdrop_value(BackdropMode::None), target]
}

/// Clamp window opacity into `0.70..=1.0` and convert to Win32 `LWA_ALPHA` byte (`179..=255`).
pub fn opacity_to_alpha(opacity: f32) -> u8 {
    let clamped = if opacity.is_finite() {
        opacity.clamp(MIN_WINDOW_OPACITY, 1.0)
    } else {
        1.0
    };
    (clamped * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Apply Win11 DWM dark mode, rounded corners, system backdrop material, and window opacity.
///
/// - Silently no-ops when `hwnd == 0` (e.g. headless `cpui-test` runs).
/// - Logs unsupported attributes (e.g. Win10 / older builds) via `tracing::debug!` only,
///   falling back gracefully without surfacing errors to the user.
/// - Applies `WS_EX_LAYERED` + `SetLayeredWindowAttributes(LWA_ALPHA)` only when
///   `opacity < 0.999`, and cleanly removes `WS_EX_LAYERED` when `opacity >= 0.999`
///   so DWM Mica/Acrylic backdrops remain crisp.
pub fn apply_window_appearance(
    hwnd: isize,
    dark_mode: bool,
    backdrop: BackdropMode,
    opacity: f32,
) {
    if hwnd == 0 {
        return;
    }

    let clamped_opacity = if opacity.is_finite() {
        opacity.clamp(MIN_WINDOW_OPACITY, 1.0)
    } else {
        1.0
    };

    #[cfg(windows)]
    apply_windows(hwnd, dark_mode, backdrop, clamped_opacity);

    #[cfg(not(windows))]
    {
        let _ = (dark_mode, backdrop, clamped_opacity);
    }
}

#[cfg(windows)]
fn apply_windows(hwnd_raw: isize, dark_mode: bool, backdrop: BackdropMode, opacity: f32) {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmFlush,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RedrawWindow,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetWindowLongW, SetWindowPos,
        WS_EX_LAYERED,
    };

    let hwnd = hwnd_raw as HWND;

    // 1. Immersive dark mode: try Win10 2004+/Win11 attribute 20 first, then fall back to
    //    Win10 1809–1909 attribute 19; silently ignore on older Win10 (1507–1803).
    let dark_val: i32 = i32::from(dark_mode);
    let applied_dark_attr = try_apply_dark_mode_attributes(|attr| {
        // SAFETY: `hwnd` is a non-null window handle supplied by caller; `dark_val` is valid for call.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attr,
                (&raw const dark_val).cast::<c_void>(),
                size_of::<i32>() as u32,
            )
        }
    });
    if applied_dark_attr.is_none() {
        tracing::debug!(
            dark_mode,
            "DWMWA_USE_IMMERSIVE_DARK_MODE (20/19) unsupported"
        );
    }

    // 2. Win11 rounded corners (DWMWA_WINDOW_CORNER_PREFERENCE = 33 -> DWMWCP_ROUND = 2)
    let corner_val: u32 = DWMWCP_ROUND as u32;
    // SAFETY: `hwnd` is non-null; `corner_val` matches DWORD attribute size.
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner_val).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    };
    if hr < 0 {
        tracing::debug!(hr, "DWMWA_WINDOW_CORNER_PREFERENCE unsupported");
    }

    // 3. Win11 system backdrop material (DWMWA_SYSTEMBACKDROP_TYPE = 38)
    //    Reset via `DWMSBT_DISABLE` before applying a new non-`None` backdrop so consecutive
    //    switches (`Mica` -> `MicaAlt` -> `Acrylic` -> `None` -> `Mica`) always re-compose cleanly.
    let cache = LAST_BACKDROP_BY_HWND.get_or_init(|| Mutex::new(HashMap::new()));
    let prev_backdrop = cache
        .lock()
        .ok()
        .and_then(|map| map.get(&hwnd_raw).copied());
    for backdrop_val in backdrop_transition_values(prev_backdrop, backdrop) {
        // SAFETY: `hwnd` is non-null; `backdrop_val` matches DWORD attribute size.
        let hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                (&raw const backdrop_val).cast::<c_void>(),
                size_of::<u32>() as u32,
            )
        };
        if hr < 0 {
            tracing::debug!(hr, ?backdrop, backdrop_val, "DWMWA_SYSTEMBACKDROP_TYPE unsupported");
        }
    }
    if let Ok(mut map) = cache.lock() {
        map.insert(hwnd_raw, backdrop);
    }

    // 4. Overall window opacity via WS_EX_LAYERED + LWA_ALPHA only when < 0.999
    // SAFETY: `GetWindowLongW` reads extended styles of `hwnd`.
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if opacity < OPAQUE_THRESHOLD {
        if ex_style & WS_EX_LAYERED == 0 {
            // SAFETY: adding WS_EX_LAYERED on a valid top-level window handle.
            unsafe { SetWindowLongW(hwnd, GWL_EXSTYLE, (ex_style | WS_EX_LAYERED) as i32) };
        }
        let alpha = opacity_to_alpha(opacity);
        // SAFETY: `hwnd` has `WS_EX_LAYERED`; sets constant alpha with no color key.
        let ok = unsafe { SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) };
        if ok == 0 {
            tracing::debug!(alpha, "SetLayeredWindowAttributes failed");
        }
    } else if ex_style & WS_EX_LAYERED != 0 {
        // Cleanly clear WS_EX_LAYERED so DWM Mica/Acrylic stays crisp.
        // SAFETY: clearing WS_EX_LAYERED on a valid window handle.
        unsafe {
            SetWindowLongW(hwnd, GWL_EXSTYLE, (ex_style & !WS_EX_LAYERED) as i32);
        }
    }

    // 5. Force non-client frame recalculation and DWM composition flush so Win11 immediately
    //    applies every consecutive backdrop/dark-mode transition without needing window resize.
    // SAFETY: `hwnd` is a valid non-null top-level window handle; flags avoid synchronous WndProc re-entry.
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        RedrawWindow(
            hwnd,
            std::ptr::null(),
            std::ptr::null_mut(),
            RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
        );
        let _ = DwmFlush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_enum_maps_to_win11_dwm_constants() {
        assert_eq!(dwm_backdrop_value(BackdropMode::None), 1);
        assert_eq!(dwm_backdrop_value(BackdropMode::Mica), 2);
        assert_eq!(dwm_backdrop_value(BackdropMode::Acrylic), 3);
        assert_eq!(dwm_backdrop_value(BackdropMode::MicaAlt), 4);

        // Consecutive transitions across active backdrops reset via DWMSBT_DISABLE (1) first.
        assert_eq!(
            backdrop_transition_values(None, BackdropMode::Mica),
            vec![1, 2]
        );
        assert_eq!(
            backdrop_transition_values(Some(BackdropMode::Mica), BackdropMode::MicaAlt),
            vec![1, 4]
        );
        assert_eq!(
            backdrop_transition_values(Some(BackdropMode::MicaAlt), BackdropMode::Acrylic),
            vec![1, 3]
        );
        assert_eq!(
            backdrop_transition_values(Some(BackdropMode::Acrylic), BackdropMode::None),
            vec![1]
        );
        assert_eq!(
            backdrop_transition_values(Some(BackdropMode::Mica), BackdropMode::Mica),
            vec![2]
        );
    }

    #[test]
    fn opacity_alpha_clamps_into_safe_range() {
        assert_eq!(opacity_to_alpha(1.0), 255);
        assert_eq!(opacity_to_alpha(1.5), 255);
        assert_eq!(opacity_to_alpha(f32::NAN), 255);
        assert_eq!(opacity_to_alpha(f32::INFINITY), 255);
        assert_eq!(opacity_to_alpha(f32::NEG_INFINITY), 255);
        assert_eq!(opacity_to_alpha(0.1), 179); // 0.70 * 255 = 178.5 -> 179
        assert_eq!(opacity_to_alpha(MIN_WINDOW_OPACITY), 179);
        assert_eq!(opacity_to_alpha(0.94), 240);
        assert_eq!(opacity_to_alpha(OPAQUE_THRESHOLD), 255);
    }

    #[cfg(windows)]
    #[test]
    fn win32_dwm_attribute_constants_match_win11_spec() {
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        };
        assert_eq!(DWMWA_USE_IMMERSIVE_DARK_MODE, 20);
        assert_eq!(
            DWMWA_USE_IMMERSIVE_DARK_MODE_ATTR,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32
        );
        assert_eq!(DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY_ATTR, 19);
        assert_eq!(DARK_MODE_DWM_ATTRIBUTES, [20, 19]);
        assert_eq!(DWMWA_WINDOW_CORNER_PREFERENCE, 33);
        assert_eq!(DWMWCP_ROUND, 2);
        assert_eq!(DWMWA_SYSTEMBACKDROP_TYPE, 38);
    }

    #[test]
    fn dark_mode_attribute_fallback_order_tries_20_then_19() {
        const E_INVALIDARG: i32 = -2_147_024_809; // 0x80070057

        // Win10 2004+ / Win11: attribute 20 succeeds immediately without touching 19.
        let mut tried = Vec::new();
        let applied = try_apply_dark_mode_attributes(|attr| {
            tried.push(attr);
            0
        });
        assert_eq!(applied, Some(20));
        assert_eq!(tried, vec![20]);

        // Win10 1809–1909: attribute 20 fails with E_INVALIDARG, falls back to 19.
        let mut tried = Vec::new();
        let applied = try_apply_dark_mode_attributes(|attr| {
            tried.push(attr);
            if attr == 19 { 0 } else { E_INVALIDARG }
        });
        assert_eq!(applied, Some(19));
        assert_eq!(tried, vec![20, 19]);

        // Win10 1507–1803: both 20 and 19 fail, returns None cleanly without error.
        let mut tried = Vec::new();
        let applied = try_apply_dark_mode_attributes(|attr| {
            tried.push(attr);
            E_INVALIDARG
        });
        assert_eq!(applied, None);
        assert_eq!(tried, vec![20, 19]);
    }

    #[test]
    fn null_hwnd_is_safe_noop() {
        apply_window_appearance(0, true, BackdropMode::Mica, 0.94);
        apply_window_appearance(0, false, BackdropMode::None, 1.0);
        apply_window_appearance(0, true, BackdropMode::Acrylic, f32::NAN);
    }
}
