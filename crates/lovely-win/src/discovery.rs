//! Windows shell auto-discovery (`pwsh`, PowerShell 5.1, CMD, WSL2 distros,
//! Git Bash, NuShell) and `~/.ssh/config` host parser.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lovely_config::{ShellKind, ShellProfile, SshHostEntry};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Maximum time allowed for `wsl.exe -l -q` during startup discovery so broken or
/// uninitialized WSL stubs on older Windows 10 (1803/1809) never hang the main thread.
const WSL_DISCOVERY_TIMEOUT: Duration = Duration::from_millis(1_500);
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(10);
const STDOUT_DRAIN_GRACE: Duration = Duration::from_millis(500);

/// Auto-discover installed Windows shells with stable deterministic profile IDs.
///
/// Discovery order:
/// 1. PowerShell 7 (`pwsh`)
/// 2. Windows PowerShell 5.1 (`powershell5`)
/// 3. Command Prompt (`cmd`, `shell_integration = false`)
/// 4. WSL2 distributions (`wsl-<slug>`)
/// 5. Git Bash (`git-bash`)
/// 6. NuShell (`nushell`)
pub fn discover_shells() -> Vec<ShellProfile> {
    let mut profiles = Vec::new();

    if let Some(pwsh) = find_pwsh() {
        profiles.push(ShellProfile {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
            program: pwsh.to_string_lossy().into_owned(),
            args: vec!["-NoLogo".into()],
            working_dir: None,
            env: BTreeMap::new(),
            shell_integration: true,
            icon: "terminal".into(),
            wsl_distro: None,
            auto_discovered: true,
        });
    }

    if let Some(ps5) = find_powershell5() {
        profiles.push(ShellProfile {
            id: "powershell5".into(),
            name: "Windows PowerShell".into(),
            shell_kind: ShellKind::PowerShell5,
            program: ps5.to_string_lossy().into_owned(),
            args: vec!["-NoLogo".into()],
            working_dir: None,
            env: BTreeMap::new(),
            shell_integration: true,
            icon: "terminal".into(),
            wsl_distro: None,
            auto_discovered: true,
        });
    }

    if let Some(cmd) = find_cmd() {
        profiles.push(ShellProfile {
            id: "cmd".into(),
            name: "命令提示符".into(),
            shell_kind: ShellKind::Cmd,
            program: cmd.to_string_lossy().into_owned(),
            args: Vec::new(),
            working_dir: None,
            env: BTreeMap::new(),
            shell_integration: false,
            icon: "prompt".into(),
            wsl_distro: None,
            auto_discovered: true,
        });
    }

    profiles.extend(discover_wsl_profiles());

    if let Some(git_bash) = find_git_bash() {
        profiles.push(ShellProfile {
            id: "git-bash".into(),
            name: "Git Bash".into(),
            shell_kind: ShellKind::GitBash,
            program: git_bash.to_string_lossy().into_owned(),
            args: vec!["--login".into(), "-i".into()],
            working_dir: None,
            env: BTreeMap::new(),
            shell_integration: true,
            icon: "git".into(),
            wsl_distro: None,
            auto_discovered: true,
        });
    }

    if let Some(nu) = find_nushell() {
        profiles.push(ShellProfile {
            id: "nushell".into(),
            name: "NuShell".into(),
            shell_kind: ShellKind::NuShell,
            program: nu.to_string_lossy().into_owned(),
            args: Vec::new(),
            working_dir: None,
            env: BTreeMap::new(),
            shell_integration: true,
            icon: "terminal".into(),
            wsl_distro: None,
            auto_discovered: true,
        });
    }

    profiles
}

/// Find an executable by name along the `PATH` environment variable.
pub(crate) fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

fn find_pwsh() -> Option<PathBuf> {
    if let Some(path) = find_in_path("pwsh.exe") {
        return Some(path);
    }
    let mut candidates = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let pf = PathBuf::from(pf);
        candidates.push(pf.join(r"PowerShell\7\pwsh.exe"));
        candidates.push(pf.join(r"PowerShell\7-preview\pwsh.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Microsoft\WindowsApps\pwsh.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn find_powershell5() -> Option<PathBuf> {
    if let Some(path) = find_in_path("powershell.exe") {
        return Some(path);
    }
    let fallback = system_root().join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    fallback.is_file().then_some(fallback)
}

fn find_cmd() -> Option<PathBuf> {
    if let Some(path) = find_in_path("cmd.exe") {
        return Some(path);
    }
    let fallback = system_root().join(r"System32\cmd.exe");
    fallback.is_file().then_some(fallback)
}

fn find_wsl_exe() -> Option<PathBuf> {
    let sys = system_root().join(r"System32\wsl.exe");
    if sys.is_file() {
        return Some(sys);
    }
    find_in_path("wsl.exe")
}

/// Spawn `cmd` with piped stdout and bounded wall-clock `timeout`.
///
/// - Uses `Stdio::null()` for stdin/stderr and drains stdout on a background reader thread so the
///   child can never deadlock on a full pipe buffer.
/// - If `cmd` does not exit before `timeout`, kills and waits on the child process and returns
///   `None` without blocking startup.
fn run_command_stdout_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<Vec<u8>> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::debug!(%err, "failed to spawn discovery probe command");
            return None;
        }
    };

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = std::thread::Builder::new()
            .name("lovely-probe-stdout".into())
            .spawn(move || {
                let mut buf = Vec::new();
                let _ = stdout.read_to_end(&mut buf);
                let _ = tx.send(buf);
            });
    } else {
        let _ = tx.send(Vec::new());
    }

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    tracing::debug!(
                        code = ?status.code(),
                        "discovery probe command returned non-zero"
                    );
                    return None;
                }
                return Some(rx.recv_timeout(STDOUT_DRAIN_GRACE).unwrap_or_default());
            }
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    tracing::debug!(
                        timeout_ms = timeout.as_millis() as u64,
                        "discovery probe command timed out; killing child process"
                    );
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                let remaining = deadline.saturating_duration_since(now);
                std::thread::sleep(remaining.min(CHILD_POLL_INTERVAL));
            }
            Err(err) => {
                tracing::debug!(%err, "failed waiting on discovery probe command");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn discover_wsl_profiles() -> Vec<ShellProfile> {
    let Some(wsl_exe) = find_wsl_exe() else {
        return Vec::new();
    };

    let mut cmd = Command::new(&wsl_exe);
    cmd.args(["-l", "-q"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let Some(output) = run_command_stdout_with_timeout(&mut cmd, WSL_DISCOVERY_TIMEOUT) else {
        return Vec::new();
    };

    let distros = parse_wsl_distro_list(&output);
    let mut seen_ids = HashSet::new();
    let program = wsl_exe.to_string_lossy().into_owned();

    distros
        .into_iter()
        .map(|distro| {
            let id = unique_slug_id("wsl", &distro, &mut seen_ids);
            ShellProfile {
                id,
                name: format!("WSL · {distro}"),
                shell_kind: ShellKind::Wsl,
                program: program.clone(),
                args: vec!["-d".into(), distro.clone()],
                working_dir: None,
                env: BTreeMap::new(),
                shell_integration: true,
                icon: "terminal".into(),
                wsl_distro: Some(distro),
                auto_discovered: true,
            }
        })
        .collect()
}

/// Decode `wsl.exe -l -q` raw stdout (UTF-16LE with/without BOM, or UTF-8 when `WSL_UTF8=1`)
/// into concrete interactive distribution names, filtering out Docker helper distros.
pub fn parse_wsl_distro_list(raw: &[u8]) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }

    let decoded = decode_wsl_output(raw);
    let mut distros = Vec::new();
    let mut seen = HashSet::new();

    for line in decoded.lines() {
        let name = line
            .trim()
            .trim_start_matches('\u{feff}')
            .trim_matches('\0')
            .trim();
        if name.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower == "docker-desktop" || lower == "docker-desktop-data" {
            continue;
        }
        if seen.insert(lower) {
            distros.push(name.to_string());
        }
    }

    distros
}

fn decode_wsl_output(raw: &[u8]) -> String {
    // Explicit UTF-16LE BOM
    if raw.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16le(&raw[2..]);
    }
    // Explicit UTF-16BE BOM
    if raw.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // Explicit UTF-8 BOM
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&raw[3..]).into_owned();
    }
    // Heuristic: `wsl.exe -l -q` without `WSL_UTF8=1` outputs UTF-16LE without BOM,
    // which contains NUL high bytes on every ASCII character.
    if raw.len() >= 2 && raw.len().is_multiple_of(2) && raw.contains(&0) {
        return decode_utf16le(raw);
    }
    String::from_utf8_lossy(raw).into_owned()
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn find_git_bash() -> Option<PathBuf> {
    let mut candidates = Vec::new();

    #[cfg(windows)]
    if let Some(install) = git_install_path_from_registry() {
        candidates.push(install.join(r"bin\bash.exe"));
        candidates.push(install.join(r"usr\bin\bash.exe"));
    }

    // Derive from `git.exe` on PATH (`...\Git\cmd\git.exe` or `...\Git\bin\git.exe`)
    if let Some(git_exe) = find_in_path("git.exe")
        && let Some(parent) = git_exe.parent().and_then(Path::parent)
    {
        candidates.push(parent.join(r"bin\bash.exe"));
        candidates.push(parent.join(r"usr\bin\bash.exe"));
    }

    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let pf = PathBuf::from(pf);
        candidates.push(pf.join(r"Git\bin\bash.exe"));
        candidates.push(pf.join(r"Git\usr\bin\bash.exe"));
    }
    if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
        let pf86 = PathBuf::from(pf86);
        candidates.push(pf86.join(r"Git\bin\bash.exe"));
        candidates.push(pf86.join(r"Git\usr\bin\bash.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        candidates.push(local.join(r"Programs\Git\bin\bash.exe"));
        candidates.push(local.join(r"Programs\Git\usr\bin\bash.exe"));
    }

    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }

    // Finally check `bash.exe` on PATH, excluding System32/WindowsApps WSL shims.
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let lower = dir.to_string_lossy().to_ascii_lowercase();
            if lower.contains(r"\system32") || lower.contains(r"\windowsapps") {
                continue;
            }
            let candidate = dir.join("bash.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

#[cfg(windows)]
fn git_install_path_from_registry() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
        RegOpenKeyExW, RegQueryValueExW,
    };

    let subkey: Vec<u16> = r"SOFTWARE\GitForWindows".encode_utf16().chain([0]).collect();
    let value_name: Vec<u16> = "InstallPath".encode_utf16().chain([0]).collect();

    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: `subkey` is NUL-terminated UTF-16; `hkey` is closed if open succeeds.
        let status = unsafe { RegOpenKeyExW(root, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status != 0 {
            continue;
        }
        let mut ty: u32 = 0;
        let mut byte_len: u32 = 0;
        // SAFETY: queries required buffer size for `InstallPath` on open `hkey`.
        let size_status = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut ty,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if size_status == 0 && (ty == REG_SZ || ty == REG_EXPAND_SZ) && byte_len >= 2 {
            let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
            // SAFETY: `buf` holds at least `byte_len` bytes.
            let read_status = unsafe {
                RegQueryValueExW(
                    hkey,
                    value_name.as_ptr(),
                    std::ptr::null_mut(),
                    &mut ty,
                    buf.as_mut_ptr().cast::<u8>(),
                    &mut byte_len,
                )
            };
            // SAFETY: `hkey` was opened above.
            unsafe { RegCloseKey(hkey) };
            if read_status == 0 {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let path = String::from_utf16_lossy(&buf[..len]);
                if !path.trim().is_empty() {
                    return Some(PathBuf::from(path));
                }
            }
        } else {
            // SAFETY: `hkey` was opened above.
            unsafe { RegCloseKey(hkey) };
        }
    }
    None
}

fn find_nushell() -> Option<PathBuf> {
    if let Some(path) = find_in_path("nu.exe") {
        return Some(path);
    }
    let mut candidates = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join(r"nu\bin\nu.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\nu\bin\nu.exe"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(profile).join(r".cargo\bin\nu.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Convert a display name or alias into a stable lowercase ASCII slug.
pub(crate) fn slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "item".into()
    } else {
        out
    }
}

fn unique_slug_id(prefix: &str, text: &str, seen: &mut HashSet<String>) -> String {
    let base = format!("{prefix}-{}", slugify(text));
    if seen.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}-{suffix}");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Read and parse `%USERPROFILE%\.ssh\config` into `SshHostEntry` records.
///
/// Returns an empty list if the file does not exist or cannot be read.
pub fn parse_ssh_config() -> Vec<SshHostEntry> {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".ssh").join("config");
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let content = String::from_utf8_lossy(&bytes);
    parse_ssh_config_str(&content)
}

/// Parse OpenSSH `config` content into concrete `SshHostEntry` items.
///
/// - Parses `Host`, `HostName`, `User`, `Port`, and `IdentityFile`.
/// - Skips wildcard (`*`, `?`) and negated (`!`) host patterns and `Match` blocks.
/// - Follows OpenSSH first-match-wins semantics per alias.
pub fn parse_ssh_config_str(content: &str) -> Vec<SshHostEntry> {
    #[derive(Default)]
    struct PendingHost {
        alias: String,
        host_name: Option<String>,
        user: Option<String>,
        port: Option<u16>,
        identity_file: Option<String>,
    }

    let mut entries: Vec<PendingHost> = Vec::new();
    let mut active_indices: Vec<usize> = Vec::new();
    let mut alias_to_idx: BTreeMap<String, usize> = BTreeMap::new();

    for raw_line in content.trim_start_matches('\u{feff}').lines() {
        let line = strip_ssh_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let Some((keyword, rest)) = split_ssh_directive(line) else {
            continue;
        };

        if keyword.eq_ignore_ascii_case("host") {
            active_indices.clear();
            for token in split_ssh_tokens(rest) {
                if token.is_empty()
                    || token.contains('*')
                    || token.contains('?')
                    || token.starts_with('!')
                {
                    continue;
                }
                let key = token.to_ascii_lowercase();
                let idx = if let Some(&existing) = alias_to_idx.get(&key) {
                    existing
                } else {
                    let idx = entries.len();
                    entries.push(PendingHost {
                        alias: token,
                        ..PendingHost::default()
                    });
                    alias_to_idx.insert(key, idx);
                    idx
                };
                if !active_indices.contains(&idx) {
                    active_indices.push(idx);
                }
            }
            continue;
        }

        if keyword.eq_ignore_ascii_case("match") {
            active_indices.clear();
            continue;
        }

        if active_indices.is_empty() {
            continue;
        }

        let value = unquote_ssh_value(rest);
        if value.is_empty() {
            continue;
        }

        for &idx in &active_indices {
            let entry = &mut entries[idx];
            if keyword.eq_ignore_ascii_case("hostname") {
                if entry.host_name.is_none() {
                    entry.host_name = Some(value.clone());
                }
            } else if keyword.eq_ignore_ascii_case("user") {
                if entry.user.is_none() {
                    entry.user = Some(value.clone());
                }
            } else if keyword.eq_ignore_ascii_case("port") {
                if entry.port.is_none()
                    && let Ok(port) = value.parse::<u16>()
                    && port > 0
                {
                    entry.port = Some(port);
                }
            } else if keyword.eq_ignore_ascii_case("identityfile") && entry.identity_file.is_none()
            {
                entry.identity_file = Some(value.clone());
            }
        }
    }

    let mut seen_ids = HashSet::new();
    entries
        .into_iter()
        .map(|pending| {
            let id = unique_slug_id("ssh-config", &pending.alias, &mut seen_ids);
            let host_name = pending.host_name.unwrap_or_else(|| pending.alias.clone());
            SshHostEntry {
                id,
                alias: pending.alias,
                host_name,
                user: pending.user,
                port: pending.port.unwrap_or(22),
                identity_file: pending.identity_file,
                extra_args: Vec::new(),
                group: None,
                favorite: false,
                from_ssh_config: true,
            }
        })
        .collect()
}

fn strip_ssh_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut prev_ws = true;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                prev_ws = false;
            }
            '#' if !in_quotes && prev_ws => return &line[..idx],
            c => prev_ws = c.is_whitespace(),
        }
    }
    line
}

fn split_ssh_directive(line: &str) -> Option<(&str, &str)> {
    let split_idx = line
        .char_indices()
        .find_map(|(idx, ch)| (ch.is_ascii_whitespace() || ch == '=').then_some(idx))
        .unwrap_or(line.len());
    if split_idx == 0 {
        return None;
    }
    let keyword = &line[..split_idx];
    let mut rest = line[split_idx..].trim_start();
    if let Some(after_eq) = rest.strip_prefix('=') {
        rest = after_eq.trim_start();
    }
    Some((keyword, rest))
}

fn split_ssh_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;

    for ch in input.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_ascii_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn unquote_ssh_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        && !inner.contains('"')
    {
        inner.to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_shells_returns_stable_profiles_on_windows() {
        let shells = discover_shells();
        #[cfg(windows)]
        {
            assert!(!shells.is_empty(), "at least CMD/PowerShell should be found on Windows");
            let cmd = shells.iter().find(|p| p.id == "cmd");
            assert!(cmd.is_some(), "cmd.exe should be discovered on Windows");
            let cmd = cmd.unwrap();
            assert_eq!(cmd.shell_kind, ShellKind::Cmd);
            assert_eq!(cmd.name, "命令提示符");
            assert!(!cmd.shell_integration);
        }
        // IDs must be unique and non-empty.
        let mut ids = HashSet::new();
        for p in &shells {
            assert!(!p.id.is_empty());
            assert!(ids.insert(p.id.clone()), "duplicate profile id: {}", p.id);
        }
    }

    #[test]
    fn parse_wsl_distro_list_handles_utf16le_bom_and_utf8() {
        // UTF-16LE with BOM + Docker helper distros
        let text = "Ubuntu-24.04\r\ndocker-desktop\r\ndocker-desktop-data\r\nDebian\r\n";
        let mut utf16_bom = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16_bom.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(
            parse_wsl_distro_list(&utf16_bom),
            vec!["Ubuntu-24.04", "Debian"]
        );

        // UTF-16LE without BOM
        let mut utf16_no_bom = Vec::new();
        for unit in "Arch\r\nUbuntu\r\n".encode_utf16() {
            utf16_no_bom.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(parse_wsl_distro_list(&utf16_no_bom), vec!["Arch", "Ubuntu"]);

        // Plain UTF-8
        assert_eq!(
            parse_wsl_distro_list(b"Ubuntu\nNixOS\n"),
            vec!["Ubuntu", "NixOS"]
        );
    }

    #[test]
    fn parse_ssh_config_str_extracts_concrete_hosts_and_skips_wildcards() {
        let sample = r#"
# Global defaults (ignored because wildcard)
Host *
    ServerAliveInterval 60
    User global-ignored

Host prod-01 *.internal !bad-host
    HostName 10.0.0.12
    User deploy
    Port 2222
    IdentityFile "~/.ssh/id_prod"

Host staging=db
    HostName=192.168.1.50
    User = ops # inline comment
    Port=2200

Match host prod-01
    User should-not-override

Host bastion jumpbox
    HostName 203.0.113.10
    User admin

Host prod-01
    Port 9999
"#;

        let hosts = parse_ssh_config_str(sample);
        assert_eq!(hosts.len(), 4);

        assert_eq!(hosts[0].alias, "prod-01");
        assert_eq!(hosts[0].host_name, "10.0.0.12");
        assert_eq!(hosts[0].user.as_deref(), Some("deploy"));
        assert_eq!(hosts[0].port, 2222); // first match wins, not 9999
        assert_eq!(hosts[0].identity_file.as_deref(), Some("~/.ssh/id_prod"));
        assert!(hosts[0].from_ssh_config);

        assert_eq!(hosts[1].alias, "staging=db");
        assert_eq!(hosts[1].host_name, "192.168.1.50");
        assert_eq!(hosts[1].user.as_deref(), Some("ops"));
        assert_eq!(hosts[1].port, 2200);

        assert_eq!(hosts[2].alias, "bastion");
        assert_eq!(hosts[2].host_name, "203.0.113.10");
        assert_eq!(hosts[2].user.as_deref(), Some("admin"));
        assert_eq!(hosts[2].port, 22);

        assert_eq!(hosts[3].alias, "jumpbox");
        assert_eq!(hosts[3].host_name, "203.0.113.10");
    }

    #[test]
    fn parse_ssh_config_str_handles_utf8_bom_and_colliding_slugs() {
        let sample = "\u{feff}Host prod_1\n    HostName 10.0.0.1\nHost prod-1\n    HostName 10.0.0.2\nHost 服务器甲\n    HostName 10.0.0.3\nHost 服务器乙\n    HostName 10.0.0.4\n";
        let hosts = parse_ssh_config_str(sample);
        assert_eq!(hosts.len(), 4);
        assert_eq!(hosts[0].id, "ssh-config-prod-1");
        assert_eq!(hosts[1].id, "ssh-config-prod-1-2");
        assert_eq!(hosts[2].id, "ssh-config-item");
        assert_eq!(hosts[3].id, "ssh-config-item-2");
    }

    #[cfg(windows)]
    #[test]
    fn probe_command_timeout_kills_slow_child_and_captures_fast_output() {
        use std::os::windows::process::CommandExt;

        // 1. Fast successful command returns captured stdout cleanly.
        let mut fast = Command::new(system_root().join(r"System32\cmd.exe"));
        fast.args(["/C", "echo", "LOVELY_PROBE_OK"])
            .creation_flags(CREATE_NO_WINDOW);
        let out = run_command_stdout_with_timeout(&mut fast, Duration::from_secs(3))
            .expect("fast probe command should succeed");
        assert!(
            String::from_utf8_lossy(&out).contains("LOVELY_PROBE_OK"),
            "unexpected probe output: {:?}",
            String::from_utf8_lossy(&out)
        );

        // 2. Non-zero exit code returns None cleanly.
        let mut fail = Command::new(system_root().join(r"System32\cmd.exe"));
        fail.args(["/C", "exit", "1"])
            .creation_flags(CREATE_NO_WINDOW);
        assert!(run_command_stdout_with_timeout(&mut fail, Duration::from_secs(3)).is_none());

        // 3. Slow child (`ping -n 30 127.0.0.1`) is terminated promptly when timeout expires.
        let mut slow = Command::new(system_root().join(r"System32\ping.exe"));
        slow.args(["-n", "30", "127.0.0.1"])
            .creation_flags(CREATE_NO_WINDOW);
        let started = Instant::now();
        let res = run_command_stdout_with_timeout(&mut slow, Duration::from_millis(200));
        let elapsed = started.elapsed();
        assert!(res.is_none(), "slow probe command must time out and return None");
        assert!(
            elapsed < Duration::from_secs(3),
            "slow probe command was not killed promptly (elapsed={elapsed:?})"
        );
    }
}
