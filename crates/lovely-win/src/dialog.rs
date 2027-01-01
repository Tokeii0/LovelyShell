//! Win32 native fatal error dialog helper for `#![windows_subsystem = "windows"]` GUI builds.

/// Environment variable that suppresses blocking native error dialogs (for automated tests / CI).
pub const NO_ERROR_DIALOG_ENV: &str = "LOVELYSHELL_NO_ERROR_DIALOG";

fn is_suppressed_env_value(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

/// Returns `true` when [`NO_ERROR_DIALOG_ENV`] is set to `"1"` (or `"true"`).
pub fn is_error_dialog_suppressed() -> bool {
    is_suppressed_env_value(std::env::var(NO_ERROR_DIALOG_ENV).ok().as_deref())
}

#[cfg(any(windows, test))]
fn encode_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .filter(|&unit| unit != 0)
        .chain(std::iter::once(0))
        .collect()
}

/// Display a native Win32 modal error dialog (`MessageBoxW`) with `MB_OK | MB_ICONERROR | MB_SETFOREGROUND`.
///
/// Automatically no-ops when `LOVELYSHELL_NO_ERROR_DIALOG=1` is set in the environment so headless
/// and automated test runs never block on a modal dialog.
pub fn show_fatal_error_dialog(title: &str, message: &str) {
    if is_error_dialog_suppressed() {
        return;
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
        };

        let title_w = encode_wide_nul(title);
        let message_w = encode_wide_nul(message);
        // SAFETY: `message_w` and `title_w` are valid NUL-terminated UTF-16 buffers that outlive
        // the synchronous `MessageBoxW` call; null `HWND` displays an unowned top-level error box.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message_w.as_ptr(),
                title_w.as_ptr(),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }

    #[cfg(not(windows))]
    {
        tracing::error!(title, message, "fatal error");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn suppression_env_value_parses_1_and_true_only() {
        assert!(is_suppressed_env_value(Some("1")));
        assert!(is_suppressed_env_value(Some(" 1 ")));
        assert!(is_suppressed_env_value(Some("true")));
        assert!(is_suppressed_env_value(Some("TRUE")));
        assert!(!is_suppressed_env_value(None));
        assert!(!is_suppressed_env_value(Some("")));
        assert!(!is_suppressed_env_value(Some("0")));
        assert!(!is_suppressed_env_value(Some("false")));
    }

    #[test]
    fn wide_encoding_preserves_chinese_and_strips_interior_nuls() {
        let encoded = encode_wide_nul("启动失败\0详情");
        assert_eq!(encoded.last(), Some(&0));
        let decoded = String::from_utf16_lossy(&encoded[..encoded.len() - 1]);
        assert_eq!(decoded, "启动失败详情");
    }

    #[test]
    fn show_fatal_error_dialog_skips_when_env_suppressed() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os(NO_ERROR_DIALOG_ENV);
        // SAFETY: Serialized by `ENV_LOCK` for this unit test and restored immediately below.
        unsafe { std::env::set_var(NO_ERROR_DIALOG_ENV, "1") };

        assert!(is_error_dialog_suppressed());
        show_fatal_error_dialog("LovelyShell 启动失败", "测试错误（环境变量已抑制弹窗）");

        match prev {
            // SAFETY: Restoring previous process environment state under `ENV_LOCK`.
            Some(v) => unsafe { std::env::set_var(NO_ERROR_DIALOG_ENV, v) },
            // SAFETY: Restoring previous process environment state under `ENV_LOCK`.
            None => unsafe { std::env::remove_var(NO_ERROR_DIALOG_ENV) },
        }
    }
}
