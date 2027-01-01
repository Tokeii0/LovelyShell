//! Native Win32 ConPTY (Windows 10 1809+ / sideloaded `conpty.dll`) and
//! Windows 10 < 1809 legacy pipe fallback backend.
//!
//! Replaces `portable-pty 0.9.0`'s Windows ConPTY loader to eliminate:
//! 1. Hard `.expect(...)` panics on Windows 10 < 1809 (Build < 17763) before any window opens.
//! 2. Unconditional `dwFlags = 0x7` (`INHERIT_CURSOR | RESIZE_QUIRK | WIN32_INPUT_MODE`) causing
//!    `E_INVALIDARG (0x80070057)` on older Windows 10 1809–2004 inbox ConPTY builds.
//! 3. `portable-pty`'s inverted `WinChildKiller::kill()` error return.
//!
//! When neither `<exe_dir>\conpty.dll` nor `kernel32.dll!CreatePseudoConsole` is available
//! (or if `CreatePseudoConsole` itself fails), automatically falls back to standard Win32
//! anonymous pipes (`CREATE_NO_WINDOW | STARTF_USESTDHANDLES`) so the application still starts
//! cleanly on Windows 10 1507 / 1607 LTSC / 1703 / 1709 / 1803.

#![cfg(windows)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use anyhow::{Context, bail};
use windows_sys::core::HRESULT;
use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FALSE, FreeLibrary, HANDLE,
    HANDLE_FLAG_INHERIT, HMODULE, INVALID_HANDLE_VALUE, S_OK, SetHandleInformation, TRUE,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW, UpdateProcThreadAttribute,
};

use crate::shell_integration::LaunchSpec;

/// Undocumented-in-older-SDKs Win32 attribute value for `UpdateProcThreadAttribute`:
/// `ProcThreadAttributeValue(22, FALSE, TRUE, FALSE) == 0x0002_0016`.
const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

/// Buffer size (128 KiB) for Win32 anonymous PTY pipes (reduces stalls during burst output).
const PTY_PIPE_BUFFER_BYTES: u32 = 128 * 1024;

/// Concise Simplified Chinese banner displayed when falling back to legacy pipes on Win10 < 1809.
pub const LEGACY_PIPE_FALLBACK_BANNER: &str =
    "[兼容模式] 当前 Windows 低于 10 1809，已使用基础管道模式（将 conpty.dll 与 OpenConsole.exe 放入程序目录可启用完整 ConPTY）\r\n";

/// Origin of the dynamically resolved ConPTY API exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConPtySource {
    /// Sideloaded `<exe_dir>\conpty.dll` alongside `lovelyshell.exe`.
    SideloadedDll,
    /// System inbox `kernel32.dll` (Windows 10 1809 Build 17763+ / Windows 11).
    Kernel32,
}

type CreatePseudoConsoleFn =
    unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizePseudoConsoleFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type ClosePseudoConsoleFn = unsafe extern "system" fn(HPCON);

#[derive(Clone, Copy)]
struct ConPtyApi {
    source: ConPtySource,
    create: CreatePseudoConsoleFn,
    resize: ResizePseudoConsoleFn,
    close: ClosePseudoConsoleFn,
}

// SAFETY: `ConPtyApi` stores immutable function pointers loaded from a process-lifetime DLL
// (`conpty.dll` kept loaded or `kernel32.dll`).
unsafe impl Send for ConPtyApi {}
// SAFETY: Same as `Send`.
unsafe impl Sync for ConPtyApi {}

static CONPTY_API: OnceLock<Option<ConPtyApi>> = OnceLock::new();

/// Dynamically probe ConPTY availability (never panics):
/// 1. `<exe_dir>\conpty.dll` (if present beside the executable)
/// 2. Inbox `kernel32.dll` (`CreatePseudoConsole` / `ResizePseudoConsole` / `ClosePseudoConsole`)
pub fn detect_conpty_source() -> Option<ConPtySource> {
    resolve_conpty_api().map(|api| api.source)
}

fn resolve_conpty_api() -> Option<ConPtyApi> {
    *CONPTY_API.get_or_init(probe_conpty_api_uncached)
}

fn probe_conpty_api_uncached() -> Option<ConPtyApi> {
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let sideload = exe_dir.join("conpty.dll");
        if sideload.is_file()
            && let Some(api) = try_load_conpty_from_path(&sideload)
        {
            tracing::info!(path = %sideload.display(), "loaded sideloaded conpty.dll");
            return Some(api);
        }
    }

    let kernel_w = to_wide_nul("kernel32.dll");
    // SAFETY: `kernel_w` is NUL-terminated UTF-16; `GetModuleHandleW` does not increment refcount.
    let kernel_mod = unsafe { GetModuleHandleW(kernel_w.as_ptr()) };
    if !kernel_mod.is_null()
        && let Some(api) = resolve_conpty_exports(kernel_mod, ConPtySource::Kernel32)
    {
        return Some(api);
    }

    tracing::warn!(
        "ConPTY API unavailable (Windows 10 < 1809 without sideloaded conpty.dll); using legacy pipe fallback"
    );
    None
}

/// Probe an arbitrary DLL path for all three ConPTY exports (`CreatePseudoConsole`,
/// `ResizePseudoConsole`, `ClosePseudoConsole`), freeing the library if incomplete.
fn try_load_conpty_from_path(dll_path: &Path) -> Option<ConPtyApi> {
    let wide = os_str_to_wide_nul(dll_path.as_os_str());
    // SAFETY: `wide` is NUL-terminated UTF-16.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        return None;
    }
    if let Some(api) = resolve_conpty_exports(module, ConPtySource::SideloadedDll) {
        // Intentionally keep `module` loaded for the lifetime of the process (`CONPTY_API`).
        Some(api)
    } else {
        // SAFETY: `module` was loaded above and is unused.
        unsafe { FreeLibrary(module) };
        None
    }
}

fn resolve_conpty_exports(module: HMODULE, source: ConPtySource) -> Option<ConPtyApi> {
    // SAFETY: `module` is a valid loaded module handle and export names are NUL-terminated ASCII.
    let create_ptr = unsafe { GetProcAddress(module, c"CreatePseudoConsole".as_ptr().cast()) }?;
    // SAFETY: Same as above.
    let resize_ptr = unsafe { GetProcAddress(module, c"ResizePseudoConsole".as_ptr().cast()) }?;
    // SAFETY: Same as above.
    let close_ptr = unsafe { GetProcAddress(module, c"ClosePseudoConsole".as_ptr().cast()) }?;

    // SAFETY: Function pointer types match the exact Win32 `kernel32.dll` / `conpty.dll`
    // `extern "system"` ABI signatures for `Create/Resize/ClosePseudoConsole`.
    let create: CreatePseudoConsoleFn = unsafe { std::mem::transmute(create_ptr) };
    // SAFETY: Same as above.
    let resize: ResizePseudoConsoleFn = unsafe { std::mem::transmute(resize_ptr) };
    // SAFETY: Same as above.
    let close: ClosePseudoConsoleFn = unsafe { std::mem::transmute(close_ptr) };

    Some(ConPtyApi {
        source,
        create,
        resize,
        close,
    })
}

/// RAII wrapper around a Win32 `HPCON` pseudo-console handle.
pub(crate) struct OwnedHpcon {
    hpc: HPCON,
    api: ConPtyApi,
}

// SAFETY: `HPCON` is an OS kernel handle safe to move and resize/close from another thread.
unsafe impl Send for OwnedHpcon {}

impl OwnedHpcon {
    pub(crate) fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let coord = COORD {
            X: cols.clamp(2, i16::MAX as u16) as i16,
            Y: rows.clamp(1, i16::MAX as u16) as i16,
        };
        // SAFETY: `self.hpc` is a live `HPCON` owned by `self`.
        let hr = unsafe { (self.api.resize)(self.hpc, coord) };
        if hr == S_OK {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "ResizePseudoConsole failed: HRESULT 0x{:08X}",
                hr as u32
            )))
        }
    }
}

impl Drop for OwnedHpcon {
    fn drop(&mut self) {
        if self.hpc != 0 && self.hpc != INVALID_HANDLE_VALUE as HPCON {
            // SAFETY: `self.hpc` is uniquely owned by `self` and closed exactly once here.
            unsafe { (self.api.close)(self.hpc) };
            self.hpc = 0;
        }
    }
}

/// Result of spawning a Windows shell via either native ConPTY or the Win10 < 1809 pipe fallback.
pub(crate) enum SpawnedWinPty {
    NativeConPty {
        conpty: OwnedHpcon,
        child_proc: OwnedHandle,
        term_in_write: File,
        term_out_read: File,
    },
    LegacyPipe {
        child_proc: OwnedHandle,
        term_in_write: File,
        term_out_read: File,
    },
}

/// Spawn `launch` using native Win32 ConPTY (`dwFlags = 0`) when available, automatically falling
/// back to standard Win32 anonymous pipes on Windows 10 < 1809 (or if `CreatePseudoConsole` fails).
pub(crate) fn spawn_win_shell(
    launch: &LaunchSpec,
    cols: u16,
    rows: u16,
) -> anyhow::Result<SpawnedWinPty> {
    if let Some(api) = resolve_conpty_api() {
        match spawn_native_conpty(api, launch, cols, rows) {
            Ok(spawned) => return Ok(spawned),
            Err(ConPtySpawnError::PseudoConsoleFailed(err)) => {
                tracing::warn!(
                    error = %err,
                    source = ?api.source,
                    "CreatePseudoConsole failed; falling back to legacy pipe mode"
                );
            }
            Err(ConPtySpawnError::ProcessFailed(err)) => return Err(err),
        }
    }

    spawn_legacy_pipe(launch)
}

enum ConPtySpawnError {
    PseudoConsoleFailed(anyhow::Error),
    ProcessFailed(anyhow::Error),
}

fn spawn_native_conpty(
    api: ConPtyApi,
    launch: &LaunchSpec,
    cols: u16,
    rows: u16,
) -> Result<SpawnedWinPty, ConPtySpawnError> {
    let (con_in_read, term_in_write) = create_anonymous_pipe(false)
        .context("failed to create ConPTY stdin pipe")
        .map_err(ConPtySpawnError::PseudoConsoleFailed)?;
    let (term_out_read, con_out_write) = create_anonymous_pipe(false)
        .context("failed to create ConPTY stdout pipe")
        .map_err(ConPtySpawnError::PseudoConsoleFailed)?;

    let coord = COORD {
        X: cols.clamp(2, i16::MAX as u16) as i16,
        Y: rows.clamp(1, i16::MAX as u16) as i16,
    };
    let mut hpc: HPCON = 0;
    // Pass `dwFlags = 0` for universal Windows 10 1809–22H2 and Windows 11 compatibility
    // (avoids `E_INVALIDARG 0x80070057` from undocumented flags and GUI cursor-inherit stalls).
    // SAFETY: `con_in_read` and `con_out_write` are valid synchronous anonymous pipe handles.
    let hr = unsafe {
        (api.create)(
            coord,
            con_in_read.as_raw_handle() as HANDLE,
            con_out_write.as_raw_handle() as HANDLE,
            0,
            &mut hpc,
        )
    };
    if hr != S_OK || hpc == 0 || hpc == INVALID_HANDLE_VALUE as HPCON {
        return Err(ConPtySpawnError::PseudoConsoleFailed(anyhow::anyhow!(
            "CreatePseudoConsole failed with HRESULT 0x{:08X}",
            hr as u32
        )));
    }
    let conpty = OwnedHpcon { hpc, api };

    // Close the pseudo-console side pipe handles immediately; `conhost`/`OpenConsole` holds its
    // own duplicates. Leaving `con_out_write` open in the parent would prevent EOF on exit!
    drop(con_in_read);
    drop(con_out_write);

    let mut attr_list = ProcThreadAttrList::with_pseudoconsole(conpty.hpc)
        .context("failed to initialize ConPTY process attribute list")
        .map_err(ConPtySpawnError::PseudoConsoleFailed)?;

    // SAFETY: Zeroed `STARTUPINFOEXW` with `cb` initialized to exact struct size.
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    si.lpAttributeList = attr_list.as_mut_ptr();

    let mut cmdline = build_windows_command_line(&launch.program, &launch.args);
    let mut env_block = build_unicode_env_block(&launch.env);
    let cwd_wide = resolve_existing_cwd_wide(launch.cwd.as_deref());

    // SAFETY: Zeroed `PROCESS_INFORMATION` output struct.
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: All pointers (`cmdline`, `env_block`, `cwd_wide`, `si`, `pi`) remain valid and live
    // for the full duration of `CreateProcessW`; `cmdline` is mutable NUL-terminated UTF-16.
    let ok = unsafe {
        CreateProcessW(
            null(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            FALSE,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            env_block.as_mut_ptr().cast::<c_void>(),
            cwd_wide.as_ref().map_or(null(), Vec::as_ptr),
            &si.StartupInfo,
            &mut pi,
        )
    };
    drop(attr_list);

    if ok == 0 {
        let err = io::Error::last_os_error();
        return Err(ConPtySpawnError::ProcessFailed(anyhow::anyhow!(
            "failed to spawn shell `{}` via ConPTY: {err}",
            launch.program
        )));
    }

    if !pi.hThread.is_null() && pi.hThread != INVALID_HANDLE_VALUE {
        // SAFETY: `pi.hThread` is a newly created thread handle owned by us.
        unsafe { CloseHandle(pi.hThread) };
    }
    // SAFETY: `pi.hProcess` is a newly created process handle uniquely owned by us.
    let child_proc = unsafe { OwnedHandle::from_raw_handle(pi.hProcess as _) };

    Ok(SpawnedWinPty::NativeConPty {
        conpty,
        child_proc,
        term_in_write,
        term_out_read,
    })
}

/// Spawn `launch` via standard Win32 anonymous pipes (`CREATE_NO_WINDOW | STARTF_USESTDHANDLES`).
///
/// Used automatically on Windows 10 < 1809 (Build < 17763) when ConPTY is unavailable, and also
/// callable directly in tests to verify the fallback path on modern Windows hosts.
pub(crate) fn spawn_legacy_pipe(launch: &LaunchSpec) -> anyhow::Result<SpawnedWinPty> {
    let (child_in_read, term_in_write) =
        create_anonymous_pipe(true).context("failed to create legacy stdin pipe")?;
    let (term_out_read, child_out_write) =
        create_anonymous_pipe(true).context("failed to create legacy stdout pipe")?;

    // Parent ends MUST NOT be inherited by the child process, otherwise EOF detection breaks.
    set_handle_inheritable(term_in_write.as_raw_handle() as HANDLE, false)
        .context("failed to clear inherit flag on parent stdin write handle")?;
    set_handle_inheritable(term_out_read.as_raw_handle() as HANDLE, false)
        .context("failed to clear inherit flag on parent stdout read handle")?;

    // Duplicate inheritable stdout write end for stderr so both streams merge into `term_out_read`.
    let child_err_write = duplicate_inheritable_handle(child_out_write.as_raw_handle() as HANDLE)
        .context("failed to duplicate stderr pipe handle")?;

    // SAFETY: Zeroed `STARTUPINFOW` with `cb` initialized to exact struct size.
    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = child_in_read.as_raw_handle() as HANDLE;
    si.hStdOutput = child_out_write.as_raw_handle() as HANDLE;
    si.hStdError = child_err_write.as_raw_handle() as HANDLE;

    let mut cmdline = build_windows_command_line(&launch.program, &launch.args);
    let mut env_block = build_unicode_env_block(&launch.env);
    let cwd_wide = resolve_existing_cwd_wide(launch.cwd.as_deref());

    // SAFETY: Zeroed `PROCESS_INFORMATION` output struct.
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: All pointers remain live and valid for the duration of `CreateProcessW`.
    let ok = unsafe {
        CreateProcessW(
            null(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            TRUE,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            env_block.as_mut_ptr().cast::<c_void>(),
            cwd_wide.as_ref().map_or(null(), Vec::as_ptr),
            &si,
            &mut pi,
        )
    };

    // Immediately close child-side pipe handles in the parent so `term_out_read` sees EOF when
    // the child process exits.
    drop(child_in_read);
    drop(child_out_write);
    drop(child_err_write);

    if ok == 0 {
        let err = io::Error::last_os_error();
        bail!(
            "failed to spawn shell `{}` via legacy pipe fallback: {err}",
            launch.program
        );
    }

    if !pi.hThread.is_null() && pi.hThread != INVALID_HANDLE_VALUE {
        // SAFETY: `pi.hThread` is a newly created thread handle owned by us.
        unsafe { CloseHandle(pi.hThread) };
    }
    // SAFETY: `pi.hProcess` is a newly created process handle uniquely owned by us.
    let child_proc = unsafe { OwnedHandle::from_raw_handle(pi.hProcess as _) };

    Ok(SpawnedWinPty::LegacyPipe {
        child_proc,
        term_in_write,
        term_out_read,
    })
}

struct ProcThreadAttrList {
    /// 8-byte aligned backing storage for `PROC_THREAD_ATTRIBUTE_LIST`.
    buf: Vec<usize>,
}

impl ProcThreadAttrList {
    fn with_pseudoconsole(hpc: HPCON) -> io::Result<Self> {
        let mut bytes_required: usize = 0;
        // SAFETY: Querying required byte size for a 1-attribute list.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes_required);
        }
        if bytes_required == 0 {
            return Err(io::Error::last_os_error());
        }
        let words = bytes_required.div_ceil(size_of::<usize>());
        let mut buf = vec![0usize; words];
        let ptr = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: `buf` is at least `bytes_required` bytes and pointer-aligned.
        let ok = unsafe { InitializeProcThreadAttributeList(ptr, 1, 0, &mut bytes_required) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut list = Self { buf };
        // CRITICAL Win32 ABI rule: `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` takes `hpc` directly
        // cast to `*const c_void` (NOT a pointer to `hpc`).
        // SAFETY: `list` is initialized and `hpc` is a valid `HPCON` handle.
        let upd = unsafe {
            UpdateProcThreadAttribute(
                list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                hpc as *const c_void,
                size_of::<HPCON>(),
                null_mut(),
                null_mut(),
            )
        };
        if upd == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }
}

impl Drop for ProcThreadAttrList {
    fn drop(&mut self) {
        // SAFETY: `self.buf` holds an initialized `PROC_THREAD_ATTRIBUTE_LIST`.
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}

fn create_anonymous_pipe(inheritable: bool) -> io::Result<(File, File)> {
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: if inheritable { TRUE } else { FALSE },
    };
    let mut read_h: HANDLE = null_mut();
    let mut write_h: HANDLE = null_mut();
    // SAFETY: Valid writable out-pointers and valid `SECURITY_ATTRIBUTES`.
    let ok = unsafe {
        CreatePipe(
            &mut read_h,
            &mut write_h,
            if inheritable { &mut sa } else { null() },
            PTY_PIPE_BUFFER_BYTES,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Both handles are freshly created, valid, exclusively owned pipe handles.
    let read_file = unsafe { File::from_raw_handle(read_h as _) };
    // SAFETY: Same as above.
    let write_file = unsafe { File::from_raw_handle(write_h as _) };
    Ok((read_file, write_file))
}

fn set_handle_inheritable(handle: HANDLE, inheritable: bool) -> io::Result<()> {
    let flags = if inheritable { HANDLE_FLAG_INHERIT } else { 0 };
    // SAFETY: `handle` is a valid open Win32 pipe handle.
    let ok = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, flags) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn duplicate_inheritable_handle(handle: HANDLE) -> io::Result<OwnedHandle> {
    let mut dup: HANDLE = null_mut();
    // SAFETY: `GetCurrentProcess()` returns the current process pseudo-handle; `handle` is valid.
    let ok = unsafe {
        let cur = GetCurrentProcess();
        DuplicateHandle(cur, handle, cur, &mut dup, 0, TRUE, DUPLICATE_SAME_ACCESS)
    };
    if ok == 0 || dup.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup` is a freshly duplicated handle uniquely owned by us.
    Ok(unsafe { OwnedHandle::from_raw_handle(dup as _) })
}

fn resolve_existing_cwd_wide(cwd: Option<&str>) -> Option<Vec<u16>> {
    let dir = cwd?.trim();
    if dir.is_empty() {
        return None;
    }
    if !Path::new(dir).is_dir() {
        tracing::warn!(cwd = dir, "requested shell cwd does not exist; inheriting process cwd");
        return None;
    }
    Some(to_wide_nul(dir))
}

/// Format a NUL-terminated UTF-16 Windows command line for `CreateProcessW` following standard
/// MSVC `CommandLineToArgvW` quoting and backslash-escaping rules.
pub fn build_windows_command_line(program: &str, args: &[String]) -> Vec<u16> {
    let mut cmd = String::with_capacity(program.len() + args.len() * 16 + 8);
    append_windows_argv0(&mut cmd, program);
    for arg in args {
        cmd.push(' ');
        append_windows_arg(&mut cmd, arg);
    }
    cmd.encode_utf16().chain([0]).collect()
}

fn append_windows_argv0(out: &mut String, program: &str) {
    let cleaned = program.replace('"', "");
    out.push('"');
    out.push_str(&cleaned);
    out.push('"');
}

fn append_windows_arg(out: &mut String, arg: &str) {
    let needs_quotes = arg.is_empty()
        || arg
            .bytes()
            .any(|b| b == b' ' || b == b'\t' || b == b'\n' || b == b'\x0B' || b == b'"');
    if !needs_quotes {
        out.push_str(arg);
        return;
    }

    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            // Double all preceding backslashes, plus one to escape the quote itself.
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            backslashes = 0;
            out.push('"');
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    // Double any trailing backslashes so they do not escape the closing quote.
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

/// Build a `CREATE_UNICODE_ENVIRONMENT` double-NUL-terminated UTF-16 environment block by merging
/// the current process environment with `overrides` using Windows case-insensitive key replacement
/// and case-insensitive UTF-16 code-unit sorting.
pub fn build_unicode_env_block(overrides: &BTreeMap<String, String>) -> Vec<u16> {
    let base: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    build_unicode_env_block_from(&base, overrides)
}

/// Deterministic helper accepting an explicit base environment list (for unit tests).
pub fn build_unicode_env_block_from(
    base: &[(OsString, OsString)],
    overrides: &BTreeMap<String, String>,
) -> Vec<u16> {
    // Key by uppercase UTF-16 code units so Windows case-insensitive override replacement and
    // MSDN-mandated alphabetical UTF-16 sorting happen in one pass.
    let mut merged: BTreeMap<Vec<u16>, (Vec<u16>, Vec<u16>)> = BTreeMap::new();

    for (k, v) in base {
        let k_wide: Vec<u16> = k.encode_wide().collect();
        if k_wide.is_empty() || k_wide.contains(&0) {
            continue;
        }
        let v_wide: Vec<u16> = v.encode_wide().collect();
        if v_wide.contains(&0) {
            continue;
        }
        merged.insert(uppercase_wide(&k_wide), (k_wide, v_wide));
    }

    for (k, v) in overrides {
        let k_wide: Vec<u16> = k.encode_utf16().collect();
        if k_wide.is_empty() || k_wide.contains(&0) || k_wide.contains(&(b'=' as u16)) {
            continue;
        }
        let v_wide: Vec<u16> = v.encode_utf16().collect();
        if v_wide.contains(&0) {
            continue;
        }
        merged.insert(uppercase_wide(&k_wide), (k_wide, v_wide));
    }

    let mut block = Vec::with_capacity(merged.len() * 32 + 2);
    for (k_wide, v_wide) in merged.into_values() {
        block.extend_from_slice(&k_wide);
        block.push(b'=' as u16);
        block.extend_from_slice(&v_wide);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn uppercase_wide(units: &[u16]) -> Vec<u16> {
    // Fast ASCII uppercase for the overwhelming majority of Windows env var names, falling back
    // to Unicode uppercasing for non-ASCII BMP characters.
    if units.iter().all(|&u| u < 128) {
        units
            .iter()
            .map(|&u| {
                if (b'a' as u16..=b'z' as u16).contains(&u) {
                    u - 32
                } else {
                    u
                }
            })
            .collect()
    } else {
        String::from_utf16_lossy(units)
            .to_uppercase()
            .encode_utf16()
            .collect()
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn os_str_to_wide_nul(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// Normalize bare `\n` bytes (not preceded by `\r`) into `\r\n` for legacy pipe fallback streams
/// where no ConPTY performs ONLCR translation.
pub(crate) fn normalize_lf_to_crlf(input: &[u8], prev_was_cr: &mut bool, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(input.len() + 16);
    for &b in input {
        if b == b'\n' && !*prev_was_cr {
            out.push(b'\r');
        }
        out.push(b);
        *prev_was_cr = b == b'\r';
    }
}

/// Translate bare `\r` keystrokes into `\r\n` for Windows shells reading from an anonymous stdin
/// pipe (where `cmd.exe` / `powershell.exe` expect CRLF line endings instead of bare CR).
pub(crate) fn translate_legacy_pipe_input(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 4);
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == b'\r' {
            out.push(b'\r');
            if input.get(i + 1) != Some(&b'\n') {
                out.push(b'\n');
            }
        } else {
            out.push(b);
        }
        i += 1;
    }
    out
}
