//! Windows Explorer right-click context menu registration (`HKCU\Software\Classes`),
//! flicker-free UAC self-elevation (`ShellExecuteW(..., "runas")`), and Windows 11 App Execution
//! Aliases Settings launcher.

use std::path::{Path, PathBuf};

use crate::error::{Result, WinError};
use crate::shell_open::open_url_or_path;

/// Registry subkey name for the standard Explorer context menu item.
pub const CONTEXT_MENU_KEY_NORMAL: &str = "LovelyShell";

/// Registry subkey name for the elevated (Administrator) Explorer context menu item.
pub const CONTEXT_MENU_KEY_ADMIN: &str = "LovelyShellAdmin";

/// Simplified Chinese menu label for opening a directory in LovelyShell.
pub const CONTEXT_MENU_LABEL_NORMAL: &str = "在 LovelyShell 中打开";

/// Simplified Chinese menu label for opening a directory as Administrator in LovelyShell.
pub const CONTEXT_MENU_LABEL_ADMIN: &str = "以管理员身份在 LovelyShell 中打开";

/// Verified Windows 11 Build 26300 `ms-settings:` URI for `应用 -> 高级应用设置`
/// (`SettingsPageAdvancedApps`), which hosts the App Execution Aliases (`应用执行别名`) toggle.
pub const WINDOWS_APP_EXECUTION_ALIASES_URI: &str = "ms-settings:advanced-apps";

const DEFAULT_CLASSES_SUBKEY: &str = r"Software\Classes";

const CONTEXT_MENU_SCOPES: &[(&str, &str)] = &[
    (r"Directory\Background\shell", "\"%V\""),
    (r"Directory\shell", "\"%1\""),
    (r"Drive\shell", "\"%1\""),
];

/// Strip Windows verbatim path prefixes (`\\?\UNC\` or `\\?\`).
fn strip_verbatim_prefix(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.to_string()
    }
}

/// Sanitize a directory path argument passed from Windows Explorer (`%V` / `%1`) or CLI `--cwd`.
///
/// Handles the classic Windows Explorer root-drive quoting pitfall where `"C:\"` has its closing
/// quote escaped by the trailing backslash and arrives in `std::env::args()` as `C:"` (or
/// `E:\中文 目录\"`), restoring clean `C:\` / `E:\中文 目录` paths.
pub fn sanitize_explorer_dir_arg(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let unquoted = trimmed.trim_matches('"').trim();
    let cleaned = strip_verbatim_prefix(unquoted);

    // Bare drive letter (`C:` -> `C:\`) after stripping swallowed quote.
    let bytes = cleaned.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return PathBuf::from(format!("{cleaned}\\"));
    }

    // Preserve root drive (`C:\`), strip redundant trailing backslashes on regular directories.
    if bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return PathBuf::from(format!("{}:\\", cleaned.chars().next().unwrap()));
    }

    // Preserve UNC prefix while trimming redundant trailing slashes (`\\server\share\` -> `\\server\share`).
    let without_trailing = cleaned.trim_end_matches(['\\', '/']);
    let wt_bytes = without_trailing.as_bytes();
    if wt_bytes.len() == 2 && wt_bytes[0].is_ascii_alphabetic() && wt_bytes[1] == b':' {
        return PathBuf::from(format!("{without_trailing}\\"));
    }
    if without_trailing.is_empty() {
        return PathBuf::from(cleaned);
    }
    PathBuf::from(without_trailing)
}

/// Format `--cwd "..."` command-line parameters for `ShellExecuteW`, escaping any trailing
/// backslashes so MSVC CRT argument parsing never lets `\"` swallow the closing quote.
pub fn build_elevated_cwd_args(cwd: Option<&Path>) -> String {
    let Some(dir) = cwd else {
        return String::new();
    };
    let clean = sanitize_explorer_dir_arg(&dir.to_string_lossy());
    let s = clean.to_string_lossy();
    let escaped = quote_windows_arg(&s);
    format!("--cwd {escaped}")
}

fn quote_windows_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    // Double any trailing backslashes immediately preceding the closing quote.
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Open Windows 11 Settings (`应用 -> 高级应用设置`) where App Execution Aliases (`应用执行别名`)
/// can be toggled cleanly.
pub fn open_windows_app_execution_aliases_settings() -> Result<()> {
    open_url_or_path(WINDOWS_APP_EXECUTION_ALIASES_URI)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW,
        RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::*;

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn reg_read_string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
        let subkey_w = to_wide(subkey);
        let name_w = to_wide(name);
        let name_ptr = if name.is_empty() {
            std::ptr::null()
        } else {
            name_w.as_ptr()
        };
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Valid NUL-terminated UTF-16 subkey.
        if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) }
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut ty: u32 = 0;
        let mut bytes: u32 = 0;
        // SAFETY: Queries required byte size of `REG_SZ`.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                std::ptr::null_mut(),
                &mut ty,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS || ty != REG_SZ || bytes == 0 || bytes > 65_536 {
            // SAFETY: Close opened key handle.
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2) + 1];
        let mut out_bytes = (buf.len() * 2) as u32;
        // SAFETY: Reads UTF-16 string payload into aligned buffer.
        let status2 = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                std::ptr::null_mut(),
                &mut ty,
                buf.as_mut_ptr().cast::<u8>(),
                &mut out_bytes,
            )
        };
        // SAFETY: Close opened key handle.
        unsafe { RegCloseKey(hkey) };
        if status2 != ERROR_SUCCESS {
            return None;
        }
        let u16_len = (out_bytes as usize / 2).min(buf.len());
        let trimmed_len = buf[..u16_len]
            .iter()
            .position(|&u| u == 0)
            .unwrap_or(u16_len);
        Some(String::from_utf16_lossy(&buf[..trimmed_len]))
    }

    fn reg_write_string(root: HKEY, subkey: &str, name: &str, value: &str) -> Result<()> {
        let subkey_w = to_wide(subkey);
        let name_w = to_wide(name);
        let value_w = to_wide(value);
        let name_ptr = if name.is_empty() {
            std::ptr::null()
        } else {
            name_w.as_ptr()
        };
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Creates or opens HKCU subkey with write permission.
        let status = unsafe {
            RegCreateKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(WinError::DefaultTerminal(format!(
                "写入右键菜单注册表失败 ({status})"
            )));
        }
        // SAFETY: Writes NUL-terminated UTF-16 `REG_SZ` value.
        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                name_ptr,
                0,
                REG_SZ,
                value_w.as_ptr().cast::<u8>(),
                (value_w.len() * 2) as u32,
            )
        };
        // SAFETY: Always close opened key.
        unsafe { RegCloseKey(hkey) };
        if set_status != ERROR_SUCCESS {
            return Err(WinError::DefaultTerminal(format!(
                "保存右键菜单项失败 ({set_status})"
            )));
        }
        Ok(())
    }

    fn reg_delete_tree(root: HKEY, subkey: &str) {
        let subkey_w = to_wide(subkey);
        // SAFETY: Deletes HKCU subkey tree if present; missing keys are safely ignored.
        unsafe {
            let _ = RegDeleteTreeW(root, subkey_w.as_ptr());
        }
    }

    /// Check whether both normal and admin Explorer context menu entries are registered under
    /// `HKCU\{base_subkey}` (use [`is_context_menu_registered`] for production).
    pub fn is_context_menu_registered_under(base_subkey: &str) -> bool {
        let base = base_subkey.trim_matches('\\');
        CONTEXT_MENU_SCOPES.iter().all(|(scope, _)| {
            let normal_cmd = format!(r"{base}\{scope}\{CONTEXT_MENU_KEY_NORMAL}\command");
            let admin_cmd = format!(r"{base}\{scope}\{CONTEXT_MENU_KEY_ADMIN}\command");
            let has_normal = reg_read_string(HKEY_CURRENT_USER, &normal_cmd, "")
                .is_some_and(|v| !v.trim().is_empty());
            let has_admin = reg_read_string(HKEY_CURRENT_USER, &admin_cmd, "")
                .is_some_and(|v| !v.trim().is_empty());
            has_normal && has_admin
        })
    }

    /// Register both normal and Administrator Explorer context menu entries under
    /// `HKCU\{base_subkey}` (pure user-level, takes effect immediately without restarting Explorer).
    pub fn register_context_menu_under(base_subkey: &str, exe_path: &Path) -> Result<()> {
        let normalized_str = strip_verbatim_prefix(&exe_path.to_string_lossy());
        let normalized = PathBuf::from(&normalized_str);
        if !normalized.is_file() {
            return Err(WinError::DefaultTerminal("程序路径无效".into()));
        }

        let base = base_subkey.trim_matches('\\');
        let icon_val = format!("\"{normalized_str}\",0");

        for &(scope, arg_placeholder) in CONTEXT_MENU_SCOPES {
            let normal_root = format!(r"{base}\{scope}\{CONTEXT_MENU_KEY_NORMAL}");
            let normal_cmd = format!(r"{normal_root}\command");
            reg_write_string(
                HKEY_CURRENT_USER,
                &normal_root,
                "",
                CONTEXT_MENU_LABEL_NORMAL,
            )?;
            reg_write_string(HKEY_CURRENT_USER, &normal_root, "Icon", &icon_val)?;
            reg_write_string(
                HKEY_CURRENT_USER,
                &normal_cmd,
                "",
                &format!("\"{normalized_str}\" --cwd {arg_placeholder}"),
            )?;

            let admin_root = format!(r"{base}\{scope}\{CONTEXT_MENU_KEY_ADMIN}");
            let admin_cmd = format!(r"{admin_root}\command");
            reg_write_string(
                HKEY_CURRENT_USER,
                &admin_root,
                "",
                CONTEXT_MENU_LABEL_ADMIN,
            )?;
            reg_write_string(HKEY_CURRENT_USER, &admin_root, "Icon", &icon_val)?;
            reg_write_string(HKEY_CURRENT_USER, &admin_root, "HasLUAShield", "")?;
            reg_write_string(
                HKEY_CURRENT_USER,
                &admin_cmd,
                "",
                &format!("\"{normalized_str}\" --elevate --cwd {arg_placeholder}"),
            )?;
        }

        Ok(())
    }

    /// Remove LovelyShell's Explorer context menu entries under `HKCU\{base_subkey}`.
    pub fn unregister_context_menu_under(base_subkey: &str) -> Result<()> {
        let base = base_subkey.trim_matches('\\');
        for &(scope, _) in CONTEXT_MENU_SCOPES {
            reg_delete_tree(
                HKEY_CURRENT_USER,
                &format!(r"{base}\{scope}\{CONTEXT_MENU_KEY_NORMAL}"),
            );
            reg_delete_tree(
                HKEY_CURRENT_USER,
                &format!(r"{base}\{scope}\{CONTEXT_MENU_KEY_ADMIN}"),
            );
        }
        Ok(())
    }

    /// Returns `true` when LovelyShell's Explorer context menu entries are registered under HKCU.
    pub fn is_context_menu_registered() -> bool {
        is_context_menu_registered_under(DEFAULT_CLASSES_SUBKEY)
    }

    /// Register LovelyShell's Explorer right-click menu entries (`Directory\Background`,
    /// `Directory`, `Drive`) under `HKCU\Software\Classes` (zero elevation, zero Explorer restart).
    pub fn register_context_menu(exe_path: &Path) -> Result<()> {
        register_context_menu_under(DEFAULT_CLASSES_SUBKEY, exe_path)
    }

    /// Cleanly remove all LovelyShell Explorer right-click menu entries under `HKCU\Software\Classes`.
    pub fn unregister_context_menu() -> Result<()> {
        unregister_context_menu_under(DEFAULT_CLASSES_SUBKEY)
    }

    /// Launch the current executable with UAC elevation (`ShellExecuteW(..., "runas")`) and an
    /// optional working directory, with zero PowerShell console flash.
    pub fn launch_elevated_self(cwd: Option<&Path>) -> Result<()> {
        let exe_path = std::env::current_exe()
            .map_err(|e| WinError::DefaultTerminal(format!("无法定位程序路径: {e}")))?;
        let exe_str = strip_verbatim_prefix(&exe_path.to_string_lossy());
        let verb_w = to_wide("runas");
        let exe_w = to_wide(&exe_str);
        let params = build_elevated_cwd_args(cwd);
        let params_w = (!params.is_empty()).then(|| to_wide(&params));
        let dir_w = cwd
            .map(|p| sanitize_explorer_dir_arg(&p.to_string_lossy()))
            .filter(|p| p.is_dir())
            .map(|p| to_wide(&p.to_string_lossy()));

        // SAFETY: Valid NUL-terminated UTF-16 parameters to Win32 `ShellExecuteW`.
        let code = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb_w.as_ptr(),
                exe_w.as_ptr(),
                params_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                dir_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                SW_SHOWNORMAL,
            ) as isize
        };

        if code > 32 {
            Ok(())
        } else if code == 5 {
            Err(WinError::DefaultTerminal("已取消管理员授权".into()))
        } else {
            Err(WinError::DefaultTerminal(format!(
                "启动管理员实例失败 ({code})"
            )))
        }
    }

    #[cfg(test)]
    pub(crate) fn read_reg_value_for_test(subkey: &str, name: &str) -> Option<String> {
        reg_read_string(HKEY_CURRENT_USER, subkey, name)
    }

    #[cfg(test)]
    pub(crate) fn delete_reg_tree_for_test(subkey: &str) {
        reg_delete_tree(HKEY_CURRENT_USER, subkey);
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn is_context_menu_registered_under(_base_subkey: &str) -> bool {
        false
    }

    pub fn register_context_menu_under(_base_subkey: &str, _exe_path: &Path) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn unregister_context_menu_under(_base_subkey: &str) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn is_context_menu_registered() -> bool {
        false
    }

    pub fn register_context_menu(_exe_path: &Path) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn unregister_context_menu() -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn launch_elevated_self(_cwd: Option<&Path>) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }
}

pub use imp::{
    is_context_menu_registered, is_context_menu_registered_under, launch_elevated_self,
    register_context_menu, register_context_menu_under, unregister_context_menu,
    unregister_context_menu_under,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_explorer_dir_arg_handles_root_quotes_chinese_and_verbatim_paths() {
        assert_eq!(sanitize_explorer_dir_arg(r#"C:""#), PathBuf::from(r"C:\"));
        assert_eq!(sanitize_explorer_dir_arg(r"C:\"), PathBuf::from(r"C:\"));
        assert_eq!(sanitize_explorer_dir_arg(r#""C:\""#), PathBuf::from(r"C:\"));
        assert_eq!(
            sanitize_explorer_dir_arg(r#"E:\中文 目录\""#),
            PathBuf::from(r"E:\中文 目录")
        );
        assert_eq!(
            sanitize_explorer_dir_arg(r"E:\LovelyShell"),
            PathBuf::from(r"E:\LovelyShell")
        );
        assert_eq!(
            sanitize_explorer_dir_arg(r"\\?\E:\LovelyShell\src\"),
            PathBuf::from(r"E:\LovelyShell\src")
        );
        assert_eq!(
            sanitize_explorer_dir_arg(r"\\?\UNC\server\share\dir\"),
            PathBuf::from(r"\\server\share\dir")
        );

        assert_eq!(build_elevated_cwd_args(None), "");
        assert_eq!(
            build_elevated_cwd_args(Some(Path::new(r"C:\"))),
            r#"--cwd "C:\\""#
        );
        assert_eq!(
            build_elevated_cwd_args(Some(Path::new(r"E:\中文 目录"))),
            r#"--cwd "E:\中文 目录""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn context_menu_register_query_and_unregister_under_isolated_test_key() {
        let test_base = format!(
            r"Software\LovelyShell_TestContextMenu_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );

        struct RegCleanup(String);
        impl Drop for RegCleanup {
            fn drop(&mut self) {
                imp::delete_reg_tree_for_test(&self.0);
            }
        }
        let _cleanup = RegCleanup(test_base.clone());

        let tmp_dir = std::env::temp_dir().join(format!(
            "lovelyshell_ctxmenu_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let dummy_exe = tmp_dir.join("lovelyshell.exe");
        std::fs::write(&dummy_exe, b"exe").unwrap();

        assert!(!is_context_menu_registered_under(&test_base));
        register_context_menu_under(&test_base, &dummy_exe).expect("register under test key");
        assert!(is_context_menu_registered_under(&test_base));

        let exe_s = strip_verbatim_prefix(&dummy_exe.to_string_lossy());
        let bg_normal = format!(r"{test_base}\Directory\Background\shell\{CONTEXT_MENU_KEY_NORMAL}");
        assert_eq!(
            imp::read_reg_value_for_test(&bg_normal, "").as_deref(),
            Some(CONTEXT_MENU_LABEL_NORMAL)
        );
        assert_eq!(
            imp::read_reg_value_for_test(&bg_normal, "Icon").as_deref(),
            Some(format!("\"{exe_s}\",0").as_str())
        );
        assert_eq!(
            imp::read_reg_value_for_test(&format!(r"{bg_normal}\command"), "").as_deref(),
            Some(format!("\"{exe_s}\" --cwd \"%V\"").as_str())
        );

        let dir_admin = format!(r"{test_base}\Directory\shell\{CONTEXT_MENU_KEY_ADMIN}");
        assert_eq!(
            imp::read_reg_value_for_test(&dir_admin, "").as_deref(),
            Some(CONTEXT_MENU_LABEL_ADMIN)
        );
        assert_eq!(
            imp::read_reg_value_for_test(&dir_admin, "HasLUAShield").as_deref(),
            Some("")
        );
        assert_eq!(
            imp::read_reg_value_for_test(&format!(r"{dir_admin}\command"), "").as_deref(),
            Some(format!("\"{exe_s}\" --elevate --cwd \"%1\"").as_str())
        );

        let drive_admin = format!(r"{test_base}\Drive\shell\{CONTEXT_MENU_KEY_ADMIN}\command");
        assert_eq!(
            imp::read_reg_value_for_test(&drive_admin, "").as_deref(),
            Some(format!("\"{exe_s}\" --elevate --cwd \"%1\"").as_str())
        );

        unregister_context_menu_under(&test_base).expect("unregister under test key");
        assert!(!is_context_menu_registered_under(&test_base));
        assert!(imp::read_reg_value_for_test(&bg_normal, "").is_none());
        assert!(imp::read_reg_value_for_test(&dir_admin, "").is_none());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
