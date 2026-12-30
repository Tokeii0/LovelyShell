//! Windows 11 Default Terminal (`设置 -> 系统 -> 开发者选项 -> 终端`) support:
//! - Dual-mode registration:
//!   1. Sparse Package (`AppxManifest.xml` + `Add-AppxPackage -Register -ExternalLocation`) so
//!      LovelyShell appears directly in Windows 11 Settings' Default Terminal dropdown.
//!   2. Developer-Mode-free registry mode (`HKCU\Software\Classes` COM `LocalServer32` +
//!      `OpenConsoleProxy.dll` Interface ProxyStub + `HKCU\Console\%%Startup` backup/restore).
//! - Out-of-process COM server implementing `IClassFactory` + `ITerminalHandoff3` / `ITerminalHandoff2`
//!   / `ITerminalHandoff` (verified against `microsoft/terminal` `main` IDL).
//! - Dedicated Named Pipe + Win32 `DuplicateHandle` IPC forwarding handed-off ConPTY pipes cleanly
//!   into an already-running primary `lovelyshell.exe` window (or promoting cold-start directly).

use std::ffi::OsStr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{Result, WinError};
use crate::shell_open::open_url_or_path;
use crate::updater::CURRENT_VERSION;

/// Sparse Package identity name registered via `Add-AppxPackage -Register`.
pub const SPARSE_PACKAGE_NAME: &str = "LovelyShell.DefaultTerminal";

/// Sparse Package publisher identity.
pub const SPARSE_PACKAGE_PUBLISHER: &str = "CN=LovelyShell";

/// CLI argument passed to `lovelyshell.exe` when activated by COM as a Default Terminal server.
pub const COM_HANDOFF_ARG: &str = "--com-handoff";

/// LovelyShell's fixed COM CLSID for `ITerminalHandoff*` (`DelegationTerminal`).
pub const LOVELYSHELL_TERMINAL_CLSID_RAW: &str = "9D3C27A5-6E41-4A9E-B2F1-4D8C1E7A5021";

/// Braced CLSID string written into `HKCU\Console\%%Startup\DelegationTerminal`.
pub const LOVELYSHELL_TERMINAL_CLSID_STR: &str = "{9D3C27A5-6E41-4A9E-B2F1-4D8C1E7A5021}";

/// Well-known "Let Windows decide" delegation CLSID (`{00000000-0000-0000-0000-000000000000}`).
pub const CLSID_DEFAULT_DELEGATION_STR: &str = "{00000000-0000-0000-0000-000000000000}";

/// Well-known legacy Windows Console Host (`conhost.exe`) delegation CLSID.
pub const CLSID_CONHOST_STR: &str = "{B23D10C0-E52E-411E-9D5B-C09FDF709C7D}";

/// Official `OpenConsoleProxy.dll` COM ProxyStub CLSID (`microsoft/terminal`).
pub const OPENCONSOLE_PROXY_STUB_CLSID_RAW: &str = "3171DE52-6EFA-4AEF-8A9F-D02BD67E7A4F";
pub const OPENCONSOLE_PROXY_STUB_CLSID_STR: &str = "{3171DE52-6EFA-4AEF-8A9F-D02BD67E7A4F}";

/// `ITerminalHandoff` (v1, deprecated) IID.
pub const IID_ITERMINAL_HANDOFF_RAW: &str = "59D55CCE-FC8A-48B4-ACE8-0A9286C6557F";
pub const IID_ITERMINAL_HANDOFF_STR: &str = "{59D55CCE-FC8A-48B4-ACE8-0A9286C6557F}";

/// `ITerminalHandoff2` (v2, legacy) IID.
pub const IID_ITERMINAL_HANDOFF2_RAW: &str = "AA6B364F-4A50-4176-9002-0AE755E7B5EF";
pub const IID_ITERMINAL_HANDOFF2_STR: &str = "{AA6B364F-4A50-4176-9002-0AE755E7B5EF}";

/// `ITerminalHandoff3` (v3, current Win11 OpenConsole) IID.
pub const IID_ITERMINAL_HANDOFF3_RAW: &str = "6F23DA90-15C5-4203-9DB0-64E73F1B1B00";
pub const IID_ITERMINAL_HANDOFF3_STR: &str = "{6F23DA90-15C5-4203-9DB0-64E73F1B1B00}";

const DEFAULT_HANDOFF_COLS: u16 = 120;
const DEFAULT_HANDOFF_ROWS: u16 = 30;
const STARTF_USECOUNTCHARS: u32 = 0x0000_0008;
const PIPE_ACK_BYTE: u8 = 0x06;
const MAX_HANDOFF_PAYLOAD_BYTES: usize = 64 * 1024;
const CONPTY_PIPE_BUFFER_SIZE: u32 = 128 * 1024;

/// Exact C ABI layout of `TERMINAL_STARTUP_INFO` from `microsoft/terminal` `ITerminalHandoff.idl`
/// (`56` bytes on x86-64).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TerminalStartupInfo {
    pub psz_title: *mut u16,
    pub psz_icon_path: *mut u16,
    pub icon_index: i32,
    pub dw_x: u32,
    pub dw_y: u32,
    pub dw_x_size: u32,
    pub dw_y_size: u32,
    pub dw_x_count_chars: u32,
    pub dw_y_count_chars: u32,
    pub dw_fill_attribute: u32,
    pub dw_flags: u32,
    pub w_show_window: u16,
}

impl Default for TerminalStartupInfo {
    fn default() -> Self {
        Self {
            psz_title: std::ptr::null_mut(),
            psz_icon_path: std::ptr::null_mut(),
            icon_index: 0,
            dw_x: 0,
            dw_y: 0,
            dw_x_size: 0,
            dw_y_size: 0,
            dw_x_count_chars: 0,
            dw_y_count_chars: 0,
            dw_fill_attribute: 0,
            dw_flags: 0,
            w_show_window: 0,
        }
    }
}

/// Discovered Windows Terminal `OpenConsole` COM CLSID and `OpenConsoleProxy.dll` location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleHostInfo {
    pub console_clsid: String,
    pub proxy_dll_path: PathBuf,
}

/// Snapshot of LovelyShell's Windows 11 Default Terminal registration and activation state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultTerminalStatus {
    pub developer_mode_enabled: bool,
    pub console_host_available: bool,
    pub sparse_package_registered: bool,
    pub com_registry_registered: bool,
    pub is_active_default: bool,
    pub context_menu_registered: bool,
}

/// Backup of the user's prior `HKCU\Console\%%Startup` delegation settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupDelegationBackup {
    pub delegation_console: Option<String>,
    pub delegation_terminal: Option<String>,
}

const STAGED_EXTERNAL_MANIFEST_FILE: &str = "staged_external.json";

#[cfg(windows)]
const LOGO_ASSET_SPECS: &[(&str, u32)] = &[
    ("Square44x44Logo.png", 44),
    ("StoreLogo.png", 50),
    ("Square150x150Logo.png", 150),
];

/// Tracks files and directories that LovelyShell itself created inside `-ExternalLocation`
/// (`exe_dir`) so `unregister_sparse_package()` removes only our own staged artifacts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct StagedExternalFiles {
    external_dir: PathBuf,
    created_files: Vec<PathBuf>,
    created_dirs: Vec<PathBuf>,
}

/// Live ConPTY pipes and process handles received from a Windows Default Terminal handoff.
///
/// Field layout aligns 1:1 with `lovely_term::AttachedConPtyHandles`.
#[cfg(windows)]
#[derive(Debug)]
pub struct IncomingHandoff {
    pub term_in_write: std::fs::File,
    pub term_out_read: std::fs::File,
    pub signal_write: std::fs::File,
    pub reference: std::os::windows::io::OwnedHandle,
    pub server_proc: Option<std::os::windows::io::OwnedHandle>,
    pub client_proc: Option<std::os::windows::io::OwnedHandle>,
    pub title: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

#[cfg(not(windows))]
#[derive(Debug)]
pub struct IncomingHandoff {
    pub title: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

/// Result returned by [`run_com_handoff_entrypoint`] when `lovelyshell.exe` is started by COM.
pub enum ComHandoffOutcome {
    /// An already-running primary instance accepted the handoff; this helper should exit cleanly.
    ForwardedAndExit,
    /// No primary instance was running; promote this process to primary and open `initial_handoff`.
    LaunchPrimary {
        initial_handoff: IncomingHandoff,
        com_guard: ComServerRegistration,
    },
    /// No handoff call arrived before the idle timeout; exit cleanly.
    IdleExit,
}

/// Returns `true` when CLI arguments indicate COM Default Terminal activation
/// (`--com-handoff`, `-Embedding`, or `/Embedding`).
pub fn is_com_handoff_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter().any(|arg| {
        let s = arg.as_ref().to_string_lossy();
        s.eq_ignore_ascii_case(COM_HANDOFF_ARG)
            || s.eq_ignore_ascii_case("-Embedding")
            || s.eq_ignore_ascii_case("/Embedding")
    })
}

/// Format the per-user handoff Named Pipe path with an explicit elevation flag.
pub fn format_handoff_pipe_name(username: &str, elevated: bool) -> String {
    let sanitized: String = username
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let suffix = if sanitized.is_empty() {
        "user"
    } else {
        sanitized.as_str()
    };
    if elevated {
        format!(r"\\.\pipe\lovelyshell-handoff-{suffix}-admin")
    } else {
        format!(r"\\.\pipe\lovelyshell-handoff-{suffix}")
    }
}

/// Compute the default per-user Named Pipe path used to forward ConPTY handles to the primary instance.
///
/// Elevated (Administrator) processes receive a distinct `-admin` pipe suffix so standard and
/// elevated instances stay cleanly isolated across Windows integrity levels.
pub fn default_handoff_pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    format_handoff_pipe_name(&user, crate::desktop::is_current_process_elevated())
}

/// Normalize a Cargo SemVer (`0.1.0`) into the 4-part MSIX/AppX version quad (`0.1.0.0`).
pub fn format_appx_version_quad(semver: &str) -> String {
    let clean = semver
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("0.1.0");
    let mut parts: Vec<u16> = clean
        .split('.')
        .filter_map(|p| p.parse::<u16>().ok())
        .take(4)
        .collect();
    while parts.len() < 4 {
        parts.push(0);
    }
    if parts.iter().all(|&n| n == 0) {
        return "0.1.0.0".into();
    }
    format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3])
}

/// Parse the `com.microsoft.windows.console.host` `<Clsid>{...}</Clsid>` value from a
/// Windows Terminal `AppxManifest.xml`.
pub fn parse_console_host_clsid_from_manifest(manifest_xml: &str) -> Option<String> {
    let marker = "com.microsoft.windows.console.host";
    let start = manifest_xml.find(marker)?;
    let tail = &manifest_xml[start..];
    let ext_end = tail.find("</uap3:AppExtension>").unwrap_or(tail.len());
    let block = &tail[..ext_end];
    let open = block.find("<Clsid>")? + "<Clsid>".len();
    let close = block[open..].find("</Clsid>")?;
    let clsid = block[open..open + close].trim();
    normalize_braced_guid(clsid)
}

fn normalize_braced_guid(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(trimmed);
    let parts: Vec<&str> = inner.split('-').collect();
    let expected = [8usize, 4, 4, 4, 12];
    if parts.len() != 5 {
        return None;
    }
    for (part, &len) in parts.iter().zip(&expected) {
        if part.len() != len || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some(format!("{{{}}}", inner.to_ascii_uppercase()))
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Generate the verified Windows 11 Sparse Package `AppxManifest.xml` for LovelyShell.
///
/// - Declares both `com.microsoft.windows.console.host` and `com.microsoft.windows.terminal.host`
///   so Windows 11 Settings (`设置 -> 系统 -> 开发者选项 -> 终端`) lists `LovelyShell`.
/// - Excludes `HKEY_CURRENT_USER\Console\%%Startup` from registry write virtualization so
///   packaged instances read and write the real system startup delegation key.
/// - When `include_com_interface` is `true`, declares `windows.comInterface` with
///   `OpenConsoleProxy.dll` in `ExternalLocation` for `ITerminalHandoff3/2/1`.
pub fn build_sparse_appx_manifest(
    exe_name: &str,
    console_clsid: &str,
    version_quad: &str,
    include_com_interface: bool,
) -> String {
    let exe_xml = xml_escape(exe_name);
    let console_xml = xml_escape(console_clsid);
    let ver_xml = xml_escape(version_quad);
    let com_interface_xml = if include_com_interface {
        format!(
            r#"
        <com:Extension Category="windows.comInterface">
          <com:ComInterface>
            <com:ProxyStub Id="{OPENCONSOLE_PROXY_STUB_CLSID_RAW}" DisplayName="OpenConsoleHandoffProxy" Path="OpenConsoleProxy.dll" />
            <com:Interface Id="{IID_ITERMINAL_HANDOFF3_RAW}" ProxyStubClsid="{OPENCONSOLE_PROXY_STUB_CLSID_RAW}" />
            <com:Interface Id="{IID_ITERMINAL_HANDOFF2_RAW}" ProxyStubClsid="{OPENCONSOLE_PROXY_STUB_CLSID_RAW}" />
            <com:Interface Id="{IID_ITERMINAL_HANDOFF_RAW}" ProxyStubClsid="{OPENCONSOLE_PROXY_STUB_CLSID_RAW}" />
          </com:ComInterface>
        </com:Extension>"#
        )
    } else {
        String::new()
    };

    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3"
  xmlns:uap5="http://schemas.microsoft.com/appx/manifest/uap/windows10/5"
  xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
  xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
  xmlns:desktop6="http://schemas.microsoft.com/appx/manifest/desktop/windows10/6"
  xmlns:virtualization="http://schemas.microsoft.com/appx/manifest/virtualization/windows10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  IgnorableNamespaces="uap uap3 uap5 uap10 com desktop6 virtualization rescap">
  <Identity Name="{SPARSE_PACKAGE_NAME}" Publisher="{SPARSE_PACKAGE_PUBLISHER}" Version="{ver_xml}" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>LovelyShell</DisplayName>
    <PublisherDisplayName>LovelyShell</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
    <uap10:AllowExternalContent>true</uap10:AllowExternalContent>
    <desktop6:RegistryWriteVirtualization>disabled</desktop6:RegistryWriteVirtualization>
    <virtualization:RegistryWriteVirtualization>
      <virtualization:ExcludedKeys>
        <virtualization:ExcludedKey>HKEY_CURRENT_USER\Console\%%Startup</virtualization:ExcludedKey>
      </virtualization:ExcludedKeys>
    </virtualization:RegistryWriteVirtualization>
  </Properties>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0" />
  </Dependencies>
  <Resources>
    <Resource Language="zh-cn" />
  </Resources>
  <Applications>
    <Application Id="App" Executable="{exe_xml}" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements AppListEntry="none" DisplayName="LovelyShell" Description="LovelyShell" BackgroundColor="transparent" Square150x150Logo="Assets\Square150x150Logo.png" Square44x44Logo="Assets\Square44x44Logo.png" />
      <Extensions>
        <uap5:Extension Category="windows.appExecutionAlias" Executable="{exe_xml}" EntryPoint="Windows.FullTrustApplication">
          <uap5:AppExecutionAlias>
            <uap5:ExecutionAlias Alias="wt.exe" />
          </uap5:AppExecutionAlias>
        </uap5:Extension>
        <uap3:Extension Category="windows.appExtension">
          <uap3:AppExtension Name="com.microsoft.windows.console.host" Id="ConsoleHost" DisplayName="LovelyShell" PublicFolder="Public">
            <uap3:Properties>
              <Clsid>{console_xml}</Clsid>
            </uap3:Properties>
          </uap3:AppExtension>
        </uap3:Extension>
        <uap3:Extension Category="windows.appExtension">
          <uap3:AppExtension Name="com.microsoft.windows.terminal.host" Id="TerminalHost" DisplayName="LovelyShell" PublicFolder="Public">
            <uap3:Properties>
              <Clsid>{LOVELYSHELL_TERMINAL_CLSID_STR}</Clsid>
            </uap3:Properties>
          </uap3:AppExtension>
        </uap3:Extension>{com_interface_xml}
        <com:Extension Category="windows.comServer">
          <com:ComServer>
            <com:ExeServer DisplayName="LovelyShell" Executable="{exe_xml}" Arguments="{COM_HANDOFF_ARG}">
              <com:Class Id="{LOVELYSHELL_TERMINAL_CLSID_RAW}" />
            </com:ExeServer>
          </com:ComServer>
        </com:Extension>
      </Extensions>
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
    <rescap:Capability Name="unvirtualizedResources" />
  </Capabilities>
</Package>
"#
    )
}

/// Resolve the delegation values to restore given an optional saved backup.
///
/// Falls back safely to `{00000000-0000-0000-0000-000000000000}` ("让 Windows 决定") if the
/// backup is absent or itself points to LovelyShell.
pub fn resolve_restore_delegation_values(
    backup: Option<&StartupDelegationBackup>,
) -> (Option<String>, Option<String>) {
    let Some(b) = backup else {
        return (
            Some(CLSID_DEFAULT_DELEGATION_STR.into()),
            Some(CLSID_DEFAULT_DELEGATION_STR.into()),
        );
    };
    let terminal_is_self = b
        .delegation_terminal
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case(LOVELYSHELL_TERMINAL_CLSID_STR));
    if terminal_is_self {
        return (
            Some(CLSID_DEFAULT_DELEGATION_STR.into()),
            Some(CLSID_DEFAULT_DELEGATION_STR.into()),
        );
    }
    (b.delegation_console.clone(), b.delegation_terminal.clone())
}

/// Open Windows 11 Developer Settings (`设置 -> 系统 -> 开发者选项`) where the Default Terminal
/// dropdown lives.
pub fn open_windows_default_terminal_settings() -> Result<()> {
    open_url_or_path("ms-settings:developers")
}

/// Determine whether a `(DelegationConsole, DelegationTerminal)` pair represents LovelyShell as
/// the active Windows default terminal.
pub fn is_lovelyshell_active_pair(
    delegation_console: Option<&str>,
    delegation_terminal: Option<&str>,
) -> bool {
    let Some(term) = delegation_terminal else {
        return false;
    };
    let Some(console) = delegation_console else {
        return false;
    };
    term.trim()
        .eq_ignore_ascii_case(LOVELYSHELL_TERMINAL_CLSID_STR)
        && !console
            .trim()
            .eq_ignore_ascii_case(CLSID_DEFAULT_DELEGATION_STR)
        && !console.trim().eq_ignore_ascii_case(CLSID_CONHOST_STR)
}

fn staging_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(local).join("LovelyShell").join("defterm")
    } else {
        std::env::temp_dir().join("LovelyShell").join("defterm")
    }
}

fn startup_backup_path() -> PathBuf {
    staging_dir().join("startup_backup.json")
}

fn dims_from_startup_info(info: Option<&TerminalStartupInfo>) -> (u16, u16) {
    let Some(info) = info else {
        return (DEFAULT_HANDOFF_COLS, DEFAULT_HANDOFF_ROWS);
    };
    if (info.dw_flags & STARTF_USECOUNTCHARS) != 0
        && info.dw_x_count_chars >= 2
        && info.dw_y_count_chars >= 1
    {
        let cols = info.dw_x_count_chars.min(u32::from(u16::MAX)) as u16;
        let rows = info.dw_y_count_chars.min(u32::from(u16::MAX)) as u16;
        (cols, rows)
    } else {
        (DEFAULT_HANDOFF_COLS, DEFAULT_HANDOFF_ROWS)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HandoffPipePayload {
    term_in_write: u64,
    term_out_read: u64,
    signal_write: u64,
    reference: u64,
    server_proc: Option<u64>,
    client_proc: Option<u64>,
    title: Option<String>,
    cols: u16,
    rows: u16,
}

// ===========================================================================
// Windows Implementation
// ===========================================================================

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read, Write};
    use std::mem::offset_of;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle, RawHandle};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use cpui::ClipboardImage;
    use windows_sys::Win32::Foundation::{
        BOOL, CLASS_E_NOAGGREGATION, DUPLICATE_SAME_ACCESS, DuplicateHandle, E_FAIL, E_INVALIDARG,
        E_NOINTERFACE, E_POINTER, ERROR_PIPE_CONNECTED, ERROR_SUCCESS, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, S_OK, SysStringLen,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject,
        CoRevokeClassObject, CoUninitialize, REGCLS_MULTIPLEUSE,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, CreatePipe, GetNamedPipeServerProcessId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_READ, KEY_WRITE,
        REG_DWORD, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW,
        RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    use windows_sys::core::{GUID, HRESULT};

    use super::*;
    use crate::desktop::generate_tray_icon_bitmap;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DUPLICATE_CLOSE_SOURCE: u32 = 0x0000_0001;
    const ERROR_PIPE_BUSY: i32 = 231;

    pub const CLSID_LOVELYSHELL_TERMINAL: GUID = GUID {
        data1: 0x9D3C_27A5,
        data2: 0x6E41,
        data3: 0x4A9E,
        data4: [0xB2, 0xF1, 0x4D, 0x8C, 0x1E, 0x7A, 0x50, 0x21],
    };

    const IID_IUNKNOWN: GUID = GUID {
        data1: 0x0000_0000,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    const IID_ICLASSFACTORY: GUID = GUID {
        data1: 0x0000_0001,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    pub const IID_ITERMINAL_HANDOFF: GUID = GUID {
        data1: 0x59D5_5CCE,
        data2: 0xFC8A,
        data3: 0x48B4,
        data4: [0xAC, 0xE8, 0x0A, 0x92, 0x86, 0xC6, 0x55, 0x7F],
    };

    pub const IID_ITERMINAL_HANDOFF2: GUID = GUID {
        data1: 0xAA6B_364F,
        data2: 0x4A50,
        data3: 0x4176,
        data4: [0x90, 0x02, 0x0A, 0xE7, 0x55, 0xE7, 0xB5, 0xEF],
    };

    pub const IID_ITERMINAL_HANDOFF3: GUID = GUID {
        data1: 0x6F23_DA90,
        data2: 0x15C5,
        data3: 0x4203,
        data4: [0x9D, 0xB0, 0x64, 0xE7, 0x3F, 0x1B, 0x1B, 0x00],
    };

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    // -----------------------------------------------------------------------
    // Win32 Registry Helpers
    // -----------------------------------------------------------------------

    fn reg_read_dword(root: HKEY, subkey: &str, name: &str) -> Option<u32> {
        let subkey_w = to_wide(subkey);
        let name_w = to_wide(name);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Valid NUL-terminated UTF-16 subkey and stack out-pointer.
        if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) }
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut value: u32 = 0;
        let mut len: u32 = std::mem::size_of::<u32>() as u32;
        let mut ty: u32 = 0;
        // SAFETY: Valid open key handle and properly sized output buffer.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                name_w.as_ptr(),
                std::ptr::null_mut(),
                &mut ty,
                (&mut value as *mut u32).cast::<u8>(),
                &mut len,
            )
        };
        // SAFETY: Close key handle opened above.
        unsafe { RegCloseKey(hkey) };
        (status == ERROR_SUCCESS && ty == REG_DWORD).then_some(value)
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
        // SAFETY: Query required byte length first.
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
        // SAFETY: Read string data into properly aligned UTF-16 buffer.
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
        // SAFETY: Creates or opens HKCU subkey with write access.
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
                "写入注册表失败 ({status})"
            )));
        }
        // SAFETY: Writes NUL-terminated UTF-16 `REG_SZ` payload.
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
                "保存注册表值失败 ({set_status})"
            )));
        }
        Ok(())
    }

    fn reg_delete_value(root: HKEY, subkey: &str, name: &str) {
        let subkey_w = to_wide(subkey);
        let name_w = to_wide(name);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Open key for write to delete an optional value.
        if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_WRITE, &mut hkey) }
            == ERROR_SUCCESS
        {
            // SAFETY: Valid open key handle and NUL-terminated name.
            unsafe {
                let _ = RegDeleteValueW(hkey, name_w.as_ptr());
                RegCloseKey(hkey);
            }
        }
    }

    fn reg_delete_tree(root: HKEY, subkey: &str) {
        let subkey_w = to_wide(subkey);
        // SAFETY: Deletes HKCU subkey tree if present; ignores missing key errors.
        unsafe {
            let _ = RegDeleteTreeW(root, subkey_w.as_ptr());
        }
    }

    fn reg_enum_subkeys(root: HKEY, subkey: &str) -> Vec<String> {
        let subkey_w = to_wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Enumerates direct child keys under `subkey`.
        if unsafe {
            RegOpenKeyExW(
                root,
                subkey_w.as_ptr(),
                0,
                KEY_ENUMERATE_SUB_KEYS | KEY_READ,
                &mut hkey,
            )
        } != ERROR_SUCCESS
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut index = 0u32;
        let mut buf = [0u16; 260];
        loop {
            let mut len = buf.len() as u32;
            // SAFETY: Valid key handle and bounded stack UTF-16 buffer.
            let status = unsafe {
                RegEnumKeyExW(
                    hkey,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
            index += 1;
        }
        // SAFETY: Close opened key handle.
        unsafe { RegCloseKey(hkey) };
        out
    }

    // -----------------------------------------------------------------------
    // System Discovery & Status
    // -----------------------------------------------------------------------

    const APPMODEL_PACKAGES_KEY: &str =
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    const DEV_MODE_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock";
    const STARTUP_KEY: &str = r"Console\%%Startup";

    pub fn is_developer_mode_enabled() -> bool {
        reg_read_dword(
            HKEY_LOCAL_MACHINE,
            DEV_MODE_KEY,
            "AllowDevelopmentWithoutDevLicense",
        ) == Some(1)
    }

    pub fn is_sparse_package_registered() -> bool {
        let prefix = format!("{SPARSE_PACKAGE_NAME}_");
        reg_enum_subkeys(HKEY_CURRENT_USER, APPMODEL_PACKAGES_KEY)
            .into_iter()
            .any(|name| name.starts_with(&prefix))
    }

    pub fn is_com_registry_registered() -> bool {
        let clsid_key =
            format!(r"Software\Classes\CLSID\{LOVELYSHELL_TERMINAL_CLSID_STR}\LocalServer32");
        let iface_key =
            format!(r"Software\Classes\Interface\{IID_ITERMINAL_HANDOFF3_STR}\ProxyStubClsid32");
        let proxy_key =
            format!(r"Software\Classes\CLSID\{OPENCONSOLE_PROXY_STUB_CLSID_STR}\InprocServer32");

        let has_server = reg_read_string(HKEY_CURRENT_USER, &clsid_key, "")
            .is_some_and(|v| !v.trim().is_empty());
        let has_iface = reg_read_string(HKEY_CURRENT_USER, &iface_key, "")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case(OPENCONSOLE_PROXY_STUB_CLSID_STR));
        let has_proxy = reg_read_string(HKEY_CURRENT_USER, &proxy_key, "")
            .is_some_and(|p| Path::new(p.trim()).is_file());
        has_server && has_iface && has_proxy
    }

    pub fn discover_console_host() -> Option<ConsoleHostInfo> {
        let mut candidates = reg_enum_subkeys(HKEY_CURRENT_USER, APPMODEL_PACKAGES_KEY)
            .into_iter()
            .filter(|name| name.starts_with("Microsoft.WindowsTerminal"))
            .collect::<Vec<_>>();

        // Prefer Stable `Microsoft.WindowsTerminal_` over Preview/Canary, newest version first.
        candidates.sort_by(|a, b| {
            let rank = |name: &str| {
                if name.starts_with("Microsoft.WindowsTerminal_") {
                    0u8
                } else if name.starts_with("Microsoft.WindowsTerminalPreview_") {
                    1u8
                } else {
                    2u8
                }
            };
            rank(a).cmp(&rank(b)).then_with(|| b.cmp(a))
        });

        for pkg_name in candidates {
            let key = format!(r"{APPMODEL_PACKAGES_KEY}\{pkg_name}");
            let Some(root_str) = reg_read_string(HKEY_CURRENT_USER, &key, "PackageRootFolder")
            else {
                continue;
            };
            let root = PathBuf::from(root_str.trim());
            let manifest_path = root.join("AppxManifest.xml");
            let proxy_dll_path = root.join("OpenConsoleProxy.dll");
            if !manifest_path.is_file() || !proxy_dll_path.is_file() {
                continue;
            }
            if let Ok(xml) = fs::read_to_string(&manifest_path)
                && let Some(console_clsid) = parse_console_host_clsid_from_manifest(&xml)
            {
                return Some(ConsoleHostInfo {
                    console_clsid,
                    proxy_dll_path,
                });
            }
        }
        None
    }

    pub fn read_startup_delegation() -> (Option<String>, Option<String>) {
        let con = reg_read_string(HKEY_CURRENT_USER, STARTUP_KEY, "DelegationConsole");
        let term = reg_read_string(HKEY_CURRENT_USER, STARTUP_KEY, "DelegationTerminal");
        (con, term)
    }

    pub fn query_default_terminal_status() -> DefaultTerminalStatus {
        let (con, term) = read_startup_delegation();
        DefaultTerminalStatus {
            developer_mode_enabled: is_developer_mode_enabled(),
            console_host_available: discover_console_host().is_some(),
            sparse_package_registered: is_sparse_package_registered(),
            com_registry_registered: is_com_registry_registered(),
            is_active_default: is_lovelyshell_active_pair(con.as_deref(), term.as_deref()),
            context_menu_registered: crate::context_menu::is_context_menu_registered(),
        }
    }

    // -----------------------------------------------------------------------
    // Dual-Mode Registration (Sparse Package + Registry COM/ProxyStub)
    // -----------------------------------------------------------------------

    fn stage_proxy_dll(info: &ConsoleHostInfo) -> Result<PathBuf> {
        let dir = staging_dir();
        fs::create_dir_all(&dir)?;
        let staged_proxy = dir.join("OpenConsoleProxy.dll");
        let needs_copy = match (fs::metadata(&info.proxy_dll_path), fs::metadata(&staged_proxy)) {
            (Ok(src), Ok(dst)) => src.len() != dst.len(),
            _ => true,
        };
        if needs_copy {
            fs::copy(&info.proxy_dll_path, &staged_proxy)
                .map_err(|e| WinError::DefaultTerminal(format!("复制编组组件失败: {e}")))?;
        }
        Ok(staged_proxy)
    }

    fn register_hkcu_com_and_proxy(exe_path: &Path, staged_proxy_dll: &Path) -> Result<()> {
        let exe_cmd = format!("\"{}\" {COM_HANDOFF_ARG}", exe_path.display());
        let clsid_root = format!(r"Software\Classes\CLSID\{LOVELYSHELL_TERMINAL_CLSID_STR}");
        let local_server_key = format!(r"{clsid_root}\LocalServer32");
        reg_write_string(HKEY_CURRENT_USER, &clsid_root, "", "LovelyShell Terminal")?;
        reg_write_string(HKEY_CURRENT_USER, &local_server_key, "", &exe_cmd)?;

        // Register OpenConsoleProxy.dll ProxyStub CLSID & ITerminalHandoff 3/2/1 interfaces under HKCU.
        let proxy_root = format!(r"Software\Classes\CLSID\{OPENCONSOLE_PROXY_STUB_CLSID_STR}");
        let proxy_inproc = format!(r"{proxy_root}\InprocServer32");
        reg_write_string(HKEY_CURRENT_USER, &proxy_root, "", "OpenConsoleHandoffProxy")?;
        reg_write_string(
            HKEY_CURRENT_USER,
            &proxy_inproc,
            "",
            &staged_proxy_dll.to_string_lossy(),
        )?;
        reg_write_string(HKEY_CURRENT_USER, &proxy_inproc, "ThreadingModel", "Both")?;

        for (iid, label) in [
            (IID_ITERMINAL_HANDOFF3_STR, "ITerminalHandoff3"),
            (IID_ITERMINAL_HANDOFF2_STR, "ITerminalHandoff2"),
            (IID_ITERMINAL_HANDOFF_STR, "ITerminalHandoff"),
        ] {
            let iface_root = format!(r"Software\Classes\Interface\{iid}");
            let iface_ps = format!(r"{iface_root}\ProxyStubClsid32");
            reg_write_string(HKEY_CURRENT_USER, &iface_root, "", label)?;
            reg_write_string(
                HKEY_CURRENT_USER,
                &iface_ps,
                "",
                OPENCONSOLE_PROXY_STUB_CLSID_STR,
            )?;
        }
        Ok(())
    }

    fn unregister_hkcu_com_and_proxy() {
        reg_delete_tree(
            HKEY_CURRENT_USER,
            &format!(r"Software\Classes\CLSID\{LOVELYSHELL_TERMINAL_CLSID_STR}"),
        );

        let proxy_inproc =
            format!(r"Software\Classes\CLSID\{OPENCONSOLE_PROXY_STUB_CLSID_STR}\InprocServer32");
        let staged_dir_lower = staging_dir().to_string_lossy().to_ascii_lowercase();
        let owns_proxy = reg_read_string(HKEY_CURRENT_USER, &proxy_inproc, "")
            .is_some_and(|p| p.to_ascii_lowercase().starts_with(&staged_dir_lower));

        if owns_proxy {
            reg_delete_tree(
                HKEY_CURRENT_USER,
                &format!(r"Software\Classes\CLSID\{OPENCONSOLE_PROXY_STUB_CLSID_STR}"),
            );
            for iid in [
                IID_ITERMINAL_HANDOFF3_STR,
                IID_ITERMINAL_HANDOFF2_STR,
                IID_ITERMINAL_HANDOFF_STR,
            ] {
                let ps_key = format!(r"Software\Classes\Interface\{iid}\ProxyStubClsid32");
                if reg_read_string(HKEY_CURRENT_USER, &ps_key, "").is_some_and(|v| {
                    v.trim()
                        .eq_ignore_ascii_case(OPENCONSOLE_PROXY_STUB_CLSID_STR)
                }) {
                    reg_delete_tree(HKEY_CURRENT_USER, &format!(r"Software\Classes\Interface\{iid}"));
                }
            }
        }
    }

    fn write_logo_png(path: &Path, size: u32) -> Result<()> {
        let bmp = generate_tray_icon_bitmap(size)
            .ok_or_else(|| WinError::DefaultTerminal("生成应用图标失败".into()))?;
        let png = ClipboardImage::from_bitmap(&bmp)
            .ok_or_else(|| WinError::DefaultTerminal("编码应用图标失败".into()))?
            .into_png();
        fs::write(path, png)?;
        Ok(())
    }

    fn run_hidden_powershell(script: &str) -> std::result::Result<(), String> {
        // Wrap in try/catch + `-OutputFormat Text` so stderr never emits `#< CLIXML` noise.
        let wrapped = format!(
            "try {{ $ErrorActionPreference = 'Stop'; {script} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}"
        );
        // UTF-16LE Base64 `-EncodedCommand` avoids all quoting & GBK codepage issues in PS 5.1.
        let utf16_bytes: Vec<u8> = wrapped
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let encoded = base64_encode(&utf16_bytes);

        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-OutputFormat",
                "Text",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &encoded,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("启动 PowerShell 失败: {e}"))?;

        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("#< CLIXML"))
                .unwrap_or("执行失败");
            Err(detail.to_string())
        }
    }

    fn ps_single_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "''"))
    }

    fn base64_encode(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        let (chunks, rem) = input.as_chunks::<3>();
        for &[a, b, c] in chunks {
            let n = (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push(TABLE[(n & 0x3F) as usize] as char);
        }
        match rem {
            [a] => {
                let n = u32::from(*a) << 16;
                out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
                out.push('=');
                out.push('=');
            }
            [a, b] => {
                let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
                out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
                out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
                out.push('=');
            }
            _ => {}
        }
        out
    }

    fn staged_external_manifest_path(staging_root: &Path) -> PathBuf {
        staging_root.join(STAGED_EXTERNAL_MANIFEST_FILE)
    }

    fn path_eq_ci(a: &Path, b: &Path) -> bool {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }

    fn contains_path_ci(list: &[PathBuf], candidate: &Path) -> bool {
        list.iter().any(|p| path_eq_ci(p, candidate))
    }

    /// Best-effort stage `OpenConsoleProxy.dll` and `Assets/*.png` into `exe_dir`
    /// (`-ExternalLocation`) because WinRT `Package.Logo` and `AppInfo.DisplayInfo.GetLogo`
    /// resolve relative asset paths against `EffectiveExternalPath` at runtime.
    ///
    /// Tracks only files/directories created by LovelyShell in `staged_external.json`. If
    /// `exe_dir` is read-only (e.g. `Program Files`), degrades gracefully without failing.
    fn stage_external_assets(
        staging_root: &Path,
        exe_dir: &Path,
        staged_proxy: Option<&Path>,
    ) -> bool {
        let manifest_path = staged_external_manifest_path(staging_root);
        let prior: Option<StagedExternalFiles> = fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());

        let mut tracked = match prior {
            Some(prev) if path_eq_ci(&prev.external_dir, exe_dir) => prev,
            Some(_) => {
                cleanup_staged_external_files(staging_root);
                StagedExternalFiles {
                    external_dir: exe_dir.to_path_buf(),
                    created_files: Vec::new(),
                    created_dirs: Vec::new(),
                }
            }
            None => StagedExternalFiles {
                external_dir: exe_dir.to_path_buf(),
                created_files: Vec::new(),
                created_dirs: Vec::new(),
            },
        };

        // 1. Copy `OpenConsoleProxy.dll` into `exe_dir` if writable and either missing or owned.
        let ext_proxy = exe_dir.join("OpenConsoleProxy.dll");
        if let Some(src_proxy) = staged_proxy {
            let proxy_owned = contains_path_ci(&tracked.created_files, &ext_proxy);
            let proxy_existed = ext_proxy.exists();
            if (!proxy_existed || proxy_owned) && fs::copy(src_proxy, &ext_proxy).is_ok() && !proxy_owned {
                tracked.created_files.push(ext_proxy.clone());
            }
        }

        // 2. Stage `Assets/*.png` into `exe_dir\Assets\` so `AppInfo.DisplayInfo.GetLogo` resolves.
        let ext_assets_dir = exe_dir.join("Assets");
        let dir_owned = contains_path_ci(&tracked.created_dirs, &ext_assets_dir);
        let dir_existed = ext_assets_dir.is_dir();
        if fs::create_dir_all(&ext_assets_dir).is_ok() {
            if !dir_existed && !dir_owned {
                tracked.created_dirs.push(ext_assets_dir.clone());
            }
            let src_assets_dir = staging_root.join("Assets");
            for &(file_name, _) in LOGO_ASSET_SPECS {
                let src = src_assets_dir.join(file_name);
                if !src.is_file() {
                    continue;
                }
                let dst = ext_assets_dir.join(file_name);
                let file_owned = contains_path_ci(&tracked.created_files, &dst);
                let file_existed = dst.exists();
                if (!file_existed || file_owned) && fs::copy(&src, &dst).is_ok() && !file_owned {
                    tracked.created_files.push(dst);
                }
            }
        }

        if tracked.created_files.is_empty() && tracked.created_dirs.is_empty() {
            let _ = fs::remove_file(&manifest_path);
        } else if let Ok(json) = serde_json::to_string_pretty(&tracked) {
            let _ = fs::write(&manifest_path, json);
        }

        ext_proxy.is_file()
    }

    /// Clean up only the files and (now-empty) directories recorded in `staged_external.json`.
    fn cleanup_staged_external_files(staging_root: &Path) {
        let manifest_path = staged_external_manifest_path(staging_root);
        let Ok(raw) = fs::read_to_string(&manifest_path) else {
            return;
        };
        if let Ok(tracked) = serde_json::from_str::<StagedExternalFiles>(&raw) {
            for file in &tracked.created_files {
                let _ = fs::remove_file(file);
            }
            // Non-recursive `remove_dir` removes only completely empty directories we created,
            // guaranteeing we never disturb unrelated user or installer files.
            for dir in tracked.created_dirs.iter().rev() {
                let _ = fs::remove_dir(dir);
            }
        }
        let _ = fs::remove_file(&manifest_path);
    }

    pub fn register_sparse_package(exe_path: &Path) -> Result<()> {
        if !exe_path.is_file() {
            return Err(WinError::DefaultTerminal("程序路径无效".into()));
        }
        if !is_developer_mode_enabled() {
            return Err(WinError::DefaultTerminal(
                "需开启 Windows 开发者模式后注册到系统列表".into(),
            ));
        }
        let console_info = discover_console_host().ok_or_else(|| {
            WinError::DefaultTerminal("未检测到 Windows Terminal 控制台组件".into())
        })?;
        let exe_dir = exe_path
            .parent()
            .ok_or_else(|| WinError::DefaultTerminal("程序目录无效".into()))?;
        let exe_name = exe_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| WinError::DefaultTerminal("程序文件名无效".into()))?;

        let staged_proxy = stage_proxy_dll(&console_info)?;
        register_hkcu_com_and_proxy(exe_path, &staged_proxy)?;

        // Prepare Sparse Package staging directory (`Assets/*.png`, `Public/`, `AppxManifest.xml`).
        let dir = staging_dir();
        let assets_dir = dir.join("Assets");
        let public_dir = dir.join("Public");
        fs::create_dir_all(&assets_dir)?;
        fs::create_dir_all(&public_dir)?;

        for &(file_name, size) in LOGO_ASSET_SPECS {
            write_logo_png(&assets_dir.join(file_name), size)?;
        }

        // Copy `OpenConsoleProxy.dll` and `Assets/*.png` into `exe_dir` (`-ExternalLocation`)
        // when writable so both `<com:ProxyStub>` and WinRT `AppInfo.DisplayInfo.GetLogo` resolve
        // at runtime; if read-only (e.g. Program Files), fall back cleanly without failing.
        let include_com_interface = stage_external_assets(&dir, exe_dir, Some(&staged_proxy));

        let version_quad = format_appx_version_quad(CURRENT_VERSION);
        let manifest_xml = build_sparse_appx_manifest(
            exe_name,
            &console_info.console_clsid,
            &version_quad,
            include_com_interface,
        );
        let manifest_path = dir.join("AppxManifest.xml");
        fs::write(&manifest_path, manifest_xml.as_bytes())?;

        // Remove any prior registration first so relocating portable `lovelyshell.exe` to a new
        // `-ExternalLocation` never fails with `0x80073D0B` ("already installed with a different
        // external location").
        let script = format!(
            "Get-AppxPackage -Name {} | Remove-AppxPackage; Add-AppxPackage -Register {} -ExternalLocation {}",
            ps_single_quote(SPARSE_PACKAGE_NAME),
            ps_single_quote(&manifest_path.to_string_lossy()),
            ps_single_quote(&exe_dir.to_string_lossy()),
        );
        run_hidden_powershell(&script).map_err(|err| {
            WinError::DefaultTerminal(format!("注册系统包失败: {err}"))
        })?;
        Ok(())
    }

    pub fn unregister_sparse_package() -> Result<()> {
        let (con, term) = read_startup_delegation();
        if is_lovelyshell_active_pair(con.as_deref(), term.as_deref()) {
            let _ = restore_default_terminal();
        }

        if is_sparse_package_registered() {
            let script = format!(
                "Get-AppxPackage -Name {} | Remove-AppxPackage",
                ps_single_quote(SPARSE_PACKAGE_NAME),
            );
            run_hidden_powershell(&script).map_err(|err| {
                WinError::DefaultTerminal(format!("注销系统包失败: {err}"))
            })?;
        }

        cleanup_staged_external_files(&staging_dir());
        unregister_hkcu_com_and_proxy();
        Ok(())
    }

    pub fn set_as_default_terminal(exe_path: &Path) -> Result<()> {
        if !exe_path.is_file() {
            return Err(WinError::DefaultTerminal("程序路径无效".into()));
        }
        let console_info = discover_console_host().ok_or_else(|| {
            WinError::DefaultTerminal("未检测到 Windows Terminal 控制台组件".into())
        })?;
        let staged_proxy = stage_proxy_dll(&console_info)?;
        register_hkcu_com_and_proxy(exe_path, &staged_proxy)?;

        // Back up prior startup delegation values only when LovelyShell is not already active.
        let (cur_con, cur_term) = read_startup_delegation();
        if !is_lovelyshell_active_pair(cur_con.as_deref(), cur_term.as_deref()) {
            let backup = StartupDelegationBackup {
                delegation_console: cur_con,
                delegation_terminal: cur_term,
            };
            let backup_path = startup_backup_path();
            if let Some(parent) = backup_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(&backup) {
                let _ = fs::write(&backup_path, json);
            }
        }

        reg_write_string(
            HKEY_CURRENT_USER,
            STARTUP_KEY,
            "DelegationConsole",
            &console_info.console_clsid,
        )?;
        reg_write_string(
            HKEY_CURRENT_USER,
            STARTUP_KEY,
            "DelegationTerminal",
            LOVELYSHELL_TERMINAL_CLSID_STR,
        )?;
        Ok(())
    }

    pub fn restore_default_terminal() -> Result<()> {
        let backup_path = startup_backup_path();
        let backup: Option<StartupDelegationBackup> = fs::read_to_string(&backup_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let (cur_con, cur_term) = read_startup_delegation();
        if backup.is_none()
            && !is_lovelyshell_active_pair(cur_con.as_deref(), cur_term.as_deref())
        {
            // Already delegated to another terminal (or system default) with no pending backup;
            // keep the user's current choice untouched so repeated restores are idempotent.
            return Ok(());
        }
        let (restore_con, restore_term) = resolve_restore_delegation_values(backup.as_ref());

        match restore_con {
            Some(v) => reg_write_string(HKEY_CURRENT_USER, STARTUP_KEY, "DelegationConsole", &v)?,
            None => reg_delete_value(HKEY_CURRENT_USER, STARTUP_KEY, "DelegationConsole"),
        }
        match restore_term {
            Some(v) => {
                reg_write_string(HKEY_CURRENT_USER, STARTUP_KEY, "DelegationTerminal", &v)?
            }
            None => reg_delete_value(HKEY_CURRENT_USER, STARTUP_KEY, "DelegationTerminal"),
        }
        let _ = fs::remove_file(&backup_path);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Win32 Handle & BSTR Helpers
    // -----------------------------------------------------------------------

    fn is_valid_win_handle(h: HANDLE) -> bool {
        !h.is_null() && h != INVALID_HANDLE_VALUE
    }

    fn dup_handle_in_current_process(h: HANDLE) -> Result<OwnedHandle> {
        if !is_valid_win_handle(h) {
            return Err(WinError::DefaultTerminal("无效的系统句柄".into()));
        }
        let mut out: HANDLE = std::ptr::null_mut();
        // SAFETY: Duplicates a valid handle within the current process.
        let ok = unsafe {
            let cur = GetCurrentProcess();
            DuplicateHandle(cur, h, cur, &mut out, 0, 0, DUPLICATE_SAME_ACCESS)
        };
        if ok == 0 || !is_valid_win_handle(out) {
            return Err(WinError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: `out` is a freshly owned kernel handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(out as RawHandle) })
    }

    fn dup_handle_to_target(src: HANDLE, target_proc: HANDLE) -> Result<u64> {
        let mut remote: HANDLE = std::ptr::null_mut();
        // SAFETY: Duplicates `src` from current process into `target_proc`.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                src,
                target_proc,
                &mut remote,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 || !is_valid_win_handle(remote) {
            return Err(WinError::Io(std::io::Error::last_os_error()));
        }
        Ok(remote as usize as u64)
    }

    fn close_remote_handle(target_proc: HANDLE, remote_val: u64) {
        let remote = remote_val as usize as HANDLE;
        if is_valid_win_handle(remote) {
            // SAFETY: Best-effort cleanup of a remote handle duplicated into `target_proc` on error.
            unsafe {
                let _ = DuplicateHandle(
                    target_proc,
                    remote,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                    0,
                    DUPLICATE_CLOSE_SOURCE,
                );
            }
        }
    }

    fn create_anonymous_pipe(buf_size: u32) -> Result<(OwnedHandle, OwnedHandle)> {
        let mut read_h: HANDLE = std::ptr::null_mut();
        let mut write_h: HANDLE = std::ptr::null_mut();
        // SAFETY: Creates an anonymous Win32 pipe pair.
        let ok = unsafe { CreatePipe(&mut read_h, &mut write_h, std::ptr::null(), buf_size) };
        if ok == 0 {
            return Err(WinError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: Both handles are freshly created valid pipe handles.
        let r = unsafe { OwnedHandle::from_raw_handle(read_h as RawHandle) };
        let w = unsafe { OwnedHandle::from_raw_handle(write_h as RawHandle) };
        Ok((r, w))
    }

    unsafe fn bstr_to_option_string(bstr: *const u16) -> Option<String> {
        if bstr.is_null() {
            return None;
        }
        // SAFETY: Caller guarantees `bstr` is a valid COM BSTR pointer.
        let len = unsafe { SysStringLen(bstr) } as usize;
        if len == 0 {
            return None;
        }
        // SAFETY: `bstr` points to `len` readable UTF-16 code units.
        let slice = unsafe { std::slice::from_raw_parts(bstr, len) };
        let s = String::from_utf16_lossy(slice);
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    // -----------------------------------------------------------------------
    // COM Server (`IClassFactory` + `ITerminalHandoff3` / `2` / `1`)
    // -----------------------------------------------------------------------

    type HandoffSink = Arc<dyn Fn(IncomingHandoff) -> Result<()> + Send + Sync>;

    #[repr(C)]
    pub(crate) struct ITerminalHandoff3Vtbl {
        pub query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        pub release: unsafe extern "system" fn(*mut c_void) -> u32,
        pub establish_pty_handoff: unsafe extern "system" fn(
            *mut c_void,
            *mut HANDLE,
            *mut HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            *const TerminalStartupInfo,
        ) -> HRESULT,
    }

    #[repr(C)]
    pub(crate) struct ITerminalHandoff2Vtbl {
        pub query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        pub release: unsafe extern "system" fn(*mut c_void) -> u32,
        pub establish_pty_handoff: unsafe extern "system" fn(
            *mut c_void,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            TerminalStartupInfo,
        ) -> HRESULT,
    }

    #[repr(C)]
    pub(crate) struct ITerminalHandoffVtbl {
        pub query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        pub release: unsafe extern "system" fn(*mut c_void) -> u32,
        pub establish_pty_handoff: unsafe extern "system" fn(
            *mut c_void,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
            HANDLE,
        ) -> HRESULT,
    }

    #[repr(C)]
    pub(crate) struct IClassFactoryVtbl {
        pub query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        pub release: unsafe extern "system" fn(*mut c_void) -> u32,
        pub create_instance: unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *const GUID,
            *mut *mut c_void,
        ) -> HRESULT,
        pub lock_server: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
    }

    #[repr(C)]
    pub(crate) struct HandoffComObject {
        vtbl_v3: *const ITerminalHandoff3Vtbl,
        vtbl_v2: *const ITerminalHandoff2Vtbl,
        vtbl_v1: *const ITerminalHandoffVtbl,
        ref_count: AtomicU32,
        sink: HandoffSink,
    }

    static HANDOFF_V3_VTBL: ITerminalHandoff3Vtbl = ITerminalHandoff3Vtbl {
        query_interface: v3_qi,
        add_ref: v3_add_ref,
        release: v3_release,
        establish_pty_handoff: v3_establish,
    };

    static HANDOFF_V2_VTBL: ITerminalHandoff2Vtbl = ITerminalHandoff2Vtbl {
        query_interface: v2_qi,
        add_ref: v2_add_ref,
        release: v2_release,
        establish_pty_handoff: v2_establish,
    };

    static HANDOFF_V1_VTBL: ITerminalHandoffVtbl = ITerminalHandoffVtbl {
        query_interface: v1_qi,
        add_ref: v1_add_ref,
        release: v1_release,
        establish_pty_handoff: v1_establish,
    };

    impl HandoffComObject {
        fn new_raw(sink: HandoffSink) -> *mut Self {
            Box::into_raw(Box::new(Self {
                vtbl_v3: &HANDOFF_V3_VTBL,
                vtbl_v2: &HANDOFF_V2_VTBL,
                vtbl_v1: &HANDOFF_V1_VTBL,
                ref_count: AtomicU32::new(1),
                sink,
            }))
        }

        unsafe fn qi_impl(obj: *mut Self, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
            if ppv.is_null() {
                return E_POINTER;
            }
            // SAFETY: `ppv` is non-null.
            unsafe { *ppv = std::ptr::null_mut() };
            if riid.is_null() {
                return E_INVALIDARG;
            }
            // SAFETY: `riid` and `obj` are valid COM pointers.
            let iid = unsafe { &*riid };
            let ptr = if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_ITERMINAL_HANDOFF3) {
                unsafe { (&raw mut (*obj).vtbl_v3).cast::<c_void>() }
            } else if guid_eq(iid, &IID_ITERMINAL_HANDOFF2) {
                unsafe { (&raw mut (*obj).vtbl_v2).cast::<c_void>() }
            } else if guid_eq(iid, &IID_ITERMINAL_HANDOFF) {
                unsafe { (&raw mut (*obj).vtbl_v1).cast::<c_void>() }
            } else {
                return E_NOINTERFACE;
            };
            // SAFETY: Valid COM reference increment and out-pointer write.
            unsafe {
                (*obj).ref_count.fetch_add(1, Ordering::Relaxed);
                *ppv = ptr;
            }
            S_OK
        }

        unsafe fn add_ref_impl(obj: *mut Self) -> u32 {
            // SAFETY: `obj` is live while reference count > 0.
            unsafe { (*obj).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
        }

        unsafe fn release_impl(obj: *mut Self) -> u32 {
            // SAFETY: Standard atomic COM release with Acquire fence before drop.
            let prev = unsafe { (*obj).ref_count.fetch_sub(1, Ordering::Release) };
            let remaining = prev.saturating_sub(1);
            if remaining == 0 {
                std::sync::atomic::fence(Ordering::Acquire);
                unsafe { drop(Box::from_raw(obj)) };
            }
            remaining
        }
    }

    unsafe extern "system" fn v3_qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        unsafe { HandoffComObject::qi_impl(this.cast::<HandoffComObject>(), riid, ppv) }
    }

    unsafe extern "system" fn v3_add_ref(this: *mut c_void) -> u32 {
        unsafe { HandoffComObject::add_ref_impl(this.cast::<HandoffComObject>()) }
    }

    unsafe extern "system" fn v3_release(this: *mut c_void) -> u32 {
        unsafe { HandoffComObject::release_impl(this.cast::<HandoffComObject>()) }
    }

    unsafe extern "system" fn v3_establish(
        this: *mut c_void,
        in_pipe: *mut HANDLE,
        out_pipe: *mut HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
        startup_info: *const TerminalStartupInfo,
    ) -> HRESULT {
        if in_pipe.is_null() || out_pipe.is_null() {
            return E_POINTER;
        }
        unsafe {
            *in_pipe = std::ptr::null_mut();
            *out_pipe = std::ptr::null_mut();
        }
        if !is_valid_win_handle(signal) || !is_valid_win_handle(reference) {
            return E_INVALIDARG;
        }

        let res = (|| -> Result<(OwnedHandle, OwnedHandle)> {
            let (conpty_in_read, term_in_write) = create_anonymous_pipe(CONPTY_PIPE_BUFFER_SIZE)?;
            let (term_out_read, conpty_out_write) = create_anonymous_pipe(CONPTY_PIPE_BUFFER_SIZE)?;
            let owned_signal = dup_handle_in_current_process(signal)?;
            let owned_ref = dup_handle_in_current_process(reference)?;
            let owned_server = is_valid_win_handle(server)
                .then(|| dup_handle_in_current_process(server))
                .transpose()?;
            let owned_client = is_valid_win_handle(client)
                .then(|| dup_handle_in_current_process(client))
                .transpose()?;

            let info_ref = (!startup_info.is_null()).then(|| unsafe { &*startup_info });
            let title = info_ref.and_then(|i| unsafe { bstr_to_option_string(i.psz_title) });
            let (cols, rows) = dims_from_startup_info(info_ref);

            let handoff = IncomingHandoff {
                term_in_write: File::from(term_in_write),
                term_out_read: File::from(term_out_read),
                signal_write: File::from(owned_signal),
                reference: owned_ref,
                server_proc: owned_server,
                client_proc: owned_client,
                title,
                cols,
                rows,
            };

            let obj = unsafe { &*this.cast::<HandoffComObject>() };
            (obj.sink)(handoff)?;
            Ok((conpty_in_read, conpty_out_write))
        })();

        match res {
            Ok((conpty_in_read, conpty_out_write)) => {
                unsafe {
                    *in_pipe = conpty_in_read.into_raw_handle() as HANDLE;
                    *out_pipe = conpty_out_write.into_raw_handle() as HANDLE;
                }
                S_OK
            }
            Err(err) => {
                tracing::warn!(error = %err, "ITerminalHandoff3::EstablishPtyHandoff failed");
                E_FAIL
            }
        }
    }

    unsafe fn recover_from_v2(this: *mut c_void) -> *mut HandoffComObject {
        unsafe {
            this.cast::<u8>()
                .sub(offset_of!(HandoffComObject, vtbl_v2))
                .cast::<HandoffComObject>()
        }
    }

    unsafe fn recover_from_v1(this: *mut c_void) -> *mut HandoffComObject {
        unsafe {
            this.cast::<u8>()
                .sub(offset_of!(HandoffComObject, vtbl_v1))
                .cast::<HandoffComObject>()
        }
    }

    unsafe extern "system" fn v2_qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        unsafe { HandoffComObject::qi_impl(recover_from_v2(this), riid, ppv) }
    }

    unsafe extern "system" fn v2_add_ref(this: *mut c_void) -> u32 {
        unsafe { HandoffComObject::add_ref_impl(recover_from_v2(this)) }
    }

    unsafe extern "system" fn v2_release(this: *mut c_void) -> u32 {
        unsafe { HandoffComObject::release_impl(recover_from_v2(this)) }
    }

    unsafe extern "system" fn v2_establish(
        this: *mut c_void,
        in_handle: HANDLE,
        out_handle: HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
        startup_info: TerminalStartupInfo,
    ) -> HRESULT {
        unsafe {
            establish_legacy_v1_v2(
                recover_from_v2(this),
                in_handle,
                out_handle,
                signal,
                reference,
                server,
                client,
                Some(&startup_info),
            )
        }
    }

    unsafe extern "system" fn v1_qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        unsafe { HandoffComObject::qi_impl(recover_from_v1(this), riid, ppv) }
    }

    unsafe extern "system" fn v1_add_ref(this: *mut c_void) -> u32 {
        unsafe { HandoffComObject::add_ref_impl(recover_from_v1(this)) }
    }

    unsafe extern "system" fn v1_release(this: *mut c_void) -> u32 {
        unsafe { HandoffComObject::release_impl(recover_from_v1(this)) }
    }

    unsafe extern "system" fn v1_establish(
        this: *mut c_void,
        in_handle: HANDLE,
        out_handle: HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
    ) -> HRESULT {
        unsafe {
            establish_legacy_v1_v2(
                recover_from_v1(this),
                in_handle,
                out_handle,
                signal,
                reference,
                server,
                client,
                None,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn establish_legacy_v1_v2(
        obj: *mut HandoffComObject,
        in_handle: HANDLE,
        out_handle: HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
        startup_info: Option<&TerminalStartupInfo>,
    ) -> HRESULT {
        if !is_valid_win_handle(in_handle)
            || !is_valid_win_handle(out_handle)
            || !is_valid_win_handle(signal)
            || !is_valid_win_handle(reference)
        {
            return E_INVALIDARG;
        }
        let res = (|| -> Result<()> {
            // In legacy ITerminalHandoff / ITerminalHandoff2:
            // `in_handle` is what the terminal reads from; `out_handle` is what it writes to.
            let owned_out_read = dup_handle_in_current_process(in_handle)?;
            let owned_in_write = dup_handle_in_current_process(out_handle)?;
            let owned_signal = dup_handle_in_current_process(signal)?;
            let owned_ref = dup_handle_in_current_process(reference)?;
            let owned_server = is_valid_win_handle(server)
                .then(|| dup_handle_in_current_process(server))
                .transpose()?;
            let owned_client = is_valid_win_handle(client)
                .then(|| dup_handle_in_current_process(client))
                .transpose()?;

            let title = startup_info.and_then(|i| unsafe { bstr_to_option_string(i.psz_title) });
            let (cols, rows) = dims_from_startup_info(startup_info);

            let handoff = IncomingHandoff {
                term_in_write: File::from(owned_in_write),
                term_out_read: File::from(owned_out_read),
                signal_write: File::from(owned_signal),
                reference: owned_ref,
                server_proc: owned_server,
                client_proc: owned_client,
                title,
                cols,
                rows,
            };
            let obj_ref = unsafe { &*obj };
            (obj_ref.sink)(handoff)
        })();
        match res {
            Ok(()) => S_OK,
            Err(err) => {
                tracing::warn!(error = %err, "legacy ITerminalHandoff::EstablishPtyHandoff failed");
                E_FAIL
            }
        }
    }

    #[repr(C)]
    pub(crate) struct HandoffClassFactory {
        vtbl: *const IClassFactoryVtbl,
        ref_count: AtomicU32,
        sink: HandoffSink,
    }

    static CLASS_FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
        query_interface: cf_qi,
        add_ref: cf_add_ref,
        release: cf_release,
        create_instance: cf_create_instance,
        lock_server: cf_lock_server,
    };

    impl HandoffClassFactory {
        pub(crate) fn new_raw(sink: HandoffSink) -> *mut Self {
            Box::into_raw(Box::new(Self {
                vtbl: &CLASS_FACTORY_VTBL,
                ref_count: AtomicU32::new(1),
                sink,
            }))
        }
    }

    unsafe extern "system" fn cf_qi(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe { *ppv = std::ptr::null_mut() };
        if riid.is_null() {
            return E_INVALIDARG;
        }
        let iid = unsafe { &*riid };
        if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_ICLASSFACTORY) {
            let cf = this.cast::<HandoffClassFactory>();
            unsafe {
                (*cf).ref_count.fetch_add(1, Ordering::Relaxed);
                *ppv = this;
            }
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn cf_add_ref(this: *mut c_void) -> u32 {
        let cf = this.cast::<HandoffClassFactory>();
        unsafe { (*cf).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn cf_release(this: *mut c_void) -> u32 {
        let cf = this.cast::<HandoffClassFactory>();
        let prev = unsafe { (*cf).ref_count.fetch_sub(1, Ordering::Release) };
        let rem = prev.saturating_sub(1);
        if rem == 0 {
            std::sync::atomic::fence(Ordering::Acquire);
            unsafe { drop(Box::from_raw(cf)) };
        }
        rem
    }

    unsafe extern "system" fn cf_create_instance(
        this: *mut c_void,
        outer: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe { *ppv = std::ptr::null_mut() };
        if !outer.is_null() {
            return CLASS_E_NOAGGREGATION;
        }
        let cf = unsafe { &*this.cast::<HandoffClassFactory>() };
        let obj = HandoffComObject::new_raw(Arc::clone(&cf.sink));
        let hr = unsafe { HandoffComObject::qi_impl(obj, riid, ppv) };
        // Balance initial ref_count=1 from `new_raw`.
        unsafe { HandoffComObject::release_impl(obj) };
        hr
    }

    unsafe extern "system" fn cf_lock_server(_this: *mut c_void, _flock: BOOL) -> HRESULT {
        S_OK
    }

    // -----------------------------------------------------------------------
    // Named Pipe IPC for Cross-Process ConPTY Handle Transfer
    // -----------------------------------------------------------------------

    /// Background Named Pipe server run by the primary `LovelyApp` process to receive ConPTY
    /// handoffs forwarded by COM-activated `--com-handoff` helper instances.
    pub struct HandoffPipeServer {
        pipe_name: String,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl HandoffPipeServer {
        /// Start listening on the default per-user handoff Named Pipe.
        pub fn start(on_handoff: impl Fn(IncomingHandoff) + Send + 'static) -> Result<Self> {
            Self::start_named(default_handoff_pipe_name(), on_handoff)
        }

        /// Start listening on an explicit Named Pipe path (useful for deterministic tests).
        pub fn start_named(
            pipe_name: impl Into<String>,
            on_handoff: impl Fn(IncomingHandoff) + Send + 'static,
        ) -> Result<Self> {
            let pipe_name = pipe_name.into();
            let first = create_server_pipe(&pipe_name, true)?;
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = Arc::clone(&stop);
            let name_bg = pipe_name.clone();

            let join = thread::Builder::new()
                .name("lovely-handoff-pipe".into())
                .spawn(move || {
                    serve_handoff_pipe(first, &name_bg, &stop_bg, &on_handoff);
                })?;

            Ok(Self {
                pipe_name,
                stop,
                join: Some(join),
            })
        }

        pub fn pipe_name(&self) -> &str {
            &self.pipe_name
        }
    }

    impl Drop for HandoffPipeServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            // Poke the blocking `ConnectNamedPipe` call so the server thread exits immediately.
            for _ in 0..8 {
                if OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&self.pipe_name)
                    .is_ok()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    fn create_server_pipe(pipe_name: &str, first: bool) -> Result<OwnedHandle> {
        let name_w = to_wide(pipe_name);
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: Valid NUL-terminated pipe name with local-only client restriction.
        let handle = unsafe {
            CreateNamedPipeW(
                name_w.as_ptr(),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                16,
                16 * 1024,
                16 * 1024,
                0,
                std::ptr::null(),
            )
        };
        if !is_valid_win_handle(handle) {
            return Err(WinError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: Freshly created pipe server handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
    }

    fn serve_handoff_pipe(
        first: OwnedHandle,
        pipe_name: &str,
        stop: &AtomicBool,
        on_handoff: &dyn Fn(IncomingHandoff),
    ) {
        let mut next = Some(first);
        while !stop.load(Ordering::Acquire) {
            let pipe_handle = match next.take() {
                Some(h) => h,
                None => match create_server_pipe(pipe_name, false) {
                    Ok(h) => h,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                },
            };
            if stop.load(Ordering::Acquire) {
                break;
            }

            let raw = pipe_handle.as_raw_handle() as HANDLE;
            // SAFETY: Synchronous `ConnectNamedPipe` on owned handle; woken by Drop poke.
            let connected = unsafe { ConnectNamedPipe(raw, std::ptr::null_mut()) };
            if connected == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
                continue;
            }
            if stop.load(Ordering::Acquire) {
                break;
            }

            // Pre-create the next listening pipe instance before handling this client so
            // back-to-back handoffs never hit `ERROR_FILE_NOT_FOUND` and Drop pokes always land.
            if !stop.load(Ordering::Acquire) {
                next = create_server_pipe(pipe_name, false).ok();
            }

            let mut file = File::from(pipe_handle);
            let mut len_buf = [0u8; 4];
            if file.read_exact(&mut len_buf).is_err() {
                continue;
            }
            let body_len = u32::from_le_bytes(len_buf) as usize;
            if body_len == 0 || body_len > MAX_HANDOFF_PAYLOAD_BYTES {
                continue;
            }
            let mut body = vec![0u8; body_len];
            if file.read_exact(&mut body).is_err() {
                continue;
            }
            let Ok(payload) = serde_json::from_slice::<HandoffPipePayload>(&body) else {
                continue;
            };

            // SAFETY: All non-null handle values in `payload` were freshly duplicated into this
            // process by the sender via `DuplicateHandle(..., DUPLICATE_SAME_ACCESS)`.
            let handoff = unsafe {
                let to_owned = |v: u64| -> Option<OwnedHandle> {
                    let h = v as usize as HANDLE;
                    is_valid_win_handle(h).then(|| OwnedHandle::from_raw_handle(h as RawHandle))
                };
                let (Some(in_w), Some(out_r), Some(sig_w), Some(ref_h)) = (
                    to_owned(payload.term_in_write),
                    to_owned(payload.term_out_read),
                    to_owned(payload.signal_write),
                    to_owned(payload.reference),
                ) else {
                    continue;
                };
                IncomingHandoff {
                    term_in_write: File::from(in_w),
                    term_out_read: File::from(out_r),
                    signal_write: File::from(sig_w),
                    reference: ref_h,
                    server_proc: payload.server_proc.and_then(to_owned),
                    client_proc: payload.client_proc.and_then(to_owned),
                    title: payload.title,
                    cols: payload.cols.max(2),
                    rows: payload.rows.max(1),
                }
            };

            let _ = file.write_all(&[PIPE_ACK_BYTE]);
            let _ = file.flush();
            on_handoff(handoff);
        }
    }

    /// Attempt to forward `handoff` to an already-running primary instance listening on `pipe_name`.
    ///
    /// Returns `Ok(true)` if forwarded and acknowledged, or `Ok(false)` if no primary server is
    /// listening (caller should launch primary cold-start with `handoff`).
    pub fn forward_handoff_to_pipe(
        pipe_name: &str,
        handoff: IncomingHandoff,
    ) -> std::result::Result<(), IncomingHandoff> {
        let deadline = Instant::now() + Duration::from_millis(1200);
        let mut pipe_file = loop {
            match OpenOptions::new().read(true).write(true).open(pipe_name) {
                Ok(f) => break f,
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    if Instant::now() >= deadline {
                        return Err(handoff);
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err(handoff),
            }
        };

        let mut server_pid: u32 = 0;
        let pipe_raw = pipe_file.as_raw_handle() as HANDLE;
        // SAFETY: Valid client Named Pipe handle.
        if unsafe { GetNamedPipeServerProcessId(pipe_raw, &mut server_pid) } == 0
            || server_pid == 0
        {
            return Err(handoff);
        }
        // SAFETY: Allows the running primary window to raise itself to the foreground.
        unsafe {
            let _ = AllowSetForegroundWindow(server_pid);
        }

        // SAFETY: Open target primary process strictly with `PROCESS_DUP_HANDLE`.
        let target_proc = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, server_pid) };
        if !is_valid_win_handle(target_proc) {
            return Err(handoff);
        }
        let target_proc_guard =
            unsafe { OwnedHandle::from_raw_handle(target_proc as RawHandle) };
        let target_h = target_proc_guard.as_raw_handle() as HANDLE;

        let mut remote_handles: Vec<u64> = Vec::with_capacity(6);
        let dup = |h: RawHandle, list: &mut Vec<u64>| -> Result<u64> {
            let val = dup_handle_to_target(h as HANDLE, target_h)?;
            list.push(val);
            Ok(val)
        };

        let payload = (|| -> Result<HandoffPipePayload> {
            let term_in_write = dup(handoff.term_in_write.as_raw_handle(), &mut remote_handles)?;
            let term_out_read = dup(handoff.term_out_read.as_raw_handle(), &mut remote_handles)?;
            let signal_write = dup(handoff.signal_write.as_raw_handle(), &mut remote_handles)?;
            let reference = dup(handoff.reference.as_raw_handle(), &mut remote_handles)?;
            let server_proc = handoff
                .server_proc
                .as_ref()
                .map(|h| dup(h.as_raw_handle(), &mut remote_handles))
                .transpose()?;
            let client_proc = handoff
                .client_proc
                .as_ref()
                .map(|h| dup(h.as_raw_handle(), &mut remote_handles))
                .transpose()?;
            Ok(HandoffPipePayload {
                term_in_write,
                term_out_read,
                signal_write,
                reference,
                server_proc,
                client_proc,
                title: handoff.title.clone(),
                cols: handoff.cols,
                rows: handoff.rows,
            })
        })();

        let Ok(payload) = payload else {
            for r in remote_handles {
                close_remote_handle(target_h, r);
            }
            return Err(handoff);
        };

        let Ok(json) = serde_json::to_vec(&payload) else {
            for r in remote_handles {
                close_remote_handle(target_h, r);
            }
            return Err(handoff);
        };

        let len_bytes = (json.len() as u32).to_le_bytes();
        let mut ack = [0u8; 1];
        let sent_ok = pipe_file.write_all(&len_bytes).is_ok()
            && pipe_file.write_all(&json).is_ok()
            && pipe_file.flush().is_ok()
            && pipe_file.read_exact(&mut ack).is_ok()
            && ack[0] == PIPE_ACK_BYTE;

        if sent_ok {
            // Local copies drop cleanly; primary owns the duplicated handles.
            drop(handoff);
            Ok(())
        } else {
            for r in remote_handles {
                close_remote_handle(target_h, r);
            }
            Err(handoff)
        }
    }

    // -----------------------------------------------------------------------
    // COM Server Registration Guard & `--com-handoff` Entrypoint
    // -----------------------------------------------------------------------

    type LocalSinkSlot = Arc<Mutex<Option<Box<dyn Fn(IncomingHandoff) + Send + Sync>>>>;

    /// Keeps the background COM MTA `IClassFactory` registration alive for the lifetime of a
    /// promoted cold-start primary instance (or standalone COM server), revoking cleanly on drop.
    pub struct ComServerRegistration {
        stop_tx: Option<mpsc::Sender<()>>,
        join: Option<JoinHandle<()>>,
        local_sink: LocalSinkSlot,
    }

    impl ComServerRegistration {
        /// Attach an in-process delivery callback so subsequent COM handoffs in a promoted primary
        /// instance bypass Named Pipe hops and deliver directly to `LovelyApp`.
        pub fn set_local_sink(&self, cb: impl Fn(IncomingHandoff) + Send + Sync + 'static) {
            *self.local_sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(cb));
        }
    }

    impl Drop for ComServerRegistration {
        fn drop(&mut self) {
            if let Some(tx) = self.stop_tx.take() {
                let _ = tx.send(());
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    enum ComDeliveryEvent {
        ForwardedToPrimary,
        ColdStart(IncomingHandoff),
    }

    /// Entrypoint invoked from `main.rs` **before** `SingleInstanceGuard` whenever
    /// [`is_com_handoff_invocation`] returns `true`.
    ///
    /// - Warm path: forwards incoming ConPTY handles to the already-running primary instance over
    ///   Named Pipe + `DuplicateHandle`, waits briefly for any queued handoffs, then returns
    ///   [`ComHandoffOutcome::ForwardedAndExit`].
    /// - Cold path: returns [`ComHandoffOutcome::LaunchPrimary`] with the received
    ///   [`IncomingHandoff`] and live [`ComServerRegistration`] so the current process launches
    ///   the GUI window immediately with the handed-off terminal as Tab 1.
    pub fn run_com_handoff_entrypoint(
        pipe_name: Option<&str>,
        idle_timeout: Duration,
    ) -> Result<ComHandoffOutcome> {
        let pipe = pipe_name
            .map(str::to_string)
            .unwrap_or_else(default_handoff_pipe_name);
        let local_sink: LocalSinkSlot = Arc::new(Mutex::new(None));
        let local_sink_cb = Arc::clone(&local_sink);
        let (event_tx, event_rx) = mpsc::channel::<ComDeliveryEvent>();
        let cold_claimed = Arc::new(AtomicBool::new(false));
        let cold_claimed_cb = Arc::clone(&cold_claimed);

        let sink: HandoffSink = Arc::new(move |handoff: IncomingHandoff| {
            // 1. If already promoted to primary with a live local callback, deliver in-process.
            {
                let guard = local_sink_cb.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref cb) = *guard {
                    cb(handoff);
                    return Ok(());
                }
            }
            // 2. Try forwarding to an already-running primary instance over Named Pipe.
            match forward_handoff_to_pipe(&pipe, handoff) {
                Ok(()) => {
                    let _ = event_tx.send(ComDeliveryEvent::ForwardedToPrimary);
                    Ok(())
                }
                Err(returned) => {
                    // 3. Cold start: promote this process on the first handoff.
                    if !cold_claimed_cb.swap(true, Ordering::AcqRel) {
                        let _ = event_tx.send(ComDeliveryEvent::ColdStart(returned));
                        Ok(())
                    } else {
                        // Brief retry while the promoted primary initializes UI / local sink / pipe server.
                        let mut cur = returned;
                        for _ in 0..150 {
                            thread::sleep(Duration::from_millis(20));
                            {
                                let guard =
                                    local_sink_cb.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(ref cb) = *guard {
                                    cb(cur);
                                    return Ok(());
                                }
                            }
                            match forward_handoff_to_pipe(&pipe, cur) {
                                Ok(()) => return Ok(()),
                                Err(h) => cur = h,
                            }
                        }
                        Err(WinError::DefaultTerminal("主窗口接管超时".into()))
                    }
                }
            }
        });

        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let join = thread::Builder::new()
            .name("lovely-com-handoff".into())
            .spawn(move || {
                // SAFETY: Initialize COM MTA on dedicated worker thread and register class factory.
                let init_hr =
                    unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
                if init_hr < 0 {
                    let _ = ready_tx.send(Err(WinError::DefaultTerminal(format!(
                        "初始化 COM 失败 (0x{:08X})",
                        init_hr as u32
                    ))));
                    return;
                }

                let factory = HandoffClassFactory::new_raw(sink);
                let mut cookie: u32 = 0;
                // SAFETY: Register our `IClassFactory` for `CLSID_LOVELYSHELL_TERMINAL`.
                let reg_hr = unsafe {
                    CoRegisterClassObject(
                        &CLSID_LOVELYSHELL_TERMINAL,
                        factory.cast::<c_void>(),
                        CLSCTX_LOCAL_SERVER,
                        REGCLS_MULTIPLEUSE as u32,
                        &mut cookie,
                    )
                };
                // Balance initial ref_count=1; COM holds its own reference while registered.
                unsafe { cf_release(factory.cast::<c_void>()) };

                if reg_hr < 0 {
                    let _ = ready_tx.send(Err(WinError::DefaultTerminal(format!(
                        "注册 COM 工厂失败 (0x{:08X})",
                        reg_hr as u32
                    ))));
                    unsafe { CoUninitialize() };
                    return;
                }

                let _ = ready_tx.send(Ok(()));
                // Block MTA thread cleanly until `ComServerRegistration` drops.
                let _ = stop_rx.recv();

                unsafe {
                    let _ = CoRevokeClassObject(cookie);
                    CoUninitialize();
                }
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = join.join();
                return Err(e);
            }
            Err(_) => {
                let _ = join.join();
                return Err(WinError::DefaultTerminal("COM 服务线程异常退出".into()));
            }
        }

        let com_guard = ComServerRegistration {
            stop_tx: Some(stop_tx),
            join: Some(join),
            local_sink,
        };

        let mut forwarded_any = false;
        let first_wait = idle_timeout.max(Duration::from_millis(20));
        let post_forward_wait = Duration::from_millis(450);

        loop {
            let wait = if forwarded_any {
                post_forward_wait
            } else {
                first_wait
            };
            match event_rx.recv_timeout(wait) {
                Ok(ComDeliveryEvent::ForwardedToPrimary) => {
                    forwarded_any = true;
                }
                Ok(ComDeliveryEvent::ColdStart(handoff)) => {
                    return Ok(ComHandoffOutcome::LaunchPrimary {
                        initial_handoff: handoff,
                        com_guard,
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    drop(com_guard);
                    return Ok(if forwarded_any {
                        ComHandoffOutcome::ForwardedAndExit
                    } else {
                        ComHandoffOutcome::IdleExit
                    });
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) mod test_support {
        use super::*;
        use windows_sys::Win32::Foundation::{SysAllocStringLen, SysFreeString};

        pub fn stage_external_assets_for_test(
            staging_root: &Path,
            exe_dir: &Path,
            staged_proxy: Option<&Path>,
        ) -> bool {
            stage_external_assets(staging_root, exe_dir, staged_proxy)
        }

        pub fn cleanup_staged_external_files_for_test(staging_root: &Path) {
            cleanup_staged_external_files(staging_root);
        }

        pub fn query_live_app_extension_logo_bytes(package_name: &str) -> Result<u64> {
            let ps = format!(
                r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.ApplicationModel.AppExtensions.AppExtensionCatalog, Windows.ApplicationModel.AppExtensions, ContentType=WindowsRuntime]
$cat = [Windows.ApplicationModel.AppExtensions.AppExtensionCatalog]::Open('com.microsoft.windows.terminal.host')
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {{ $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' }})[0]
function Await($op, $t) {{ $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(); $task.Result }}
$exts = Await ($cat.FindAllAsync()) ([System.Collections.Generic.IReadOnlyList[Windows.ApplicationModel.AppExtensions.AppExtension]])
$ext = $exts | Where-Object {{ $_.Package.Id.Name -eq {pkg} }} | Select-Object -First 1
if ($null -eq $ext) {{ throw 'AppExtension not found' }}
$logo = $ext.AppInfo.DisplayInfo.GetLogo([Windows.Foundation.Size]::new(44, 44))
$stream = Await ($logo.OpenReadAsync()) ([Windows.Storage.Streams.IRandomAccessStreamWithContentType])
try {{ Write-Output $stream.Size }} finally {{ $stream.Dispose() }}"#,
                pkg = ps_single_quote(package_name),
            );
            let utf16_bytes: Vec<u8> = ps.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let encoded = base64_encode(&utf16_bytes);
            let out = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-EncodedCommand",
                    &encoded,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(WinError::DefaultTerminal(err));
            }
            let stdout = String::from_utf8_lossy(&out.stdout);
            stdout
                .lines()
                .rev()
                .find_map(|l| l.trim().parse::<u64>().ok())
                .ok_or_else(|| WinError::DefaultTerminal(format!("无法解析图标字节数: {stdout}")))
        }

        pub fn query_registered_sparse_exe_path(package_name: &str) -> Option<PathBuf> {
            let ps = format!(
                r#"Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType=WindowsRuntime]
$pm = [Windows.Management.Deployment.PackageManager]::new()
$p = $pm.FindPackagesForUser('') | Where-Object {{ $_.Id.Name -eq {pkg} }} | Select-Object -First 1
if ($null -eq $p -or [string]::IsNullOrEmpty($p.EffectiveExternalPath)) {{ exit 0 }}
$m = Join-Path $p.InstalledPath 'AppxManifest.xml'
if (!(Test-Path $m)) {{ exit 0 }}
[xml]$xml = Get-Content $m -Raw
$exe = ($xml.Package.Applications.Application | Select-Object -First 1).Executable
if ($exe) {{ Write-Output (Join-Path $p.EffectiveExternalPath $exe) }}"#,
                pkg = ps_single_quote(package_name),
            );
            let utf16_bytes: Vec<u8> = ps.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let encoded = base64_encode(&utf16_bytes);
            let out = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-EncodedCommand",
                    &encoded,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let line = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())?
                .to_string();
            let p = PathBuf::from(line);
            p.is_file().then_some(p)
        }

        pub fn invoke_inproc_v3_handoff(
            title: &str,
            cols: u32,
            rows: u32,
        ) -> (
            HRESULT,
            Option<IncomingHandoff>,
            Option<(OwnedHandle, OwnedHandle)>,
        ) {
            let slot: Arc<Mutex<Option<IncomingHandoff>>> = Arc::new(Mutex::new(None));
            let slot_cb = Arc::clone(&slot);
            let sink: HandoffSink = Arc::new(move |h| {
                *slot_cb.lock().unwrap() = Some(h);
                Ok(())
            });

            let factory = HandoffClassFactory::new_raw(sink);
            let mut unk_v3: *mut c_void = std::ptr::null_mut();
            let hr_ci = unsafe {
                cf_create_instance(
                    factory.cast::<c_void>(),
                    std::ptr::null_mut(),
                    &IID_ITERMINAL_HANDOFF3,
                    &mut unk_v3,
                )
            };
            assert_eq!(hr_ci, S_OK);
            assert!(!unk_v3.is_null());

            // Also verify QI for ITerminalHandoff2 and ITerminalHandoff work and release cleanly.
            let mut unk_v2: *mut c_void = std::ptr::null_mut();
            let hr_v2 = unsafe { v3_qi(unk_v3, &IID_ITERMINAL_HANDOFF2, &mut unk_v2) };
            assert_eq!(hr_v2, S_OK);
            assert!(!unk_v2.is_null());
            unsafe { v2_release(unk_v2) };

            let mut unk_v1: *mut c_void = std::ptr::null_mut();
            let hr_v1 = unsafe { v3_qi(unk_v3, &IID_ITERMINAL_HANDOFF, &mut unk_v1) };
            assert_eq!(hr_v1, S_OK);
            assert!(!unk_v1.is_null());
            unsafe { v1_release(unk_v1) };

            // Prepare fake signal, reference, and real process handle to simulate COM-marshaled `[in]` handles.
            let (_sig_read, sig_write) = create_anonymous_pipe(4096).expect("signal pipe");
            let (_ref_read, ref_write) = create_anonymous_pipe(4096).expect("ref pipe");
            let mut real_proc: HANDLE = std::ptr::null_mut();
            let dup_ok = unsafe {
                let cur = GetCurrentProcess();
                DuplicateHandle(cur, cur, cur, &mut real_proc, 0, 0, DUPLICATE_SAME_ACCESS)
            };
            assert_ne!(dup_ok, 0);
            let real_proc_guard = unsafe { OwnedHandle::from_raw_handle(real_proc as RawHandle) };

            let wide: Vec<u16> = title.encode_utf16().collect();
            let bstr = unsafe { SysAllocStringLen(wide.as_ptr(), wide.len() as u32) };
            let startup = TerminalStartupInfo {
                psz_title: bstr.cast_mut(),
                dw_x_count_chars: cols,
                dw_y_count_chars: rows,
                dw_flags: STARTF_USECOUNTCHARS,
                ..TerminalStartupInfo::default()
            };

            let mut out_in: HANDLE = std::ptr::null_mut();
            let mut out_out: HANDLE = std::ptr::null_mut();
            let hr = unsafe {
                let vtbl = *(unk_v3.cast::<*const ITerminalHandoff3Vtbl>());
                ((*vtbl).establish_pty_handoff)(
                    unk_v3,
                    &mut out_in,
                    &mut out_out,
                    sig_write.as_raw_handle() as HANDLE,
                    ref_write.as_raw_handle() as HANDLE,
                    real_proc_guard.as_raw_handle() as HANDLE,
                    std::ptr::null_mut(),
                    &startup,
                )
            };

            unsafe {
                SysFreeString(bstr);
                v3_release(unk_v3);
                cf_release(factory.cast::<c_void>());
            }

            let out_handles = if hr == S_OK
                && is_valid_win_handle(out_in)
                && is_valid_win_handle(out_out)
            {
                Some(unsafe {
                    (
                        OwnedHandle::from_raw_handle(out_in as RawHandle),
                        OwnedHandle::from_raw_handle(out_out as RawHandle),
                    )
                })
            } else {
                None
            };
            let received = slot.lock().unwrap().take();
            (hr, received, out_handles)
        }

        pub fn invoke_inproc_v2_handoff(
            title: &str,
        ) -> (
            HRESULT,
            Option<IncomingHandoff>,
            OwnedHandle,
            OwnedHandle,
        ) {
            let slot: Arc<Mutex<Option<IncomingHandoff>>> = Arc::new(Mutex::new(None));
            let slot_cb = Arc::clone(&slot);
            let sink: HandoffSink = Arc::new(move |h| {
                *slot_cb.lock().unwrap() = Some(h);
                Ok(())
            });

            let factory = HandoffClassFactory::new_raw(sink);
            let mut unk_v2: *mut c_void = std::ptr::null_mut();
            let hr_ci = unsafe {
                cf_create_instance(
                    factory.cast::<c_void>(),
                    std::ptr::null_mut(),
                    &IID_ITERMINAL_HANDOFF2,
                    &mut unk_v2,
                )
            };
            assert_eq!(hr_ci, S_OK);
            assert!(!unk_v2.is_null());

            let (term_out_read_src, conpty_out_write) = create_anonymous_pipe(4096).unwrap();
            let (conpty_in_read, term_in_write_src) = create_anonymous_pipe(4096).unwrap();
            let (_sig_read, sig_write) = create_anonymous_pipe(4096).unwrap();
            let (_ref_read, ref_write) = create_anonymous_pipe(4096).unwrap();

            let wide: Vec<u16> = title.encode_utf16().collect();
            let bstr = unsafe { SysAllocStringLen(wide.as_ptr(), wide.len() as u32) };
            let startup = TerminalStartupInfo {
                psz_title: bstr.cast_mut(),
                ..TerminalStartupInfo::default()
            };

            let hr = unsafe {
                let vtbl = *(unk_v2.cast::<*const ITerminalHandoff2Vtbl>());
                ((*vtbl).establish_pty_handoff)(
                    unk_v2,
                    term_out_read_src.as_raw_handle() as HANDLE,
                    term_in_write_src.as_raw_handle() as HANDLE,
                    sig_write.as_raw_handle() as HANDLE,
                    ref_write.as_raw_handle() as HANDLE,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    startup,
                )
            };

            unsafe {
                SysFreeString(bstr);
                v2_release(unk_v2);
                cf_release(factory.cast::<c_void>());
            }

            (
                hr,
                slot.lock().unwrap().take(),
                conpty_in_read,
                conpty_out_write,
            )
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    pub struct HandoffPipeServer;
    pub struct ComServerRegistration;

    impl HandoffPipeServer {
        pub fn start(_on_handoff: impl Fn(IncomingHandoff) + Send + 'static) -> Result<Self> {
            Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
        }

        pub fn start_named(
            _pipe_name: impl Into<String>,
            _on_handoff: impl Fn(IncomingHandoff) + Send + 'static,
        ) -> Result<Self> {
            Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
        }
    }

    impl ComServerRegistration {
        pub fn set_local_sink(&self, _cb: impl Fn(IncomingHandoff) + Send + Sync + 'static) {}
    }

    pub fn discover_console_host() -> Option<ConsoleHostInfo> {
        None
    }

    pub fn query_default_terminal_status() -> DefaultTerminalStatus {
        DefaultTerminalStatus::default()
    }

    pub fn register_sparse_package(_exe_path: &Path) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn unregister_sparse_package() -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn set_as_default_terminal(_exe_path: &Path) -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn restore_default_terminal() -> Result<()> {
        Err(WinError::DefaultTerminal("仅支持 Windows 平台".into()))
    }

    pub fn forward_handoff_to_pipe(
        _pipe_name: &str,
        handoff: IncomingHandoff,
    ) -> std::result::Result<(), IncomingHandoff> {
        Err(handoff)
    }

    pub fn run_com_handoff_entrypoint(
        _pipe_name: Option<&str>,
        _idle_timeout: Duration,
    ) -> Result<ComHandoffOutcome> {
        Ok(ComHandoffOutcome::IdleExit)
    }
}

pub use imp::{
    ComServerRegistration, HandoffPipeServer, discover_console_host, forward_handoff_to_pipe,
    query_default_terminal_status, register_sparse_package, restore_default_terminal,
    run_com_handoff_entrypoint, set_as_default_terminal, unregister_sparse_package,
};

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::time::Duration;

    #[test]
    fn terminal_startup_info_matches_exact_win64_c_layout() {
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<TerminalStartupInfo>(), 56);
            assert_eq!(std::mem::align_of::<TerminalStartupInfo>(), 8);
            assert_eq!(std::mem::offset_of!(TerminalStartupInfo, psz_title), 0);
            assert_eq!(std::mem::offset_of!(TerminalStartupInfo, psz_icon_path), 8);
            assert_eq!(std::mem::offset_of!(TerminalStartupInfo, icon_index), 16);
            assert_eq!(std::mem::offset_of!(TerminalStartupInfo, dw_x), 20);
            assert_eq!(
                std::mem::offset_of!(TerminalStartupInfo, dw_x_count_chars),
                36
            );
            assert_eq!(
                std::mem::offset_of!(TerminalStartupInfo, dw_y_count_chars),
                40
            );
            assert_eq!(std::mem::offset_of!(TerminalStartupInfo, dw_flags), 48);
            assert_eq!(std::mem::offset_of!(TerminalStartupInfo, w_show_window), 52);
        }
    }

    #[test]
    fn parse_console_host_clsid_and_build_sparse_manifest() {
        let sample_wt = r#"
        <uap3:Extension Category="windows.appExtension">
          <uap3:AppExtension Name="com.microsoft.windows.console.host" Id="OpenConsole">
            <uap3:Properties>
              <Clsid>{2eaca947-7f5f-4cfa-ba87-8f7fbeefbe69}</Clsid>
            </uap3:Properties>
          </uap3:AppExtension>
        </uap3:Extension>
        "#;
        let clsid = parse_console_host_clsid_from_manifest(sample_wt).expect("console clsid");
        assert_eq!(clsid, "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}");

        let xml_with_ps = build_sparse_appx_manifest("lovelyshell.exe", &clsid, "0.1.0.0", true);
        assert!(xml_with_ps.contains("<uap10:AllowExternalContent>true</uap10:AllowExternalContent>"));
        assert!(xml_with_ps.contains("HKEY_CURRENT_USER\\Console\\%%Startup"));
        assert!(xml_with_ps.contains("com.microsoft.windows.console.host"));
        assert!(xml_with_ps.contains("com.microsoft.windows.terminal.host"));
        assert!(xml_with_ps.contains(LOVELYSHELL_TERMINAL_CLSID_STR));
        assert!(xml_with_ps.contains(OPENCONSOLE_PROXY_STUB_CLSID_RAW));
        assert!(xml_with_ps.contains(IID_ITERMINAL_HANDOFF3_RAW));
        assert!(xml_with_ps.contains("unvirtualizedResources"));
        assert!(xml_with_ps.contains("Arguments=\"--com-handoff\""));
        assert!(xml_with_ps.contains("windows.appExecutionAlias"));
        assert!(xml_with_ps.contains("Alias=\"wt.exe\""));

        let xml_no_ps = build_sparse_appx_manifest("lovelyshell.exe", &clsid, "0.1.0.0", false);
        assert!(!xml_no_ps.contains("windows.comInterface"));
        assert!(xml_no_ps.contains("windows.comServer"));
    }

    #[test]
    fn startup_backup_restore_and_cli_arg_detection() {
        assert!(is_com_handoff_invocation(["--com-handoff"]));
        assert!(is_com_handoff_invocation(["-Embedding"]));
        assert!(is_com_handoff_invocation(["/embedding"]));
        assert!(!is_com_handoff_invocation(["E:\\LovelyShell"]));

        assert_eq!(format_appx_version_quad("0.1.0"), "0.1.0.0");
        assert_eq!(format_appx_version_quad("v1.2.3-beta"), "1.2.3.0");

        // No backup -> safe "Let Windows decide" default.
        assert_eq!(
            resolve_restore_delegation_values(None),
            (
                Some(CLSID_DEFAULT_DELEGATION_STR.into()),
                Some(CLSID_DEFAULT_DELEGATION_STR.into()),
            )
        );

        // Normal backup -> exact restoration.
        let wt_backup = StartupDelegationBackup {
            delegation_console: Some("{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}".into()),
            delegation_terminal: Some("{E12CFF52-A866-4C77-9A90-F570A7AA2C6B}".into()),
        };
        assert_eq!(
            resolve_restore_delegation_values(Some(&wt_backup)),
            (
                Some("{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}".into()),
                Some("{E12CFF52-A866-4C77-9A90-F570A7AA2C6B}".into()),
            )
        );

        // Self-pointing backup guard -> never loops back to LovelyShell.
        let self_backup = StartupDelegationBackup {
            delegation_console: Some("{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}".into()),
            delegation_terminal: Some(LOVELYSHELL_TERMINAL_CLSID_STR.into()),
        };
        assert_eq!(
            resolve_restore_delegation_values(Some(&self_backup)),
            (
                Some(CLSID_DEFAULT_DELEGATION_STR.into()),
                Some(CLSID_DEFAULT_DELEGATION_STR.into()),
            )
        );

        assert!(is_lovelyshell_active_pair(
            Some("{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}"),
            Some(LOVELYSHELL_TERMINAL_CLSID_STR),
        ));
        assert!(!is_lovelyshell_active_pair(
            Some(CLSID_CONHOST_STR),
            Some(LOVELYSHELL_TERMINAL_CLSID_STR),
        ));
        assert!(!is_lovelyshell_active_pair(
            Some(CLSID_DEFAULT_DELEGATION_STR),
            Some(LOVELYSHELL_TERMINAL_CLSID_STR),
        ));

        assert_eq!(
            format_handoff_pipe_name("Alice", false),
            r"\\.\pipe\lovelyshell-handoff-alice"
        );
        assert_eq!(
            format_handoff_pipe_name("Alice", true),
            r"\\.\pipe\lovelyshell-handoff-alice-admin"
        );
        let active_pipe = default_handoff_pipe_name();
        assert_eq!(
            active_pipe.ends_with("-admin"),
            crate::desktop::is_current_process_elevated()
        );
    }

    #[cfg(windows)]
    #[test]
    fn inproc_com_class_factory_and_iterminal_handoff3_roundtrip() {
        use std::io::{Read, Write};

        let (hr, handoff, out_pipes) =
            imp::test_support::invoke_inproc_v3_handoff("Windows PowerShell", 120, 36);
        assert_eq!(hr, 0, "EstablishPtyHandoff must return S_OK");
        let mut h = handoff.expect("handoff delivered to sink");
        let (conpty_in_read, conpty_out_write) = out_pipes.expect("out pipes returned");

        assert_eq!(h.title.as_deref(), Some("Windows PowerShell"));
        assert_eq!(h.cols, 120);
        assert_eq!(h.rows, 36);
        assert!(h.server_proc.is_some());

        // Verify live bidirectional byte flow across returned ConPTY pipes!
        let mut conpty_in = std::fs::File::from(conpty_in_read);
        let mut conpty_out = std::fs::File::from(conpty_out_write);

        h.term_in_write.write_all(b"echo hi\r\n").unwrap();
        let mut rx_in = [0u8; 9];
        conpty_in.read_exact(&mut rx_in).unwrap();
        assert_eq!(&rx_in, b"echo hi\r\n");

        conpty_out.write_all(b"\x1b[32mOK\x1b[0m").unwrap();
        let mut rx_out = [0u8; 11];
        h.term_out_read.read_exact(&mut rx_out).unwrap();
        assert_eq!(&rx_out, b"\x1b[32mOK\x1b[0m");
    }

    #[cfg(windows)]
    #[test]
    fn named_pipe_duplicate_handle_ipc_roundtrip() {
        use std::io::{Read, Write};
        use std::sync::mpsc;

        let pipe_name = format!(
            r"\\.\pipe\lovelyshell-handoff-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );

        let (tx, rx) = mpsc::channel::<IncomingHandoff>();
        let server = HandoffPipeServer::start_named(&pipe_name, move |h| {
            let _ = tx.send(h);
        })
        .expect("start handoff pipe server");

        let (hr, handoff, out_pipes) =
            imp::test_support::invoke_inproc_v3_handoff("命令提示符", 110, 32);
        assert_eq!(hr, 0);
        let handoff = handoff.expect("handoff created");
        let (conpty_in_read, conpty_out_write) = out_pipes.expect("out pipes");

        forward_handoff_to_pipe(&pipe_name, handoff).expect("forward over named pipe");

        let mut received = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("server received handoff");
        assert_eq!(received.title.as_deref(), Some("命令提示符"));
        assert_eq!(received.cols, 110);
        assert_eq!(received.rows, 32);

        // Verify the duplicated handles received over Named Pipe still read & write live ConPTY pipes!
        let mut conpty_in = std::fs::File::from(conpty_in_read);
        let mut conpty_out = std::fs::File::from(conpty_out_write);

        received.term_in_write.write_all(b"dir\r\n").unwrap();
        let mut got_in = [0u8; 5];
        conpty_in.read_exact(&mut got_in).unwrap();
        assert_eq!(&got_in, b"dir\r\n");

        conpty_out.write_all(b"Volume in drive E").unwrap();
        let mut got_out = [0u8; 17];
        received.term_out_read.read_exact(&mut got_out).unwrap();
        assert_eq!(&got_out, b"Volume in drive E");

        drop(server);

        // Verify a server that never received a client also drops immediately without hanging.
        let idle_pipe = format!(r"{pipe_name}-idle");
        let idle_server = HandoffPipeServer::start_named(&idle_pipe, |_| {}).unwrap();
        drop(idle_server);
    }

    #[cfg(windows)]
    #[test]
    fn inproc_com_iterminal_handoff2_legacy_roundtrip() {
        use std::io::{Read, Write};

        let (hr, handoff, conpty_in_read, conpty_out_write) =
            imp::test_support::invoke_inproc_v2_handoff("Legacy CMD");
        assert_eq!(hr, 0);
        let mut h = handoff.expect("v2 handoff delivered");
        assert_eq!(h.title.as_deref(), Some("Legacy CMD"));
        assert_eq!(h.cols, DEFAULT_HANDOFF_COLS);
        assert_eq!(h.rows, DEFAULT_HANDOFF_ROWS);

        let mut conpty_in = std::fs::File::from(conpty_in_read);
        let mut conpty_out = std::fs::File::from(conpty_out_write);

        h.term_in_write.write_all(b"ver\r\n").unwrap();
        let mut got_in = [0u8; 5];
        conpty_in.read_exact(&mut got_in).unwrap();
        assert_eq!(&got_in, b"ver\r\n");

        conpty_out.write_all(b"Win11").unwrap();
        let mut got_out = [0u8; 5];
        h.term_out_read.read_exact(&mut got_out).unwrap();
        assert_eq!(&got_out, b"Win11");
    }

    #[cfg(windows)]
    #[test]
    fn query_status_and_discover_console_host_do_not_mutate_system() {
        let status = query_default_terminal_status();
        // On a Win11 machine with Windows Terminal installed, discovery succeeds cleanly without side effects.
        if let Some(info) = discover_console_host() {
            assert!(status.console_host_available);
            assert!(info.console_clsid.starts_with('{') && info.console_clsid.ends_with('}'));
            assert!(info.proxy_dll_path.is_file());
        }
    }

    #[cfg(windows)]
    #[test]
    fn com_handoff_entrypoint_registers_and_revokes_cleanly_on_idle() {
        let pipe = format!(
            r"\\.\pipe\lovelyshell-handoff-idle-test-{}",
            std::process::id()
        );
        let outcome = run_com_handoff_entrypoint(Some(&pipe), Duration::from_millis(40))
            .expect("COM server registration and idle exit must succeed");
        assert!(matches!(outcome, ComHandoffOutcome::IdleExit));
    }

    #[cfg(windows)]
    #[test]
    fn external_asset_staging_tracks_and_cleans_only_owned_files() {
        let base = std::env::temp_dir().join(format!(
            "lovelyshell_ext_stage_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let staging_root = base.join("defterm");
        let staging_assets = staging_root.join("Assets");
        let exe_dir = base.join("app_dir");
        std::fs::create_dir_all(&staging_assets).unwrap();
        std::fs::create_dir_all(&exe_dir).unwrap();

        let fake_proxy = staging_root.join("OpenConsoleProxy.dll");
        std::fs::write(&fake_proxy, b"fake-proxy-v1").unwrap();
        for &(name, _) in LOGO_ASSET_SPECS {
            std::fs::write(staging_assets.join(name), format!("png-{name}")).unwrap();
        }

        // Case 1: Clean exe_dir -> creates Assets/*.png + OpenConsoleProxy.dll + staged_external.json.
        assert!(imp::test_support::stage_external_assets_for_test(
            &staging_root,
            &exe_dir,
            Some(&fake_proxy),
        ));
        assert!(exe_dir.join("OpenConsoleProxy.dll").is_file());
        for &(name, _) in LOGO_ASSET_SPECS {
            assert!(exe_dir.join("Assets").join(name).is_file());
        }
        let manifest_path = staging_root.join(STAGED_EXTERNAL_MANIFEST_FILE);
        assert!(manifest_path.is_file());

        // Case 2: Re-registering in the same exe_dir refreshes our owned assets without forgetting ownership.
        std::fs::write(staging_assets.join("StoreLogo.png"), b"png-StoreLogo-v2").unwrap();
        assert!(imp::test_support::stage_external_assets_for_test(
            &staging_root,
            &exe_dir,
            Some(&fake_proxy),
        ));
        assert_eq!(
            std::fs::read(exe_dir.join("Assets").join("StoreLogo.png")).unwrap(),
            b"png-StoreLogo-v2"
        );

        // Case 3: Cleanup deletes our 4 staged files AND removes now-empty Assets dir + manifest.
        imp::test_support::cleanup_staged_external_files_for_test(&staging_root);
        assert!(!exe_dir.join("OpenConsoleProxy.dll").exists());
        assert!(!exe_dir.join("Assets").exists());
        assert!(!manifest_path.exists());

        // Case 4: Pre-existing non-LovelyShell files inside exe_dir\Assets\ are NEVER overwritten or deleted.
        let pre_assets = exe_dir.join("Assets");
        std::fs::create_dir_all(&pre_assets).unwrap();
        let pre_logo = pre_assets.join("StoreLogo.png");
        let unrelated = pre_assets.join("user_keep.txt");
        std::fs::write(&pre_logo, b"installer-owned-logo").unwrap();
        std::fs::write(&unrelated, b"keep-me").unwrap();

        assert!(imp::test_support::stage_external_assets_for_test(
            &staging_root,
            &exe_dir,
            Some(&fake_proxy),
        ));
        // Pre-existing StoreLogo.png remains untouched, while missing logos are staged.
        assert_eq!(std::fs::read(&pre_logo).unwrap(), b"installer-owned-logo");
        assert!(pre_assets.join("Square44x44Logo.png").is_file());
        assert!(pre_assets.join("Square150x150Logo.png").is_file());

        imp::test_support::cleanup_staged_external_files_for_test(&staging_root);
        assert!(!exe_dir.join("OpenConsoleProxy.dll").exists());
        assert!(!pre_assets.join("Square44x44Logo.png").exists());
        assert!(!pre_assets.join("Square150x150Logo.png").exists());
        assert_eq!(std::fs::read(&pre_logo).unwrap(), b"installer-owned-logo");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep-me");
        assert!(pre_assets.is_dir());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "mutates live Win11 Sparse Package & HKCU; run explicitly with -- --ignored"]
    fn live_win11_sparse_package_and_default_terminal_roundtrip() {
        let orig_startup = imp::read_startup_delegation();
        let orig_was_active =
            is_lovelyshell_active_pair(orig_startup.0.as_deref(), orig_startup.1.as_deref());
        let orig_backup_bytes = std::fs::read(startup_backup_path()).ok();
        let prev_registered_exe =
            imp::test_support::query_registered_sparse_exe_path(SPARSE_PACKAGE_NAME);

        let tmp_dir = std::env::temp_dir().join(format!(
            "lovelyshell_defterm_live_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
        let tmp_exe = tmp_dir.join("lovelyshell.exe");
        std::fs::copy(std::env::current_exe().expect("current_exe"), &tmp_exe)
            .expect("copy dummy exe");

        struct CleanupGuard {
            tmp_dir: PathBuf,
            prev_registered_exe: Option<PathBuf>,
            orig_was_active: bool,
            orig_backup_bytes: Option<Vec<u8>>,
        }
        impl Drop for CleanupGuard {
            fn drop(&mut self) {
                let _ = restore_default_terminal();
                let _ = unregister_sparse_package();
                let _ = std::fs::remove_dir_all(&self.tmp_dir);
                if let Some(ref prev_exe) = self.prev_registered_exe {
                    let _ = register_sparse_package(prev_exe);
                    if self.orig_was_active {
                        let _ = set_as_default_terminal(prev_exe);
                    }
                    if let Some(ref bytes) = self.orig_backup_bytes {
                        let _ = std::fs::write(startup_backup_path(), bytes);
                    }
                } else {
                    let _ = std::fs::remove_dir_all(staging_dir());
                }
            }
        }
        let _guard = CleanupGuard {
            tmp_dir: tmp_dir.clone(),
            prev_registered_exe: prev_registered_exe.clone(),
            orig_was_active,
            orig_backup_bytes,
        };

        // Establish a non-LovelyShell baseline before testing set/restore roundtrip.
        if orig_was_active {
            restore_default_terminal().expect("temporary restore before test");
        }
        let baseline_pair = imp::read_startup_delegation();

        register_sparse_package(&tmp_exe).expect("register_sparse_package must succeed");
        let after_reg = query_default_terminal_status();
        assert!(after_reg.developer_mode_enabled);
        assert!(after_reg.console_host_available);
        assert!(after_reg.sparse_package_registered);
        assert!(after_reg.com_registry_registered);

        // Verify ExternalLocation Assets were staged AND live WinRT `AppInfo.DisplayInfo.GetLogo`
        // resolves with >0 PNG bytes (exact path used by Win11 Settings Default Terminal dropdown).
        for &(name, _) in LOGO_ASSET_SPECS {
            assert!(tmp_dir.join("Assets").join(name).is_file());
        }
        let logo_bytes = imp::test_support::query_live_app_extension_logo_bytes(SPARSE_PACKAGE_NAME)
            .expect("WinRT AppInfo.DisplayInfo.GetLogo(44,44) must succeed");
        println!("WinRT AppInfo.DisplayInfo.GetLogo(44,44) OK: {logo_bytes} bytes");
        assert!(
            logo_bytes > 0,
            "WinRT GetLogo stream must be non-empty, got {logo_bytes}"
        );

        set_as_default_terminal(&tmp_exe).expect("set_as_default_terminal must succeed");
        let after_set = query_default_terminal_status();
        assert!(after_set.is_active_default);

        restore_default_terminal().expect("restore_default_terminal must succeed");
        let restored_pair = imp::read_startup_delegation();
        assert_eq!(restored_pair, baseline_pair);

        unregister_sparse_package().expect("unregister_sparse_package must succeed");
        let after_unreg = query_default_terminal_status();
        assert!(!after_unreg.sparse_package_registered);
        assert!(!after_unreg.com_registry_registered);
        assert!(!after_unreg.is_active_default);
        assert!(!tmp_dir.join("Assets").exists());
        assert!(!tmp_dir.join("OpenConsoleProxy.dll").exists());
        assert_eq!(imp::read_startup_delegation(), baseline_pair);
    }
}
