//! Windows 11 `Win + X` (`Group3`) Terminal shortcut replacement and clean restoration.
//!
//! - Creates properly signed `.lnk` shortcuts (`02 - LovelyShell.lnk` and
//!   `01 - LovelyShell (管理员).lnk` with `SLDF_RUNAS_USER = 0x2000`) using pure Win32 COM
//!   (`IShellLinkW`, `IShellLinkDataList`, `IPropertyStore`, `IPersistFile`) and `shlwapi!HashData`
//!   (`PKEY_WinX_Hash` = `{FB8D2D7B-90D1-4E34-BF60-6EAC09922BBF}, 2`).
//! - Updates `Group3\desktop.ini` (UTF-16LE BOM + `Hidden|System`) so Windows Explorer displays
//!   clean localized names (`LovelyShell` and `LovelyShell (管理员)`) without `01 - ` / `02 - ` prefixes.
//! - Backs up original terminal shortcuts and `desktop.ini` before replacing, never overwriting an
//!   existing backup, and falls back to `C:\Users\Default\...\WinX\Group3` if a backup is missing.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, WinError};

/// Standard-privilege Win+X shortcut filename (placed in `Group3` slot `02`).
pub const WINX_NORMAL_LNK: &str = "02 - LovelyShell.lnk";

/// Elevated (Administrator) Win+X shortcut filename (placed in `Group3` slot `01`).
pub const WINX_ADMIN_LNK: &str = "01 - LovelyShell (管理员).lnk";

/// Clean display label for the standard Win+X entry (`desktop.ini` `[LocalizedFileNames]`).
pub const WINX_NORMAL_LABEL: &str = "LovelyShell";

/// Clean display label for the elevated Win+X entry (`desktop.ini` `[LocalizedFileNames]`).
pub const WINX_ADMIN_LABEL: &str = "LovelyShell (管理员)";

/// Exact WinX hash salt verified in Windows 11 `twinui.pcshell.dll` (note double space).
pub const WINX_HASH_SALT: &str = "do not prehash links.  this should only be done by the user.";

const WINX_BACKUP_MANIFEST: &str = "manifest.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct WinXBackupManifest {
    backed_up_lnks: Vec<String>,
    had_desktop_ini: bool,
}

/// Strip Windows verbatim path prefixes (`\\?\UNC\` or `\\?\`) for clean `.lnk` targets and hashing.
pub fn normalize_shortcut_target_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

/// Returns `true` if `file_name` occupies the `01*` or `02*` terminal/PowerShell/CMD slots in `WinX\Group3`.
pub fn is_winx_terminal_slot_lnk(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    if !lower.ends_with(".lnk") {
        return false;
    }
    let bytes = lower.as_bytes();
    if bytes.len() < 4 {
        return false;
    }
    (bytes[0] == b'0' && (bytes[1] == b'1' || bytes[1] == b'2'))
        && matches!(bytes[2], b' ' | b'-' | b'a' | b'b')
}

fn is_lovelyshell_winx_lnk(file_name: &str) -> bool {
    file_name.eq_ignore_ascii_case(WINX_NORMAL_LNK)
        || file_name.eq_ignore_ascii_case(WINX_ADMIN_LNK)
}

/// Decode a `desktop.ini` payload supporting UTF-16LE BOM, UTF-8 BOM, and plain ASCII/UTF-8.
pub fn decode_desktop_ini_bytes(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let u16s: Vec<u16> = chunks.iter().map(|&c| u16::from_le_bytes(c)).collect();
        String::from_utf16_lossy(&u16s)
    } else if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Encode `desktop.ini` content as UTF-16LE with BOM (`0xFF, 0xFE`) and CRLF line endings so
/// Windows Shell reliably decodes Chinese display labels regardless of system ANSI codepage.
pub fn encode_desktop_ini_utf16le(text: &str) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut out = Vec::with_capacity(2 + normalized.len() * 2);
    out.push(0xFF);
    out.push(0xFE);
    for unit in normalized.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Rewrite `[LocalizedFileNames]` inside `desktop.ini`, removing old `01*`/`02*` terminal entries
/// and inserting clean `LovelyShell` / `LovelyShell (管理员)` mappings while preserving all other items.
pub fn build_updated_desktop_ini(existing: Option<&str>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_localized = false;
    let mut saw_localized = false;

    if let Some(src) = existing {
        for raw_line in src.lines() {
            let trimmed = raw_line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                if in_localized {
                    lines.push(format!("{WINX_ADMIN_LNK}={WINX_ADMIN_LABEL}"));
                    lines.push(format!("{WINX_NORMAL_LNK}={WINX_NORMAL_LABEL}"));
                }
                in_localized = trimmed.eq_ignore_ascii_case("[LocalizedFileNames]");
                if in_localized {
                    saw_localized = true;
                }
                lines.push(raw_line.trim_end_matches('\r').to_string());
                continue;
            }
            if in_localized
                && let Some((key, _)) = trimmed.split_once('=')
                && (is_winx_terminal_slot_lnk(key.trim()) || is_lovelyshell_winx_lnk(key.trim()))
            {
                continue;
            }
            lines.push(raw_line.trim_end_matches('\r').to_string());
        }
    }

    if in_localized {
        lines.push(format!("{WINX_ADMIN_LNK}={WINX_ADMIN_LABEL}"));
        lines.push(format!("{WINX_NORMAL_LNK}={WINX_NORMAL_LABEL}"));
    } else if !saw_localized {
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.is_empty()) {
            lines.push(String::new());
        }
        lines.push("[LocalizedFileNames]".into());
        lines.push(format!("{WINX_ADMIN_LNK}={WINX_ADMIN_LABEL}"));
        lines.push(format!("{WINX_NORMAL_LNK}={WINX_NORMAL_LABEL}"));
    }

    let mut joined = lines.join("\r\n");
    if !joined.ends_with("\r\n") {
        joined.push_str("\r\n");
    }
    joined
}

fn default_winx_group3_dir() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| WinError::DefaultTerminal("无法定位用户目录".into()))?;
    Ok(PathBuf::from(local)
        .join("Microsoft")
        .join("Windows")
        .join("WinX")
        .join("Group3"))
}

fn default_winx_backup_dir() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| WinError::DefaultTerminal("无法定位用户目录".into()))?;
    Ok(PathBuf::from(local).join("LovelyShell").join("winx_backup"))
}

fn system_default_winx_group3_dir() -> PathBuf {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    PathBuf::from(format!(
        r"{drive}\Users\Default\AppData\Local\Microsoft\Windows\WinX\Group3"
    ))
}

/// Returns `true` when `group3_dir` contains both LovelyShell Win+X shortcuts.
pub fn is_winx_menu_replaced_in(group3_dir: &Path) -> bool {
    group3_dir.join(WINX_NORMAL_LNK).is_file() && group3_dir.join(WINX_ADMIN_LNK).is_file()
}

/// Returns `true` when LovelyShell currently replaces the user's `Win + X` Terminal entries.
pub fn is_winx_menu_replaced() -> bool {
    default_winx_group3_dir()
        .map(|d| is_winx_menu_replaced_in(&d))
        .unwrap_or(false)
}

/// Generalize a target path using Windows Explorer's exact KnownFolder prefix rules before hashing.
pub fn generalize_winx_target_path(
    target_path: &str,
    program_files: Option<&str>,
    system32: Option<&str>,
    windows_dir: Option<&str>,
) -> String {
    const FOLDERID_PROGRAM_FILES: &str = "{905E63B6-C1BF-494E-B29C-65B732D3D21A}";
    const FOLDERID_SYSTEM: &str = "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}";
    const FOLDERID_WINDOWS: &str = "{F38BF404-1D43-42F2-9305-67DE0B28FC23}";

    let target_norm = target_path.replace('/', "\\");
    let rules = [
        (program_files, FOLDERID_PROGRAM_FILES),
        (system32, FOLDERID_SYSTEM),
        (windows_dir, FOLDERID_WINDOWS),
    ];

    for (prefix_opt, guid) in rules {
        let Some(prefix_raw) = prefix_opt else {
            continue;
        };
        let prefix = prefix_raw.trim_end_matches(['\\', '/']).replace('/', "\\");
        if prefix.is_empty() {
            continue;
        }
        if target_norm.len() >= prefix.len()
            && target_norm[..prefix.len()].eq_ignore_ascii_case(&prefix)
        {
            let rest = &target_norm[prefix.len()..];
            if rest.is_empty() || rest.starts_with('\\') {
                return format!("{guid}{rest}");
            }
        }
    }

    target_norm
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{BOOL, HANDLE, INVALID_HANDLE_VALUE, S_FALSE, S_OK};
    use windows_sys::Win32::Globalization::{
        LCMAP_LOWERCASE, LCMapStringEx, LOCALE_NAME_INVARIANT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, GetFileAttributesW, SetFileAttributesW,
    };
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::HashData;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, PostMessageW,
    };
    use windows_sys::core::{GUID, HRESULT};

    use super::*;

    const RPC_E_CHANGED_MODE: HRESULT = 0x8001_0106u32 as HRESULT;
    const SLDF_RUNAS_USER: u32 = 0x0000_2000;
    const VT_UI4: u16 = 19;
    const WM_EXIT_EXPLORER: u32 = 0x05B4; // WM_USER + 436 (graceful Shell_TrayWnd shutdown)

    const CLSID_SHELL_LINK: GUID = GUID {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    const IID_ISHELL_LINK_W: GUID = GUID {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    const IID_ISHELL_LINK_DATA_LIST: GUID = GUID {
        data1: 0x45E2_B4AE,
        data2: 0xB1C3,
        data3: 0x11D0,
        data4: [0xB9, 0x2F, 0x00, 0xA0, 0xC9, 0x03, 0x12, 0xE1],
    };

    const IID_IPERSIST_FILE: GUID = GUID {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    const IID_IPROPERTY_STORE: GUID = GUID {
        data1: 0x886D_8EEB,
        data2: 0x8CF2,
        data3: 0x4446,
        data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };

    /// `PKEY_WinX_Hash` = `{FB8D2D7B-90D1-4E34-BF60-6EAC09922BBF}, pid = 2`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PropertyKey {
        fmtid: GUID,
        pid: u32,
    }

    const PKEY_WINX_HASH: PropertyKey = PropertyKey {
        fmtid: GUID {
            data1: 0xFB8D_2D7B,
            data2: 0x90D1,
            data3: 0x4E34,
            data4: [0xBF, 0x60, 0x6E, 0xAC, 0x09, 0x92, 0x2B, 0xBF],
        },
        pid: 2,
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PropVariantUi4 {
        vt: u16,
        reserved1: u16,
        reserved2: u16,
        reserved3: u16,
        ul_val: u32,
        pad: [u32; 3],
    }

    impl PropVariantUi4 {
        fn new(val: u32) -> Self {
            Self {
                vt: VT_UI4,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                ul_val: val,
                pad: [0; 3],
            }
        }

        #[cfg(test)]
        fn empty() -> Self {
            Self {
                vt: 0,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                ul_val: 0,
                pad: [0; 3],
            }
        }
    }

    #[repr(C)]
    struct IShellLinkWVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_path: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> HRESULT,
        get_id_list: *const c_void,
        set_id_list: *const c_void,
        get_description: *const c_void,
        set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
        get_working_directory: *const c_void,
        set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
        get_arguments: *const c_void,
        set_arguments: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
        get_hotkey: *const c_void,
        set_hotkey: *const c_void,
        get_show_cmd: *const c_void,
        set_show_cmd: *const c_void,
        get_icon_location: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut i32) -> HRESULT,
        set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT,
        set_relative_path: *const c_void,
        resolve: *const c_void,
        set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
    }

    #[repr(C)]
    struct IShellLinkDataListVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        add_data_block: *const c_void,
        copy_data_block: *const c_void,
        remove_data_block: *const c_void,
        get_flags: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
        set_flags: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_class_id: *const c_void,
        is_dirty: *const c_void,
        load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HRESULT,
        save: unsafe extern "system" fn(*mut c_void, *const u16, BOOL) -> HRESULT,
        save_completed: *const c_void,
        get_cur_file: *const c_void,
    }

    #[repr(C)]
    struct IPropertyStoreVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_count: *const c_void,
        get_at: *const c_void,
        get_value:
            unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariantUi4) -> HRESULT,
        set_value:
            unsafe extern "system" fn(*mut c_void, *const PropertyKey, *const PropVariantUi4) -> HRESULT,
        commit: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init_sta() -> Result<Self> {
            // SAFETY: Standard per-thread COM STA initialization.
            let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
            if hr == S_OK || hr == S_FALSE {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(WinError::DefaultTerminal(format!(
                    "初始化 COM 失败 (0x{:08X})",
                    hr as u32
                )))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Paired with `CoInitializeEx` returning `S_OK`/`S_FALSE`.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComPtr(*mut c_void);

    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Every COM interface pointer starts with IUnknown vtable (`Release` at slot 2).
                unsafe {
                    let vtbl = *(self.0.cast::<*const IShellLinkWVtbl>());
                    ((*vtbl).release)(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn to_wide_path(p: &Path) -> Vec<u16> {
        to_wide(&p.to_string_lossy())
    }

    fn clear_hidden_system_attrs(path: &Path) {
        if path.exists() {
            let w = to_wide_path(path);
            // SAFETY: Clears ReadOnly/Hidden/System before overwriting `desktop.ini`.
            unsafe {
                let _ = SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL);
            }
        }
    }

    fn set_desktop_ini_attrs(path: &Path) {
        let w = to_wide_path(path);
        // SAFETY: Marks `desktop.ini` as Hidden + System + Archive (Windows Shell rule).
        unsafe {
            let _ = SetFileAttributesW(
                w.as_ptr(),
                FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_ARCHIVE,
            );
        }
    }

    fn ensure_folder_readonly_attr(dir: &Path) {
        let w = to_wide_path(dir);
        // SAFETY: Sets `FILE_ATTRIBUTE_READONLY` on folder so Explorer evaluates `desktop.ini`.
        unsafe {
            let cur = GetFileAttributesW(w.as_ptr());
            if cur != u32::MAX && (cur & FILE_ATTRIBUTE_READONLY) == 0 {
                let _ = SetFileAttributesW(w.as_ptr(), cur | FILE_ATTRIBUTE_READONLY);
            }
        }
    }

    fn lowercase_invariant_utf16(input: &str) -> Result<Vec<u16>> {
        let src: Vec<u16> = input.encode_utf16().collect();
        if src.is_empty() {
            return Ok(Vec::new());
        }
        // SAFETY: Queries invariant lowercase buffer length matching Windows Explorer `twinui`.
        let needed = unsafe {
            LCMapStringEx(
                LOCALE_NAME_INVARIANT,
                LCMAP_LOWERCASE,
                src.as_ptr(),
                src.len() as i32,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
        if needed <= 0 {
            return Err(WinError::Io(std::io::Error::last_os_error()));
        }
        let mut dst = vec![0u16; needed as usize];
        // SAFETY: Writes lowercased UTF-16 code units into properly sized buffer.
        let written = unsafe {
            LCMapStringEx(
                LOCALE_NAME_INVARIANT,
                LCMAP_LOWERCASE,
                src.as_ptr(),
                src.len() as i32,
                dst.as_mut_ptr(),
                needed,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
        if written <= 0 {
            return Err(WinError::Io(std::io::Error::last_os_error()));
        }
        dst.truncate(written as usize);
        Ok(dst)
    }

    /// Compute the exact WinX `PKEY_WinX_Hash` (`shlwapi!HashData`) value for a target path and
    /// optional arguments using live system environment variables (`ProgramFiles`, `SystemRoot`).
    pub fn compute_winx_hash(target_path: &str, args: &str) -> Result<u32> {
        let pf = std::env::var("ProgramW6432")
            .ok()
            .or_else(|| std::env::var("ProgramFiles").ok());
        let sys_root = std::env::var("SystemRoot").ok();
        let sys32 = sys_root.as_deref().map(|r| format!(r"{r}\System32"));
        compute_winx_hash_with_env(
            target_path,
            args,
            pf.as_deref(),
            sys32.as_deref(),
            sys_root.as_deref(),
        )
    }

    /// Deterministic WinX hash computation with explicit KnownFolder roots (used by unit tests).
    pub fn compute_winx_hash_with_env(
        target_path: &str,
        args: &str,
        program_files: Option<&str>,
        system32: Option<&str>,
        windows_dir: Option<&str>,
    ) -> Result<u32> {
        let generalized =
            generalize_winx_target_path(target_path, program_files, system32, windows_dir);
        let mut blob = String::with_capacity(generalized.len() + args.len() + WINX_HASH_SALT.len());
        blob.push_str(&generalized);
        blob.push_str(args);
        blob.push_str(WINX_HASH_SALT);

        let lower_u16 = lowercase_invariant_utf16(&blob)?;
        let bytes: Vec<u8> = lower_u16.iter().flat_map(|u| u.to_le_bytes()).collect();
        let mut hash_bytes = [0u8; 4];
        // SAFETY: Valid input byte slice and 4-byte output buffer for `shlwapi!HashData`.
        let hr = unsafe {
            HashData(
                bytes.as_ptr(),
                bytes.len() as u32,
                hash_bytes.as_mut_ptr(),
                hash_bytes.len() as u32,
            )
        };
        if hr < 0 {
            return Err(WinError::DefaultTerminal(format!(
                "计算 Win+X 哈希失败 (0x{:08X})",
                hr as u32
            )));
        }
        Ok(u32::from_le_bytes(hash_bytes))
    }

    fn create_signed_winx_lnk(
        lnk_path: &Path,
        target_exe: &Path,
        description: &str,
        run_as_admin: bool,
    ) -> Result<u32> {
        let _com = ComGuard::init_sta()?;

        let mut link_raw: *mut c_void = std::ptr::null_mut();
        // SAFETY: Create standard Windows ShellLink COM object.
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_SHELL_LINK,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ISHELL_LINK_W,
                &mut link_raw,
            )
        };
        if hr < 0 || link_raw.is_null() {
            return Err(WinError::DefaultTerminal(format!(
                "创建快捷方式组件失败 (0x{:08X})",
                hr as u32
            )));
        }
        let link = ComPtr(link_raw);

        // Canonicalize target path (expanding any 8.3 short names like `WOYOUY~1` and stripping
        // `\\?\`) so `IShellLinkW::SetPath`, `IShellItem2::GetString(PKEY_Link_TargetParsingPath)`,
        // and `PKEY_WinX_Hash` agree on the exact canonical Win32 path.
        let canonical_exe = fs::canonicalize(target_exe)
            .map(|p| normalize_shortcut_target_path(&p))
            .unwrap_or_else(|_| normalize_shortcut_target_path(target_exe));
        let target_str = canonical_exe.to_string_lossy();
        let target_w = to_wide(&target_str);
        let desc_w = to_wide(description);
        let empty_w = to_wide("");
        let work_dir_w = canonical_exe.parent().map(to_wide_path);

        // SAFETY: Valid `IShellLinkW` pointer and NUL-terminated UTF-16 strings.
        unsafe {
            let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
            let hr_path = ((*vtbl).set_path)(link.0, target_w.as_ptr());
            if hr_path < 0 {
                return Err(WinError::DefaultTerminal(format!(
                    "设置快捷方式目标失败 (0x{:08X})",
                    hr_path as u32
                )));
            }
            let _ = ((*vtbl).set_arguments)(link.0, empty_w.as_ptr());
            let _ = ((*vtbl).set_description)(link.0, desc_w.as_ptr());
            if let Some(ref wd) = work_dir_w {
                let _ = ((*vtbl).set_working_directory)(link.0, wd.as_ptr());
            }
            let _ = ((*vtbl).set_icon_location)(link.0, target_w.as_ptr(), 0);
        }

        // Read back the resolved target path from `IShellLinkW::GetPath` so the stamped
        // `PKEY_WinX_Hash` matches `twinui.pcshell.dll`'s verification input verbatim.
        let mut resolved_buf = [0u16; 1024];
        let hash_target = unsafe {
            let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
            if ((*vtbl).get_path)(
                link.0,
                resolved_buf.as_mut_ptr(),
                resolved_buf.len() as i32,
                std::ptr::null_mut(),
                0,
            ) >= 0
            {
                let len = resolved_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(resolved_buf.len());
                let s = String::from_utf16_lossy(&resolved_buf[..len]);
                if !s.is_empty() {
                    s
                } else {
                    target_str.into_owned()
                }
            } else {
                target_str.into_owned()
            }
        };

        // Set `SLDF_RUNAS_USER` (`0x2000`) via `IShellLinkDataList` for the Administrator entry.
        if run_as_admin {
            let mut dl_raw: *mut c_void = std::ptr::null_mut();
            let hr_qi = unsafe {
                let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
                ((*vtbl).query_interface)(link.0, &IID_ISHELL_LINK_DATA_LIST, &mut dl_raw)
            };
            if hr_qi < 0 || dl_raw.is_null() {
                return Err(WinError::DefaultTerminal(format!(
                    "设置管理员权限标志失败 (0x{:08X})",
                    hr_qi as u32
                )));
            }
            let dl = ComPtr(dl_raw);
            let mut flags: u32 = 0;
            unsafe {
                let vtbl = *(dl.0.cast::<*const IShellLinkDataListVtbl>());
                let hr_get = ((*vtbl).get_flags)(dl.0, &mut flags);
                if hr_get < 0 {
                    return Err(WinError::DefaultTerminal(format!(
                        "读取快捷方式标志失败 (0x{:08X})",
                        hr_get as u32
                    )));
                }
                let hr_set = ((*vtbl).set_flags)(dl.0, flags | SLDF_RUNAS_USER);
                if hr_set < 0 {
                    return Err(WinError::DefaultTerminal(format!(
                        "写入管理员标志失败 (0x{:08X})",
                        hr_set as u32
                    )));
                }
            }
        }

        // Stamp `PKEY_WinX_Hash` onto the shortcut's `IPropertyStore`.
        let hash = compute_winx_hash(&hash_target, "")?;
        let mut ps_raw: *mut c_void = std::ptr::null_mut();
        let hr_ps = unsafe {
            let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
            ((*vtbl).query_interface)(link.0, &IID_IPROPERTY_STORE, &mut ps_raw)
        };
        if hr_ps < 0 || ps_raw.is_null() {
            return Err(WinError::DefaultTerminal(format!(
                "获取快捷方式属性存储失败 (0x{:08X})",
                hr_ps as u32
            )));
        }
        let ps = ComPtr(ps_raw);
        let pv = PropVariantUi4::new(hash);
        unsafe {
            let vtbl = *(ps.0.cast::<*const IPropertyStoreVtbl>());
            let hr_sv = ((*vtbl).set_value)(ps.0, &PKEY_WINX_HASH, &pv);
            if hr_sv < 0 {
                return Err(WinError::DefaultTerminal(format!(
                    "写入 Win+X 哈希失败 (0x{:08X})",
                    hr_sv as u32
                )));
            }
            let hr_cm = ((*vtbl).commit)(ps.0);
            if hr_cm < 0 {
                return Err(WinError::DefaultTerminal(format!(
                    "提交 Win+X 属性失败 (0x{:08X})",
                    hr_cm as u32
                )));
            }
        }

        // Save `.lnk` via `IPersistFile::Save`.
        let mut pf_raw: *mut c_void = std::ptr::null_mut();
        let hr_pf = unsafe {
            let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
            ((*vtbl).query_interface)(link.0, &IID_IPERSIST_FILE, &mut pf_raw)
        };
        if hr_pf < 0 || pf_raw.is_null() {
            return Err(WinError::DefaultTerminal(format!(
                "保存快捷方式接口失败 (0x{:08X})",
                hr_pf as u32
            )));
        }
        let pf = ComPtr(pf_raw);
        let lnk_w = to_wide_path(lnk_path);
        let hr_save = unsafe {
            let vtbl = *(pf.0.cast::<*const IPersistFileVtbl>());
            ((*vtbl).save)(pf.0, lnk_w.as_ptr(), 1)
        };
        if hr_save < 0 {
            return Err(WinError::DefaultTerminal(format!(
                "写入快捷方式失败 (0x{:08X})",
                hr_save as u32
            )));
        }

        Ok(hash)
    }

    /// Gracefully restart `explorer.exe` so `twinui.pcshell.dll` reloads the updated `WinX` menu.
    pub fn restart_explorer_smoothly() {
        let tray_class = to_wide("Shell_TrayWnd");
        // SAFETY: Queries taskbar window handle owned by `explorer.exe`.
        let tray_hwnd = unsafe { FindWindowW(tray_class.as_ptr(), std::ptr::null()) };
        if !tray_hwnd.is_null() {
            let mut pid: u32 = 0;
            // SAFETY: Retrieves PID of the shell Explorer process.
            unsafe { GetWindowThreadProcessId(tray_hwnd, &mut pid) };
            let proc_guard = if pid != 0 {
                // SAFETY: Opens Explorer process strictly for wait/fallback terminate.
                let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
                if !h.is_null() && h != INVALID_HANDLE_VALUE {
                    Some(unsafe { OwnedHandle::from_raw_handle(h as RawHandle) })
                } else {
                    None
                }
            } else {
                None
            };

            // Ask Explorer to shut down cleanly via the shell exit message (`WM_USER + 436`).
            // SAFETY: Asynchronous `PostMessageW` to taskbar window.
            unsafe {
                let _ = PostMessageW(tray_hwnd, WM_EXIT_EXPLORER, 0, 0);
            }

            if let Some(proc) = proc_guard {
                use std::os::windows::io::AsRawHandle;
                let raw = proc.as_raw_handle() as HANDLE;
                // Wait up to 2.5s for clean shutdown before falling back to terminate.
                let wait = unsafe { WaitForSingleObject(raw, 2500) };
                if wait != 0 {
                    unsafe {
                        let _ = TerminateProcess(raw, 1);
                        let _ = WaitForSingleObject(raw, 1500);
                    }
                }
            } else {
                thread::sleep(Duration::from_millis(600));
            }
        }

        // Wait briefly to see whether Winlogon auto-restarted the shell; if not, launch `explorer.exe`.
        thread::sleep(Duration::from_millis(250));
        let still_gone = unsafe { FindWindowW(tray_class.as_ptr(), std::ptr::null()) }.is_null();
        if still_gone {
            let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            let explorer_exe = PathBuf::from(windir).join("explorer.exe");
            let _ = Command::new(explorer_exe).spawn();
        }

        // Wait briefly (up to 1.5s) for the taskbar to come back so the UI transition feels smooth.
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            if !unsafe { FindWindowW(tray_class.as_ptr(), std::ptr::null()) }.is_null() {
                break;
            }
            thread::sleep(Duration::from_millis(60));
        }
    }

    /// Replace `Win + X` `Group3` terminal shortcuts inside an explicit directory (testable without
    /// touching the user's real WinX folder or restarting Explorer).
    pub fn replace_winx_menu_in(
        exe_path: &Path,
        group3_dir: &Path,
        backup_dir: &Path,
        restart_explorer: bool,
    ) -> Result<()> {
        let normalized_exe = normalize_shortcut_target_path(exe_path);
        if !normalized_exe.is_file() {
            return Err(WinError::DefaultTerminal("程序路径无效".into()));
        }
        if !group3_dir.is_dir() {
            return Err(WinError::DefaultTerminal("未找到 Win+X 菜单目录".into()));
        }

        // Collect current `01*`/`02*` terminal shortcuts in `Group3`.
        let mut terminal_slot_lnks: Vec<String> = Vec::new();
        for entry in fs::read_dir(group3_dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_winx_terminal_slot_lnk(&name) && !is_lovelyshell_winx_lnk(&name) {
                terminal_slot_lnks.push(name);
            }
        }
        terminal_slot_lnks.sort();

        // Back up original shortcuts & `desktop.ini` ONLY on first replacement so repeated clicks
        // never clobber the user's original Windows defaults.
        let manifest_path = backup_dir.join(WINX_BACKUP_MANIFEST);
        if !manifest_path.is_file() {
            fs::create_dir_all(backup_dir)?;
            let mut backed_up_lnks = Vec::new();
            for name in &terminal_slot_lnks {
                let src = group3_dir.join(name);
                let dst = backup_dir.join(name);
                fs::copy(&src, &dst)?;
                backed_up_lnks.push(name.clone());
            }
            let desktop_ini_src = group3_dir.join("desktop.ini");
            let had_desktop_ini = desktop_ini_src.is_file();
            if had_desktop_ini {
                let raw_ini = fs::read(&desktop_ini_src)?;
                fs::write(backup_dir.join("desktop.ini"), raw_ini)?;
            }
            let manifest = WinXBackupManifest {
                backed_up_lnks,
                had_desktop_ini,
            };
            let json = serde_json::to_string_pretty(&manifest)
                .map_err(|e| WinError::DefaultTerminal(format!("序列化备份清单失败: {e}")))?;
            fs::write(&manifest_path, json)?;
        }

        // Create both signed LovelyShell shortcuts first; abort cleanly before removing old items if
        // shortcut generation fails.
        let normal_lnk = group3_dir.join(WINX_NORMAL_LNK);
        let admin_lnk = group3_dir.join(WINX_ADMIN_LNK);
        create_signed_winx_lnk(&normal_lnk, &normalized_exe, WINX_NORMAL_LABEL, false)?;
        create_signed_winx_lnk(&admin_lnk, &normalized_exe, WINX_ADMIN_LABEL, true)?;

        // Remove original `01*`/`02*` PowerShell/CMD/Terminal shortcuts so `twinui` stops injecting `wt.exe`.
        for name in &terminal_slot_lnks {
            let _ = fs::remove_file(group3_dir.join(name));
        }

        // Update `desktop.ini` (UTF-16LE BOM + Hidden/System) so Explorer displays clean titles
        // (`LovelyShell` & `LovelyShell (管理员)`) without `01 - ` / `02 - ` prefixes.
        let desktop_ini_path = group3_dir.join("desktop.ini");
        let existing_ini = fs::read(&desktop_ini_path)
            .ok()
            .map(|b| decode_desktop_ini_bytes(&b));
        let updated_ini = build_updated_desktop_ini(existing_ini.as_deref());
        let encoded_ini = encode_desktop_ini_utf16le(&updated_ini);
        clear_hidden_system_attrs(&desktop_ini_path);
        fs::write(&desktop_ini_path, encoded_ini)?;
        set_desktop_ini_attrs(&desktop_ini_path);
        ensure_folder_readonly_attr(group3_dir);

        if restart_explorer {
            restart_explorer_smoothly();
        }
        Ok(())
    }

    /// Restore `Win + X` `Group3` terminal shortcuts inside an explicit directory.
    pub fn restore_winx_menu_in(
        group3_dir: &Path,
        backup_dir: &Path,
        fallback_default_dir: Option<&Path>,
        restart_explorer: bool,
    ) -> Result<()> {
        if !group3_dir.is_dir() {
            return Err(WinError::DefaultTerminal("未找到 Win+X 菜单目录".into()));
        }

        let _ = fs::remove_file(group3_dir.join(WINX_NORMAL_LNK));
        let _ = fs::remove_file(group3_dir.join(WINX_ADMIN_LNK));

        let manifest_path = backup_dir.join(WINX_BACKUP_MANIFEST);
        let restored_from_backup = if let Ok(raw) = fs::read_to_string(&manifest_path)
            && let Ok(manifest) = serde_json::from_str::<WinXBackupManifest>(&raw)
        {
            for name in &manifest.backed_up_lnks {
                let src = backup_dir.join(name);
                if src.is_file() {
                    fs::copy(&src, group3_dir.join(name))?;
                }
            }
            let backup_ini = backup_dir.join("desktop.ini");
            let dst_ini = group3_dir.join("desktop.ini");
            if manifest.had_desktop_ini && backup_ini.is_file() {
                let raw_ini = fs::read(&backup_ini)?;
                clear_hidden_system_attrs(&dst_ini);
                fs::write(&dst_ini, raw_ini)?;
                set_desktop_ini_attrs(&dst_ini);
                ensure_folder_readonly_attr(group3_dir);
            }
            let _ = fs::remove_dir_all(backup_dir);
            true
        } else {
            false
        };

        // Fallback: if backup is missing, restore pristine default `01*`/`02*` + `desktop.ini`
        // from `C:\Users\Default\AppData\Local\Microsoft\Windows\WinX\Group3`.
        if !restored_from_backup && let Some(default_dir) = fallback_default_dir && default_dir.is_dir() {
            for entry in fs::read_dir(default_dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_winx_terminal_slot_lnk(&name) && !is_lovelyshell_winx_lnk(&name) {
                    let _ = fs::copy(entry.path(), group3_dir.join(&name));
                }
            }
            let default_ini = default_dir.join("desktop.ini");
            if default_ini.is_file() {
                let dst_ini = group3_dir.join("desktop.ini");
                let raw_ini = fs::read(&default_ini)?;
                clear_hidden_system_attrs(&dst_ini);
                fs::write(&dst_ini, raw_ini)?;
                set_desktop_ini_attrs(&dst_ini);
                ensure_folder_readonly_attr(group3_dir);
            }
        }

        if restart_explorer {
            restart_explorer_smoothly();
        }
        Ok(())
    }

    /// Replace the current user's `Win + X` Terminal entries with `LovelyShell` and
    /// `LovelyShell (管理员)` and smoothly restart `explorer.exe`.
    pub fn replace_winx_menu(exe_path: &Path) -> Result<()> {
        let group3 = default_winx_group3_dir()?;
        let backup = default_winx_backup_dir()?;
        replace_winx_menu_in(exe_path, &group3, &backup, true)
    }

    /// Restore the current user's original `Win + X` Terminal entries and smoothly restart `explorer.exe`.
    pub fn restore_winx_menu() -> Result<()> {
        let group3 = default_winx_group3_dir()?;
        let backup = default_winx_backup_dir()?;
        let default_dir = system_default_winx_group3_dir();
        restore_winx_menu_in(&group3, &backup, Some(&default_dir), true)
    }

    #[cfg(test)]
    pub(crate) mod test_support {
        use super::*;
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::SHCreateItemFromParsingName;

        const IID_ISHELL_ITEM: GUID = GUID {
            data1: 0x4382_6D1E,
            data2: 0xE718,
            data3: 0x42EE,
            data4: [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
        };

        #[repr(C)]
        struct IShellItemVtbl {
            query_interface: *const c_void,
            add_ref: *const c_void,
            release: unsafe extern "system" fn(*mut c_void) -> u32,
            bind_to_handler: *const c_void,
            get_parent: *const c_void,
            get_display_name:
                unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16) -> HRESULT,
            get_attributes: *const c_void,
            compare: *const c_void,
        }

        pub fn query_shell_normal_display_name(path: &Path) -> String {
            let _com = ComGuard::init_sta().expect("com init");
            let path_w = to_wide_path(path);
            let mut item_raw: *mut c_void = std::ptr::null_mut();
            let hr = unsafe {
                SHCreateItemFromParsingName(
                    path_w.as_ptr(),
                    std::ptr::null_mut(),
                    &IID_ISHELL_ITEM,
                    &mut item_raw,
                )
            };
            assert!(hr >= 0 && !item_raw.is_null(), "SHCreateItemFromParsingName failed");
            let item = ComPtr(item_raw);
            let mut name_ptr: *mut u16 = std::ptr::null_mut();
            let hr_dn = unsafe {
                let vtbl = *(item.0.cast::<*const IShellItemVtbl>());
                ((*vtbl).get_display_name)(item.0, 0, &mut name_ptr)
            };
            assert!(hr_dn >= 0 && !name_ptr.is_null(), "GetDisplayName failed");
            let mut len = 0usize;
            unsafe {
                while *name_ptr.add(len) != 0 {
                    len += 1;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(name_ptr, len));
                CoTaskMemFree(name_ptr.cast());
                s
            }
        }

        pub struct LnkInspection {
            pub target_path: String,
            pub icon_path: String,
            pub icon_index: i32,
            pub run_as_admin: bool,
            pub winx_hash: Option<u32>,
        }

        pub fn inspect_lnk(lnk_path: &Path) -> Result<LnkInspection> {
            let _com = ComGuard::init_sta()?;

            let mut link_raw: *mut c_void = std::ptr::null_mut();
            let hr = unsafe {
                CoCreateInstance(
                    &CLSID_SHELL_LINK,
                    std::ptr::null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ISHELL_LINK_W,
                    &mut link_raw,
                )
            };
            assert!(hr >= 0 && !link_raw.is_null());
            let link = ComPtr(link_raw);

            let mut pf_raw: *mut c_void = std::ptr::null_mut();
            let hr_pf = unsafe {
                let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
                ((*vtbl).query_interface)(link.0, &IID_IPERSIST_FILE, &mut pf_raw)
            };
            assert!(hr_pf >= 0 && !pf_raw.is_null());
            let pf = ComPtr(pf_raw);

            let lnk_w = to_wide_path(lnk_path);
            let hr_load = unsafe {
                let vtbl = *(pf.0.cast::<*const IPersistFileVtbl>());
                ((*vtbl).load)(pf.0, lnk_w.as_ptr(), 0)
            };
            assert!(hr_load >= 0, "IPersistFile::Load failed: 0x{:08X}", hr_load as u32);

            let mut path_buf = [0u16; 520];
            let mut icon_buf = [0u16; 520];
            let mut icon_index: i32 = -1;
            unsafe {
                let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
                let hr_gp = ((*vtbl).get_path)(
                    link.0,
                    path_buf.as_mut_ptr(),
                    path_buf.len() as i32,
                    std::ptr::null_mut(),
                    0,
                );
                assert!(hr_gp >= 0);
                let hr_gi = ((*vtbl).get_icon_location)(
                    link.0,
                    icon_buf.as_mut_ptr(),
                    icon_buf.len() as i32,
                    &mut icon_index,
                );
                assert!(hr_gi >= 0);
            }

            let wide_to_str = |buf: &[u16]| {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf16_lossy(&buf[..len])
            };

            let mut dl_raw: *mut c_void = std::ptr::null_mut();
            let hr_dl = unsafe {
                let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
                ((*vtbl).query_interface)(link.0, &IID_ISHELL_LINK_DATA_LIST, &mut dl_raw)
            };
            assert!(hr_dl >= 0 && !dl_raw.is_null());
            let dl = ComPtr(dl_raw);
            let mut flags: u32 = 0;
            unsafe {
                let vtbl = *(dl.0.cast::<*const IShellLinkDataListVtbl>());
                assert!(((*vtbl).get_flags)(dl.0, &mut flags) >= 0);
            }

            let mut ps_raw: *mut c_void = std::ptr::null_mut();
            let hr_ps = unsafe {
                let vtbl = *(link.0.cast::<*const IShellLinkWVtbl>());
                ((*vtbl).query_interface)(link.0, &IID_IPROPERTY_STORE, &mut ps_raw)
            };
            assert!(hr_ps >= 0 && !ps_raw.is_null());
            let ps = ComPtr(ps_raw);
            let mut pv = PropVariantUi4::empty();
            let hr_gv = unsafe {
                let vtbl = *(ps.0.cast::<*const IPropertyStoreVtbl>());
                ((*vtbl).get_value)(ps.0, &PKEY_WINX_HASH, &mut pv)
            };
            let winx_hash = (hr_gv >= 0 && pv.vt == VT_UI4).then_some(pv.ul_val);

            Ok(LnkInspection {
                target_path: wide_to_str(&path_buf),
                icon_path: wide_to_str(&icon_buf),
                icon_index,
                run_as_admin: (flags & SLDF_RUNAS_USER) != 0,
                winx_hash,
            })
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn compute_winx_hash(_target_path: &str, _args: &str) -> Result<u32> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn compute_winx_hash_with_env(
        _target_path: &str,
        _args: &str,
        _program_files: Option<&str>,
        _system32: Option<&str>,
        _windows_dir: Option<&str>,
    ) -> Result<u32> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn restart_explorer_smoothly() {}

    pub fn replace_winx_menu_in(
        _exe_path: &Path,
        _group3_dir: &Path,
        _backup_dir: &Path,
        _restart_explorer: bool,
    ) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn restore_winx_menu_in(
        _group3_dir: &Path,
        _backup_dir: &Path,
        _fallback_default_dir: Option<&Path>,
        _restart_explorer: bool,
    ) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn replace_winx_menu(_exe_path: &Path) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn restore_winx_menu() -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }
}

pub use imp::{
    compute_winx_hash, compute_winx_hash_with_env, replace_winx_menu, replace_winx_menu_in,
    restart_explorer_smoothly, restore_winx_menu, restore_winx_menu_in,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_path_and_generalize_known_folders() {
        assert_eq!(
            normalize_shortcut_target_path(Path::new(r"\\?\E:\LovelyShell\lovelyshell.exe")),
            PathBuf::from(r"E:\LovelyShell\lovelyshell.exe")
        );
        assert_eq!(
            normalize_shortcut_target_path(Path::new(r"\\?\UNC\server\share\lovelyshell.exe")),
            PathBuf::from(r"\\server\share\lovelyshell.exe")
        );

        assert_eq!(
            generalize_winx_target_path(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
                Some(r"C:\Program Files"),
                Some(r"C:\Windows\System32"),
                Some(r"C:\Windows"),
            ),
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe"
        );
        // Must respect directory boundary (`C:\WindowsOld` must NOT match `C:\Windows`).
        assert_eq!(
            generalize_winx_target_path(
                r"C:\WindowsOld\app.exe",
                Some(r"C:\Program Files"),
                Some(r"C:\Windows\System32"),
                Some(r"C:\Windows"),
            ),
            r"C:\WindowsOld\app.exe"
        );
        assert_eq!(
            generalize_winx_target_path(
                r"E:\LovelyShell\target\release\lovelyshell.exe",
                Some(r"C:\Program Files"),
                Some(r"C:\Windows\System32"),
                Some(r"C:\Windows"),
            ),
            r"E:\LovelyShell\target\release\lovelyshell.exe"
        );
    }

    #[test]
    fn desktop_ini_update_preserves_other_entries_and_encodes_utf16le_bom() {
        let orig = "\r\n[LocalizedFileNames]\r\n01a - Windows PowerShell.lnk=@%SystemRoot%\\ps.exe,-109\r\n02a - Windows PowerShell.lnk=@%SystemRoot%\\ps.exe,-109\r\n03 - Computer Management.lnk=@%SystemRoot%\\shell32.dll,-22023\r\n";
        let updated = build_updated_desktop_ini(Some(orig));
        assert!(!updated.contains("Windows PowerShell"));
        assert!(updated.contains("03 - Computer Management.lnk=@%SystemRoot%\\shell32.dll,-22023"));
        assert!(updated.contains("01 - LovelyShell (管理员).lnk=LovelyShell (管理员)"));
        assert!(updated.contains("02 - LovelyShell.lnk=LovelyShell"));

        let bytes = encode_desktop_ini_utf16le(&updated);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        let roundtrip = decode_desktop_ini_bytes(&bytes);
        assert_eq!(roundtrip, updated);
    }

    #[cfg(windows)]
    #[test]
    fn winx_hash_matches_win11_build_26300_ground_truth_bit_for_bit() {
        // Ground-truth hashes extracted directly from live Windows 11 Build 26300 Group3 LNKs.
        let ps_hash = compute_winx_hash_with_env(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            "",
            Some(r"C:\Program Files"),
            Some(r"C:\Windows\System32"),
            Some(r"C:\Windows"),
        )
        .expect("compute powershell hash");
        assert_eq!(ps_hash, 0x1A60_D163);

        let compmgmt_hash = compute_winx_hash_with_env(
            r"C:\Windows\System32\compmgmt.msc",
            "",
            Some(r"C:\Program Files"),
            Some(r"C:\Windows\System32"),
            Some(r"C:\Windows"),
        )
        .expect("compute compmgmt hash");
        assert_eq!(compmgmt_hash, 0x6861_712C);
    }

    #[cfg(windows)]
    #[test]
    fn winx_temp_dir_replace_repeat_and_byte_exact_restore_roundtrip() {
        let base = std::env::temp_dir().join(format!(
            "lovelyshell_winx_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let group3 = base.join("Group3");
        let backup = base.join("winx_backup");
        let app_dir1 = base.join("app_v1");
        let app_dir2 = base.join("app_v2");
        fs::create_dir_all(&group3).unwrap();
        fs::create_dir_all(&app_dir1).unwrap();
        fs::create_dir_all(&app_dir2).unwrap();

        let exe1 = app_dir1.join("lovelyshell.exe");
        let exe2 = app_dir2.join("lovelyshell.exe");
        fs::write(&exe1, b"fake-exe-1").unwrap();
        fs::write(&exe2, b"fake-exe-2").unwrap();
        let exe1_canon = normalize_shortcut_target_path(&fs::canonicalize(&exe1).unwrap());
        let exe2_canon = normalize_shortcut_target_path(&fs::canonicalize(&exe2).unwrap());

        // Seed synthetic original PowerShell + Computer Management shortcuts and ASCII desktop.ini.
        let orig_01a = b"ORIGINAL-01A-POWERSHELL-BYTES";
        let orig_02a = b"ORIGINAL-02A-POWERSHELL-BYTES";
        let orig_03 = b"ORIGINAL-03-COMPMGMT-BYTES";
        let orig_ini = b"\r\n[LocalizedFileNames]\r\n01a - Windows PowerShell.lnk=@ps.exe,-109\r\n02a - Windows PowerShell.lnk=@ps.exe,-109\r\n03 - Computer Management.lnk=@shell32.dll,-22023\r\n";

        fs::write(group3.join("01a - Windows PowerShell.lnk"), orig_01a).unwrap();
        fs::write(group3.join("02a - Windows PowerShell.lnk"), orig_02a).unwrap();
        fs::write(group3.join("03 - Computer Management.lnk"), orig_03).unwrap();
        fs::write(group3.join("desktop.ini"), orig_ini).unwrap();

        assert!(!is_winx_menu_replaced_in(&group3));

        // 1. Replace with exe1 (NEVER touches real WinX or restarts Explorer).
        replace_winx_menu_in(&exe1, &group3, &backup, false).expect("replace #1");
        assert!(is_winx_menu_replaced_in(&group3));
        assert!(!group3.join("01a - Windows PowerShell.lnk").exists());
        assert!(!group3.join("02a - Windows PowerShell.lnk").exists());
        assert!(group3.join("03 - Computer Management.lnk").is_file());

        // Inspect generated shortcuts via COM (`IShellLinkW` + `IShellLinkDataList` + `IPropertyStore`).
        let expected_hash1 = compute_winx_hash(&exe1_canon.to_string_lossy(), "").unwrap();
        let normal_info = imp::test_support::inspect_lnk(&group3.join(WINX_NORMAL_LNK)).unwrap();
        assert!(
            normal_info
                .target_path
                .eq_ignore_ascii_case(&exe1_canon.to_string_lossy()),
            "expected {}, got {}",
            exe1_canon.display(),
            normal_info.target_path
        );
        assert!(normal_info
            .icon_path
            .eq_ignore_ascii_case(&exe1_canon.to_string_lossy()));
        assert_eq!(normal_info.icon_index, 0);
        assert!(!normal_info.run_as_admin);
        assert_eq!(normal_info.winx_hash, Some(expected_hash1));

        let admin_info = imp::test_support::inspect_lnk(&group3.join(WINX_ADMIN_LNK)).unwrap();
        assert!(admin_info
            .target_path
            .eq_ignore_ascii_case(&exe1_canon.to_string_lossy()));
        assert!(admin_info
            .icon_path
            .eq_ignore_ascii_case(&exe1_canon.to_string_lossy()));
        assert_eq!(admin_info.icon_index, 0);
        assert!(admin_info.run_as_admin);
        assert_eq!(admin_info.winx_hash, Some(expected_hash1));

        // Verify live Windows Shell `SIGDN_NORMALDISPLAY` strips `01 - ` / `02 - ` prefixes cleanly.
        assert_eq!(
            imp::test_support::query_shell_normal_display_name(&group3.join(WINX_NORMAL_LNK)),
            WINX_NORMAL_LABEL
        );
        assert_eq!(
            imp::test_support::query_shell_normal_display_name(&group3.join(WINX_ADMIN_LNK)),
            WINX_ADMIN_LABEL
        );

        // Verify desktop.ini has UTF-16LE BOM and localized names without `01 - ` / `02 - ` prefixes.
        let ini_raw = fs::read(group3.join("desktop.ini")).unwrap();
        assert_eq!(&ini_raw[..2], &[0xFF, 0xFE]);
        let ini_text = decode_desktop_ini_bytes(&ini_raw);
        assert!(ini_text.contains("01 - LovelyShell (管理员).lnk=LovelyShell (管理员)"));
        assert!(ini_text.contains("02 - LovelyShell.lnk=LovelyShell"));
        assert!(ini_text.contains("03 - Computer Management.lnk=@shell32.dll,-22023"));

        // 2. Repeating replacement with exe2 updates shortcuts WITHOUT clobbering original backup!
        replace_winx_menu_in(&exe2, &group3, &backup, false).expect("replace #2");
        let expected_hash2 = compute_winx_hash(&exe2_canon.to_string_lossy(), "").unwrap();
        let admin_info2 = imp::test_support::inspect_lnk(&group3.join(WINX_ADMIN_LNK)).unwrap();
        assert!(admin_info2
            .target_path
            .eq_ignore_ascii_case(&exe2_canon.to_string_lossy()));
        assert_eq!(admin_info2.winx_hash, Some(expected_hash2));
        assert!(admin_info2.run_as_admin);

        // 3. Restore recovers byte-identical original shortcuts and desktop.ini and clears backup.
        restore_winx_menu_in(&group3, &backup, None, false).expect("restore");
        assert!(!is_winx_menu_replaced_in(&group3));
        assert!(!group3.join(WINX_NORMAL_LNK).exists());
        assert!(!group3.join(WINX_ADMIN_LNK).exists());
        assert_eq!(
            fs::read(group3.join("01a - Windows PowerShell.lnk")).unwrap(),
            orig_01a
        );
        assert_eq!(
            fs::read(group3.join("02a - Windows PowerShell.lnk")).unwrap(),
            orig_02a
        );
        assert_eq!(
            fs::read(group3.join("03 - Computer Management.lnk")).unwrap(),
            orig_03
        );
        assert_eq!(fs::read(group3.join("desktop.ini")).unwrap(), orig_ini);
        assert!(!backup.exists());

        // 4. Fallback restore when backup is missing recovers defaults from `fallback_default_dir`.
        let fallback_dir = base.join("DefaultGroup3");
        fs::create_dir_all(&fallback_dir).unwrap();
        fs::write(fallback_dir.join("01a - Windows PowerShell.lnk"), b"FALLBACK-01A").unwrap();
        fs::write(fallback_dir.join("02a - Windows PowerShell.lnk"), b"FALLBACK-02A").unwrap();
        fs::write(fallback_dir.join("desktop.ini"), orig_ini).unwrap();
        let _ = fs::remove_file(group3.join("01a - Windows PowerShell.lnk"));
        let _ = fs::remove_file(group3.join("02a - Windows PowerShell.lnk"));

        restore_winx_menu_in(&group3, &backup, Some(&fallback_dir), false)
            .expect("fallback restore");
        assert_eq!(
            fs::read(group3.join("01a - Windows PowerShell.lnk")).unwrap(),
            b"FALLBACK-01A"
        );
        assert_eq!(
            fs::read(group3.join("02a - Windows PowerShell.lnk")).unwrap(),
            b"FALLBACK-02A"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
