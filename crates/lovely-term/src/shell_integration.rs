//! Zero-invasive temporary shell integration scripts and built-in colorful prompt beautifier
//! for Windows shells (PowerShell 5.1 / 7+, Git Bash, WSL2 Bash/Zsh, and CMD).
//!
//! All temporary scripts and the live hot-reload `prompt.env` file live inside
//! `%TEMP%\lovelyshell-init\v1\` and are written atomically with LF line endings for POSIX
//! shells. User configuration files (`$PROFILE`, `.bashrc`, `.bash_profile`, `.zshrc`) are
//! NEVER modified and are always loaded first.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lovely_config::{PromptConfig, PromptStyle, ShellKind, ShellProfile};
use uuid::Uuid;

/// Prepared command launch specification ready for `portable_pty::CommandBuilder`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<String>,
    pub integration_injected: bool,
}

/// Canonical env value for a [`PromptStyle`].
pub const fn prompt_style_env_value(style: PromptStyle) -> &'static str {
    match style {
        PromptStyle::Powerline => "powerline",
        PromptStyle::Starship => "starship",
        PromptStyle::Minimal => "minimal",
        PromptStyle::Off => "off",
    }
}

/// Encode a sanitized custom prompt prefix into lowercase UTF-8 hex for safe transport
/// through `prompt.env` and shell environment variables (`LOVELYSHELL_PROMPT_PREFIX_HEX`).
pub fn encode_prompt_prefix_hex(raw: &str) -> String {
    use std::fmt::Write as _;
    let clean = PromptConfig::sanitize_prefix(raw);
    let mut out = String::with_capacity(clean.len() * 2);
    for b in clean.as_bytes() {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Build the 8 `LOVELYSHELL_PROMPT_*` environment key/value pairs for `prompt` and `is_dark`.
pub fn prompt_env_vars(prompt: &PromptConfig, is_dark: bool) -> [(&'static str, String); 8] {
    let threshold = prompt.duration_threshold_ms.clamp(100, 60_000);
    [
        (
            "LOVELYSHELL_PROMPT_STYLE",
            prompt_style_env_value(prompt.style).to_string(),
        ),
        (
            "LOVELYSHELL_PROMPT_GIT",
            if prompt.show_git { "1" } else { "0" }.to_string(),
        ),
        (
            "LOVELYSHELL_PROMPT_DURATION",
            if prompt.show_duration { "1" } else { "0" }.to_string(),
        ),
        (
            "LOVELYSHELL_PROMPT_EXIT",
            if prompt.show_exit_code { "1" } else { "0" }.to_string(),
        ),
        (
            "LOVELYSHELL_PROMPT_NERD",
            if prompt.nerd_icons { "1" } else { "0" }.to_string(),
        ),
        ("LOVELYSHELL_PROMPT_THRESHOLD_MS", threshold.to_string()),
        (
            "LOVELYSHELL_PROMPT_DARK",
            if is_dark { "1" } else { "0" }.to_string(),
        ),
        (
            "LOVELYSHELL_PROMPT_PREFIX_HEX",
            encode_prompt_prefix_hex(&prompt.prefix),
        ),
    ]
}

/// Format strictly LF-only `prompt.env` file contents consumed by live shell hooks.
pub fn format_prompt_env_file(prompt: &PromptConfig, is_dark: bool) -> String {
    let mut out = String::with_capacity(220);
    for (k, v) in prompt_env_vars(prompt, is_dark) {
        out.push_str(k);
        out.push('=');
        out.push_str(&v);
        out.push('\n');
    }
    out
}

/// Atomically write the LF-only live hot-reload prompt config file
/// (`%TEMP%\lovelyshell-init\v1\prompt.env`) so already-open shells pick up prompt
/// style and dark/light theme changes on the next prompt.
pub fn sync_prompt_env_file(prompt: &PromptConfig, is_dark: bool) -> std::io::Result<PathBuf> {
    sync_prompt_env_file_in_dir(&init_scripts_dir(), prompt, is_dark)
}

/// Deterministic helper writing `prompt.env` into `base_dir` (LF-only, atomic replace).
pub fn sync_prompt_env_file_in_dir(
    base_dir: &Path,
    prompt: &PromptConfig,
    is_dark: bool,
) -> std::io::Result<PathBuf> {
    let path = base_dir.join("prompt.env");
    let content = format_prompt_env_file(prompt, is_dark);
    write_script_if_needed(&path, content.as_bytes())?;
    Ok(path)
}

/// Build a ConPTY TrueColor `PROMPT` environment value for Windows `cmd.exe`.
///
/// Returns `None` when `prompt.style == PromptStyle::Off` so native `cmd.exe` defaults stay intact.
pub fn build_cmd_prompt_env(prompt: &PromptConfig, is_dark: bool) -> Option<String> {
    let custom = PromptConfig::sanitize_prefix(&prompt.prefix);
    let path_prefix = if !custom.is_empty() {
        format!("{} ", custom.replace('$', "$$"))
    } else if prompt.nerd_icons {
        "\u{F07C} ".to_string()
    } else {
        String::new()
    };
    match prompt.style {
        PromptStyle::Off => None,
        PromptStyle::Powerline => {
            let (pill_bg, pill_fg, arrow_fg) = if is_dark {
                ("49;72;115", "241;245;255", "93;211;158")
            } else {
                ("220;232;252", "27;58;107", "21;128;61")
            };
            Some(format!(
                "$E[38;2;{pill_bg}m\u{E0B6}$E[1;38;2;{pill_fg};48;2;{pill_bg}m {path_prefix}$P $E[0;38;2;{pill_bg}m\u{E0B4}$E[1;38;2;{arrow_fg}m \u{276F} $E[0m"
            ))
        }
        PromptStyle::Starship => {
            let (path_fg, arrow_fg) = if is_dark {
                ("122;168;255", "93;211;158")
            } else {
                ("29;86;184", "21;128;61")
            };
            Some(format!(
                "$E[1;38;2;{path_fg}m{path_prefix}$P$E[0m $E[1;38;2;{arrow_fg}m\u{276F}$E[0m "
            ))
        }
        PromptStyle::Minimal => {
            let (path_fg, arrow_fg) = if is_dark {
                ("156;176;214", "93;211;158")
            } else {
                ("55;77;115", "21;128;61")
            };
            Some(format!(
                "$E[38;2;{path_fg}m{path_prefix}$P$E[0m $E[1;38;2;{arrow_fg}m\u{276F}$E[0m "
            ))
        }
    }
}

/// Zero-invasive PowerShell 5.1 & PowerShell 7+ integration + built-in colorful prompt script.
///
/// Strictly avoids PowerShell 7-only syntax (no `` `e ``, `??`, or `?:`) and builds all Unicode
/// Powerline/prompt glyphs via `[char]0x....` so both PS 5.1 and PS 7+ render identically.
pub const PWSH_INIT_SCRIPT: &str = r#"# LovelyShell Zero-Invasive PowerShell Integration & Prompt Beautifier (PS 5.1 & PS 7+)
if ($global:__ls_shell_init_done) { return }
$global:__ls_shell_init_done = $true

try {
    $__ls_utf8 = New-Object System.Text.UTF8Encoding($false)
    [Console]::InputEncoding = $__ls_utf8
    [Console]::OutputEncoding = $__ls_utf8
    $global:OutputEncoding = $__ls_utf8
} catch {}

$global:__ls_esc = [char]0x1b
$global:__ls_bel = [char]0x07
$global:__ls_pl_left = [string][char]0xE0B6
$global:__ls_pl_arrow = [string][char]0xE0B0
$global:__ls_pl_right = [string][char]0xE0B4
$global:__ls_git_icon = [string][char]0xE0A0
$global:__ls_chev = [string][char]0x276F
$global:__ls_cross = [string][char]0x2717
$global:__ls_ellipsis = [string][char]0x2026
$global:__ls_up = [string][char]0x2191
$global:__ls_down = [string][char]0x2193
$global:__ls_nerd_dir = ([string][char]0xF07C) + ' '
$global:__ls_nerd_clock = ([string][char]0xF017) + ' '

$global:__ls_first_prompt = $true
$global:__ls_cmd_ran = $false
$global:__ls_err_count = $global:Error.Count
$global:__ls_orig_prompt = $function:prompt
$global:__ls_stopwatch = New-Object System.Diagnostics.Stopwatch
$global:__ls_git_cmd = $null
try {
    $g = Get-Command git -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -ne $g) { $global:__ls_git_cmd = $g.Source }
} catch {}

function global:__ls_escape_633([string]$s) {
    if ([string]::IsNullOrEmpty($s)) { return '' }
    $sb = New-Object System.Text.StringBuilder($s.Length)
    foreach ($ch in $s.ToCharArray()) {
        $code = [int]$ch
        if ($ch -eq '\') { [void]$sb.Append('\\') }
        elseif ($ch -eq ';') { [void]$sb.Append('\x3b') }
        elseif ($code -lt 0x20) { [void]$sb.AppendFormat('\x{0:x2}', $code) }
        else { [void]$sb.Append($ch) }
    }
    return $sb.ToString()
}

function global:__ls_osc7() {
    if ($PWD.Provider.Name -eq 'FileSystem') {
        $p = $PWD.ProviderPath -replace '\\', '/'
        $encoded = [System.Uri]::EscapeUriString($p) -replace '#', '%23' -replace '\?', '%3F'
        return "$global:__ls_esc]7;file://$env:COMPUTERNAME/$encoded$global:__ls_bel"
    }
    return ''
}

function global:__ls_decode_hex([string]$hex) {
    if ([string]::IsNullOrEmpty($hex)) { return '' }
    $clean = $hex.Trim()
    if (($clean.Length -eq 0) -or (($clean.Length % 2) -ne 0)) { return '' }
    try {
        $len = [int]($clean.Length / 2)
        $bytes = New-Object byte[] $len
        for ($i = 0; $i -lt $len; $i++) {
            $bytes[$i] = [System.Convert]::ToByte($clean.Substring($i * 2, 2), 16)
        }
        return [System.Text.Encoding]::UTF8.GetString($bytes)
    } catch {
        return ''
    }
}

function global:__ls_read_prompt_cfg() {
    $cfg = @{
        style = if ($env:LOVELYSHELL_PROMPT_STYLE) { $env:LOVELYSHELL_PROMPT_STYLE } else { 'powerline' }
        git = if ($env:LOVELYSHELL_PROMPT_GIT) { $env:LOVELYSHELL_PROMPT_GIT } else { '1' }
        duration = if ($env:LOVELYSHELL_PROMPT_DURATION) { $env:LOVELYSHELL_PROMPT_DURATION } else { '1' }
        exit = if ($env:LOVELYSHELL_PROMPT_EXIT) { $env:LOVELYSHELL_PROMPT_EXIT } else { '1' }
        nerd = if ($env:LOVELYSHELL_PROMPT_NERD) { $env:LOVELYSHELL_PROMPT_NERD } else { '0' }
        threshold = if ($env:LOVELYSHELL_PROMPT_THRESHOLD_MS) { $env:LOVELYSHELL_PROMPT_THRESHOLD_MS } else { '500' }
        dark = if ($env:LOVELYSHELL_PROMPT_DARK) { $env:LOVELYSHELL_PROMPT_DARK } else { '1' }
        prefix_hex = if ($env:LOVELYSHELL_PROMPT_PREFIX_HEX) { $env:LOVELYSHELL_PROMPT_PREFIX_HEX } else { '' }
    }
    $pf = $env:LOVELYSHELL_PROMPT_FILE
    if (-not [string]::IsNullOrEmpty($pf) -and [System.IO.File]::Exists($pf)) {
        try {
            $lines = [System.IO.File]::ReadAllLines($pf, [System.Text.Encoding]::UTF8)
            foreach ($line in $lines) {
                if ([string]::IsNullOrWhiteSpace($line)) { continue }
                $parts = $line -split '=', 2
                if ($parts.Length -ne 2) { continue }
                $k = $parts[0].Trim()
                $v = $parts[1].Trim()
                switch ($k) {
                    'LOVELYSHELL_PROMPT_STYLE' { $cfg.style = $v }
                    'LOVELYSHELL_PROMPT_GIT' { $cfg.git = $v }
                    'LOVELYSHELL_PROMPT_DURATION' { $cfg.duration = $v }
                    'LOVELYSHELL_PROMPT_EXIT' { $cfg.exit = $v }
                    'LOVELYSHELL_PROMPT_NERD' { $cfg.nerd = $v }
                    'LOVELYSHELL_PROMPT_THRESHOLD_MS' { $cfg.threshold = $v }
                    'LOVELYSHELL_PROMPT_DARK' { $cfg.dark = $v }
                    'LOVELYSHELL_PROMPT_PREFIX_HEX' { $cfg.prefix_hex = $v }
                }
            }
        } catch {}
    }
    return $cfg
}

function global:__ls_short_path([bool]$minimal) {
    $raw = if ($PWD.Provider.Name -eq 'FileSystem') { $PWD.ProviderPath } else { $PWD.Path }
    if ([string]::IsNullOrEmpty($raw)) { return '~' }
    $norm = ($raw -replace '\\', '/').TrimEnd('/')
    if ($norm -match '^[A-Za-z]:$') { $norm = "$norm/" }

    $homeNorm = ''
    if (-not [string]::IsNullOrEmpty($HOME)) {
        $homeNorm = ($HOME -replace '\\', '/').TrimEnd('/')
    }
    $inHome = $false
    if (-not [string]::IsNullOrEmpty($homeNorm)) {
        if ($norm.Equals($homeNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
            return '~'
        }
        if ($norm.StartsWith("$homeNorm/", [System.StringComparison]::OrdinalIgnoreCase)) {
            $norm = '~' + $norm.Substring($homeNorm.Length)
            $inHome = $true
        }
    }

    if ($minimal) {
        if ($norm -eq '~' -or $norm -match '^[A-Za-z]:/$') { return $norm }
        $idx = $norm.LastIndexOf('/')
        if ($idx -ge 0 -and $idx + 1 -lt $norm.Length) {
            return $norm.Substring($idx + 1)
        }
        return $norm
    }

    $parts = $norm.Split([char[]]@('/'), [System.StringSplitOptions]::RemoveEmptyEntries)
    if ($parts.Length -le 4) { return $norm }
    $head = if ($inHome) { '~' } else { $parts[0] }
    $p1 = $parts[$parts.Length - 2]
    $p2 = $parts[$parts.Length - 1]
    return "$head/$global:__ls_ellipsis/$p1/$p2"
}

function global:__ls_has_git_dir([string]$startDir) {
    $cur = $startDir
    for ($depth = 0; $depth -lt 24; $depth++) {
        if ([string]::IsNullOrEmpty($cur)) { return $false }
        $dotGit = [System.IO.Path]::Combine($cur, '.git')
        if ([System.IO.Directory]::Exists($dotGit) -or [System.IO.File]::Exists($dotGit)) {
            return $true
        }
        $parent = [System.IO.Path]::GetDirectoryName($cur)
        if ([string]::IsNullOrEmpty($parent) -or $parent -eq $cur) { return $false }
        $cur = $parent
    }
    return $false
}

function global:__ls_git_badge() {
    if ([string]::IsNullOrEmpty($global:__ls_git_cmd)) { return '' }
    if ($PWD.Provider.Name -ne 'FileSystem') { return '' }
    if (-not (& global:__ls_has_git_dir $PWD.ProviderPath)) { return '' }
    try {
        $lines = @(& $global:__ls_git_cmd --no-optional-locks status --porcelain=v2 --branch 2>$null)
        if ($LASTEXITCODE -ne 0 -or $lines.Count -eq 0) { return '' }
        $branch = ''
        $oid = ''
        $ahead = 0
        $behind = 0
        $dirty = $false
        foreach ($ln in $lines) {
            if ([string]::IsNullOrEmpty($ln)) { continue }
            if ($ln.StartsWith('# branch.head ')) {
                $branch = $ln.Substring(14).Trim()
            } elseif ($ln.StartsWith('# branch.oid ')) {
                $oid = $ln.Substring(13).Trim()
            } elseif ($ln.StartsWith('# branch.ab ')) {
                $ab = $ln.Substring(12).Trim().Split(' ')
                if ($ab.Length -ge 2) {
                    [void][int]::TryParse($ab[0].TrimStart('+'), [ref]$ahead)
                    [void][int]::TryParse($ab[1].TrimStart('-'), [ref]$behind)
                }
            } elseif (-not $ln.StartsWith('#')) {
                $dirty = $true
            }
        }
        if ($branch -eq '(detached)') {
            if ($oid.Length -ge 7) { $branch = '@' + $oid.Substring(0, 7) } else { $branch = '@HEAD' }
        }
        if ([string]::IsNullOrEmpty($branch)) { return '' }
        $out = "$global:__ls_git_icon $branch"
        if ($dirty) { $out += ' *' }
        if ($ahead -gt 0) { $out += " $global:__ls_up$ahead" }
        if ($behind -gt 0) { $out += " $global:__ls_down$behind" }
        return $out
    } catch {
        return ''
    }
}

function global:__ls_fmt_duration([long]$ms) {
    if ($ms -lt 1000) { return "${ms}ms" }
    if ($ms -lt 60000) {
        $sec = ([double]$ms / 1000.0).ToString('F1', [System.Globalization.CultureInfo]::InvariantCulture)
        return "${sec}s"
    }
    $totalSec = [long][Math]::Floor($ms / 1000.0)
    $mins = [long][Math]::Floor($totalSec / 60.0)
    $remSec = $totalSec % 60
    if ($mins -ge 60) {
        $hrs = [long][Math]::Floor($mins / 60.0)
        $remMin = $mins % 60
        return "${hrs}h${remMin}m"
    }
    return "${mins}m${remSec}s"
}

function global:__ls_render_prompt($cfg, [int]$exitCode, [bool]$ranCmd, [long]$elapsedMs) {
    $e = $global:__ls_esc
    $rst = "$e[0m"
    $isDark = ($cfg.dark -ne '0')
    $useNerd = ($cfg.nerd -eq '1')
    $style = "$($cfg.style)".ToLowerInvariant()

    if ($style -eq 'off') {
        if ($null -ne $global:__ls_orig_prompt) {
            return (& $global:__ls_orig_prompt)
        }
        return "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
    }

    $thresholdMs = 500
    [void][int]::TryParse($cfg.threshold, [ref]$thresholdMs)
    if ($thresholdMs -lt 100) { $thresholdMs = 100 }

    $chevRgb = if ($ranCmd -and $exitCode -ne 0) {
        if ($isDark) { '248;113;113' } else { '200;35;51' }
    } else {
        if ($isDark) { '93;211;158' } else { '21;128;61' }
    }

    $customPrefix = & global:__ls_decode_hex "$($cfg.prefix_hex)"
    $pathPrefix = if ($customPrefix.Length -gt 0) {
        "$customPrefix "
    } elseif ($useNerd) {
        $global:__ls_nerd_dir
    } else {
        ''
    }

    if ($style -eq 'minimal') {
        $p = "$pathPrefix$(& global:__ls_short_path $true)"
        $pathFg = if ($isDark) { '156;176;214' } else { '55;77;115' }
        return "$e[38;2;${pathFg}m$p$rst $e[1;38;2;${chevRgb}m$global:__ls_chev$rst "
    }

    $pathText = "$pathPrefix$(& global:__ls_short_path $false)"

    $gitText = if ($cfg.git -eq '1') { & global:__ls_git_badge } else { '' }
    $durText = ''
    if ($cfg.duration -eq '1' -and $ranCmd -and $elapsedMs -ge $thresholdMs) {
        $durText = & global:__ls_fmt_duration $elapsedMs
        if ($useNerd) { $durText = "$global:__ls_nerd_clock$durText" }
    }
    $errText = ''
    if ($cfg.exit -eq '1' -and $ranCmd -and $exitCode -ne 0) {
        $errText = "$global:__ls_cross $exitCode"
    }

    if ($style -eq 'starship') {
        $cPath = if ($isDark) { '122;168;255' } else { '29;86;184' }
        $cGit  = if ($isDark) { '196;165;255' } else { '106;57;181' }
        $cDur  = if ($isDark) { '242;190;107' } else { '154;91;6' }
        $cErr  = if ($isDark) { '248;113;113' } else { '200;35;51' }
        $sb = New-Object System.Text.StringBuilder
        [void]$sb.Append("$e[1;38;2;${cPath}m$pathText$rst")
        if ($gitText.Length -gt 0) { [void]$sb.Append(" $e[38;2;${cGit}m($gitText)$rst") }
        if ($durText.Length -gt 0) { [void]$sb.Append(" $e[38;2;${cDur}m$durText$rst") }
        if ($errText.Length -gt 0) { [void]$sb.Append(" $e[1;38;2;${cErr}m$errText$rst") }
        [void]$sb.Append(" $e[1;38;2;${chevRgb}m$global:__ls_chev$rst ")
        return $sb.ToString()
    }

    # Default: powerline rounded capsule segments
    if ($isDark) {
        $bgPath = '49;72;115';  $fgPath = '241;245;255'
        $bgGit  = '86;65;122';  $fgGit  = '245;238;255'
        $bgDur  = '138;96;36';  $fgDur  = '255;247;230'
        $bgErr  = '158;59;74';  $fgErr  = '255;241;243'
    } else {
        $bgPath = '220;232;252'; $fgPath = '27;58;107'
        $bgGit  = '232;223;251'; $fgGit  = '72;40;120'
        $bgDur  = '252;236;201'; $fgDur  = '110;68;9'
        $bgErr  = '250;220;224'; $fgErr  = '140;29;44'
    }

    $segs = New-Object System.Collections.ArrayList
    [void]$segs.Add(@($bgPath, $fgPath, $pathText))
    if ($gitText.Length -gt 0) { [void]$segs.Add(@($bgGit, $fgGit, $gitText)) }
    if ($durText.Length -gt 0) { [void]$segs.Add(@($bgDur, $fgDur, $durText)) }
    if ($errText.Length -gt 0) { [void]$segs.Add(@($bgErr, $fgErr, $errText)) }

    $sb = New-Object System.Text.StringBuilder
    $prevBg = ''
    for ($i = 0; $i -lt $segs.Count; $i++) {
        $seg = $segs[$i]
        $bg = $seg[0]; $fg = $seg[1]; $txt = $seg[2]
        if ($i -eq 0) {
            [void]$sb.Append("$e[38;2;${bg}m$global:__ls_pl_left")
        } else {
            [void]$sb.Append("$e[0;38;2;${prevBg};48;2;${bg}m$global:__ls_pl_arrow")
        }
        [void]$sb.Append("$e[1;38;2;${fg};48;2;${bg}m $txt ")
        $prevBg = $bg
    }
    [void]$sb.Append("$rst$e[38;2;${prevBg}m$global:__ls_pl_right$rst $e[1;38;2;${chevRgb}m$global:__ls_chev$rst ")
    return $sb.ToString()
}

function global:prompt {
    $ok = $?
    $ec = $global:LASTEXITCODE

    if ($ok) {
        $resolved_code = 0
    } elseif ($ec -is [int] -and $ec -ne 0 -and $global:Error.Count -eq $global:__ls_err_count) {
        $resolved_code = $ec
    } else {
        $resolved_code = 1
    }
    $global:__ls_err_count = $global:Error.Count

    $ran = [bool]$global:__ls_cmd_ran
    $elapsed_ms = -1
    if ($ran -and $global:__ls_stopwatch.IsRunning) {
        $elapsed_ms = [long]$global:__ls_stopwatch.ElapsedMilliseconds
        $global:__ls_stopwatch.Stop()
    }

    $prefix = ''
    if (-not $global:__ls_first_prompt) {
        if ($ran) {
            $prefix += "$global:__ls_esc]133;D;$resolved_code$global:__ls_bel"
        } else {
            $prefix += "$global:__ls_esc]133;D$global:__ls_bel"
        }
    }
    $global:__ls_first_prompt = $false
    $global:__ls_cmd_ran = $false

    $prefix += (& global:__ls_osc7)

    $cfg = & global:__ls_read_prompt_cfg
    $global:LASTEXITCODE = $ec
    $rendered = & global:__ls_render_prompt $cfg $resolved_code $ran $elapsed_ms
    $global:LASTEXITCODE = $ec

    return "$prefix$global:__ls_esc]133;A$global:__ls_bel$rendered$global:__ls_esc]133;B$global:__ls_bel"
}

if (Test-Path Function:\PSConsoleHostReadLine) {
    $global:__ls_orig_readline = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = & $global:__ls_orig_readline
        if (-not [string]::IsNullOrWhiteSpace($line)) {
            $global:__ls_cmd_ran = $true
            $global:__ls_stopwatch.Restart()
            $escaped = & global:__ls_escape_633 $line
            [Console]::Write("$global:__ls_esc]633;E;$escaped$global:__ls_bel$global:__ls_esc]133;C$global:__ls_bel")
        }
        return $line
    }
}
"#;

/// Zero-invasive Bash integration + built-in colorful prompt script
/// (shared by Git Bash & WSL2 Bash; strictly LF-only, all non-printing escapes wrapped in `\[...\]`).
pub const BASH_INIT_SCRIPT: &str = concat!(
    "# LovelyShell Zero-Invasive Bash Integration & Prompt Beautifier (Git Bash & WSL2 Bash)\n",
    "if [[ -n \"$__LS_BASH_INIT_DONE\" ]]; then return 0 2>/dev/null || exit 0; fi\n",
    "__LS_BASH_INIT_DONE=1\n\n",
    "if [[ -n \"$LOVELYSHELL_IS_LOGIN\" ]]; then\n",
    "    [[ -r /etc/profile ]] && . /etc/profile\n",
    "    if [[ -r \"$HOME/.bash_profile\" ]]; then\n",
    "        . \"$HOME/.bash_profile\"\n",
    "    elif [[ -r \"$HOME/.bash_login\" ]]; then\n",
    "        . \"$HOME/.bash_login\"\n",
    "    elif [[ -r \"$HOME/.profile\" ]]; then\n",
    "        . \"$HOME/.profile\"\n",
    "    elif [[ -r \"$HOME/.bashrc\" ]]; then\n",
    "        . \"$HOME/.bashrc\"\n",
    "    fi\n",
    "else\n",
    "    [[ -r \"$HOME/.bashrc\" ]] && . \"$HOME/.bashrc\"\n",
    "fi\n\n",
    "__ls_orig_ps1=\"$PS1\"\n",
    "__ls_in_prompt=1\n",
    "__ls_in_command=0\n",
    "__ls_initialized=0\n",
    "__ls_last_ec=0\n",
    "__ls_cmd_start_ms=0\n",
    "__ls_cmd_elapsed_ms=-1\n",
    "__ls_ran_cmd=0\n\n",
    "__ls_now_ms() {\n",
    "    if [[ -n \"${EPOCHREALTIME:-}\" ]]; then\n",
    "        local LC_ALL=C t=\"$EPOCHREALTIME\" sec frac\n",
    "        sec=\"${t%%.*}\"\n",
    "        frac=\"${t#*.}\"\n",
    "        frac=\"${frac:0:3}\"\n",
    "        while (( ${#frac} < 3 )); do frac+=\"0\"; done\n",
    "        printf '%s' \"$(( sec * 1000 + 10#$frac ))\"\n",
    "    else\n",
    "        printf '%s' \"$(( SECONDS * 1000 ))\"\n",
    "    fi\n",
    "}\n\n",
    "__ls_url_encode() {\n",
    "    local LC_ALL=C s=\"$1\" i c out=\"\"\n",
    "    for ((i = 0; i < ${#s}; i++)); do\n",
    "        c=\"${s:i:1}\"\n",
    "        case \"$c\" in\n",
    "            [a-zA-Z0-9._~:/-]) out+=\"$c\" ;;\n",
    "            *) printf -v c '%%%02X' \"'$c\"; out+=\"$c\" ;;\n",
    "        esac\n",
    "    done\n",
    "    printf '%s' \"$out\"\n",
    "}\n\n",
    "__ls_escape_633() {\n",
    "    local s=\"$1\"\n",
    "    s=\"${s//\\\\/\\\\\\\\}\"\n",
    "    s=\"${s//;/\\\\x3b}\"\n",
    "    s=\"${s//$'\\n'/\\\\x0a}\"\n",
    "    s=\"${s//$'\\r'/\\\\x0d}\"\n",
    "    printf '%s' \"$s\"\n",
    "}\n\n",
    "__ls_ps1_escape() {\n",
    "    local s=\"$1\" bs='\\' dl='$' bt='`'\n",
    "    s=\"${s//\"$bs\"/\"$bs$bs\"}\"\n",
    "    s=\"${s//\"$dl\"/\"$bs$dl\"}\"\n",
    "    s=\"${s//\"$bt\"/\"$bs$bt\"}\"\n",
    "    printf '%s' \"$s\"\n",
    "}\n\n",
    "__ls_decode_hex() {\n",
    "    local hex=\"$1\" i len=\"${#1}\" esc_seq=\"\"\n",
    "    (( len == 0 || len % 2 != 0 )) && return 0\n",
    "    [[ \"$hex\" =~ ^[0-9a-fA-F]+$ ]] || return 0\n",
    "    for ((i = 0; i < len; i += 2)); do\n",
    "        esc_seq+=\"\\\\x${hex:i:2}\"\n",
    "    done\n",
    "    printf '%b' \"$esc_seq\"\n",
    "}\n\n",
    "__ls_read_prompt_cfg() {\n",
    "    __ls_p_style=\"${LOVELYSHELL_PROMPT_STYLE:-powerline}\"\n",
    "    __ls_p_git=\"${LOVELYSHELL_PROMPT_GIT:-1}\"\n",
    "    __ls_p_dur=\"${LOVELYSHELL_PROMPT_DURATION:-1}\"\n",
    "    __ls_p_exit=\"${LOVELYSHELL_PROMPT_EXIT:-1}\"\n",
    "    __ls_p_nerd=\"${LOVELYSHELL_PROMPT_NERD:-0}\"\n",
    "    __ls_p_thresh=\"${LOVELYSHELL_PROMPT_THRESHOLD_MS:-500}\"\n",
    "    __ls_p_dark=\"${LOVELYSHELL_PROMPT_DARK:-1}\"\n",
    "    __ls_p_prefix_hex=\"${LOVELYSHELL_PROMPT_PREFIX_HEX:-}\"\n",
    "    if [[ -n \"${LOVELYSHELL_PROMPT_FILE:-}\" && -r \"$LOVELYSHELL_PROMPT_FILE\" ]]; then\n",
    "        local k v\n",
    "        while IFS='=' read -r k v; do\n",
    "            v=\"${v%$'\\r'}\"\n",
    "            case \"$k\" in\n",
    "                LOVELYSHELL_PROMPT_STYLE) __ls_p_style=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_GIT) __ls_p_git=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_DURATION) __ls_p_dur=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_EXIT) __ls_p_exit=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_NERD) __ls_p_nerd=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_THRESHOLD_MS) __ls_p_thresh=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_DARK) __ls_p_dark=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_PREFIX_HEX) __ls_p_prefix_hex=\"$v\" ;;\n",
    "            esac\n",
    "        done < \"$LOVELYSHELL_PROMPT_FILE\"\n",
    "    fi\n",
    "}\n\n",
    "__ls_short_path() {\n",
    "    local minimal=\"$1\" p=\"$PWD\" h=\"${HOME%/}\"\n",
    "    if [[ -n \"$h\" && \"$p\" == \"$h\" ]]; then\n",
    "        p=\"~\"\n",
    "    elif [[ -n \"$h\" && \"$p\" == \"$h/\"* ]]; then\n",
    "        p=\"~${p#\"$h\"}\"\n",
    "    fi\n",
    "    if [[ \"$minimal\" == \"1\" ]]; then\n",
    "        if [[ \"$p\" == \"~\" || \"$p\" == \"/\" ]]; then\n",
    "            printf '%s' \"$p\"\n",
    "        else\n",
    "            printf '%s' \"${p##*/}\"\n",
    "        fi\n",
    "        return\n",
    "    fi\n",
    "    local IFS='/'\n",
    "    local -a parts\n",
    "    read -ra parts <<< \"$p\"\n",
    "    local n=${#parts[@]}\n",
    "    local ell=$'\\xe2\\x80\\xa6'\n",
    "    if [[ \"$p\" == \"~\"* ]]; then\n",
    "        if (( n > 4 )); then\n",
    "            printf '%s' \"~/${ell}/${parts[n-2]}/${parts[n-1]}\"\n",
    "            return\n",
    "        fi\n",
    "    elif (( n > 5 )); then\n",
    "        printf '%s' \"/${parts[1]}/${ell}/${parts[n-2]}/${parts[n-1]}\"\n",
    "        return\n",
    "    fi\n",
    "    printf '%s' \"$p\"\n",
    "}\n\n",
    "__ls_has_git_dir() {\n",
    "    local d=\"$PWD\" depth=0\n",
    "    while (( depth < 24 )); do\n",
    "        if [[ -e \"$d/.git\" ]]; then return 0; fi\n",
    "        [[ -z \"$d\" || \"$d\" == \"/\" ]] && return 1\n",
    "        local next=\"${d%/*}\"\n",
    "        [[ \"$next\" == \"$d\" ]] && return 1\n",
    "        d=\"${next:-/}\"\n",
    "        (( depth++ ))\n",
    "    done\n",
    "    return 1\n",
    "}\n\n",
    "__ls_git_badge() {\n",
    "    __ls_has_git_dir || return 0\n",
    "    command -v git >/dev/null 2>&1 || return 0\n",
    "    local line branch=\"\" oid=\"\" ahead=0 behind=0 dirty=0\n",
    "    while IFS= read -r line; do\n",
    "        case \"$line\" in\n",
    "            '# branch.head '*) branch=\"${line#'# branch.head '}\" ;;\n",
    "            '# branch.oid '*) oid=\"${line#'# branch.oid '}\" ;;\n",
    "            '# branch.ab '*)\n",
    "                local ab=\"${line#'# branch.ab '}\"\n",
    "                local a=\"${ab%% *}\" b=\"${ab#* }\"\n",
    "                ahead=\"${a#+}\"; behind=\"${b#-}\"\n",
    "                ;;\n",
    "            '#'*|'') ;;\n",
    "            *) dirty=1 ;;\n",
    "        esac\n",
    "    done < <(git --no-optional-locks status --porcelain=v2 --branch 2>/dev/null)\n",
    "    if [[ \"$branch\" == \"(detached)\" ]]; then\n",
    "        if [[ -n \"$oid\" ]]; then branch=\"@${oid:0:7}\"; else branch=\"@HEAD\"; fi\n",
    "    fi\n",
    "    [[ -z \"$branch\" ]] && return 0\n",
    "    local out=$'\\xee\\x82\\xa0 '\"$branch\"\n",
    "    (( dirty )) && out+=\" *\"\n",
    "    (( ahead > 0 )) && out+=$' \\xe2\\x86\\x91'\"$ahead\"\n",
    "    (( behind > 0 )) && out+=$' \\xe2\\x86\\x93'\"$behind\"\n",
    "    printf '%s' \"$out\"\n",
    "}\n\n",
    "__ls_fmt_duration() {\n",
    "    local ms=\"$1\"\n",
    "    if (( ms < 1000 )); then\n",
    "        printf '%dms' \"$ms\"\n",
    "    elif (( ms < 60000 )); then\n",
    "        printf '%d.%ds' \"$(( ms / 1000 ))\" \"$(( (ms % 1000) / 100 ))\"\n",
    "    else\n",
    "        local sec=$(( ms / 1000 ))\n",
    "        local mins=$(( sec / 60 ))\n",
    "        local rem=$(( sec % 60 ))\n",
    "        if (( mins >= 60 )); then\n",
    "            printf '%dh%dm' \"$(( mins / 60 ))\" \"$(( mins % 60 ))\"\n",
    "        else\n",
    "            printf '%dm%ds' \"$mins\" \"$rem\"\n",
    "        fi\n",
    "    fi\n",
    "}\n\n",
    "__ls_build_ps1() {\n",
    "    __ls_read_prompt_cfg\n",
    "    if [[ \"$__ls_p_style\" == \"off\" ]]; then\n",
    "        if [[ \"$__ls_orig_ps1\" == *$'\\x1b]133;A'* ]]; then\n",
    "            PS1=\"$__ls_orig_ps1\"\n",
    "        else\n",
    "            PS1='\\[\\e]133;A\\a\\]'\"$__ls_orig_ps1\"'\\[\\e]133;B\\a\\]'\n",
    "        fi\n",
    "        return\n",
    "    fi\n",
    "    local is_dark=1; [[ \"$__ls_p_dark\" == \"0\" ]] && is_dark=0\n",
    "    local thresh=\"$__ls_p_thresh\"\n",
    "    [[ \"$thresh\" =~ ^[0-9]+$ ]] || thresh=500\n",
    "    (( thresh < 100 )) && thresh=100\n",
    "    local esc=$'\\x1b'\n",
    "    local rst=\"\\[${esc}[0m\\]\"\n",
    "    local chev=$'\\xe2\\x9d\\xaf' cross=$'\\xe2\\x9c\\x97'\n",
    "    local pl_l=$'\\xee\\x82\\xb6' pl_a=$'\\xee\\x82\\xb0' pl_r=$'\\xee\\x82\\xb4'\n",
    "    local chev_rgb\n",
    "    if (( __ls_ran_cmd && __ls_last_ec != 0 )); then\n",
    "        if (( is_dark )); then chev_rgb='248;113;113'; else chev_rgb='200;35;51'; fi\n",
    "    else\n",
    "        if (( is_dark )); then chev_rgb='93;211;158'; else chev_rgb='21;128;61'; fi\n",
    "    fi\n",
    "    local custom_prefix path_prefix=\"\"\n",
    "    custom_prefix=\"$(__ls_decode_hex \"$__ls_p_prefix_hex\")\"\n",
    "    if [[ -n \"$custom_prefix\" ]]; then\n",
    "        path_prefix=\"${custom_prefix} \"\n",
    "    elif [[ \"$__ls_p_nerd\" == \"1\" ]]; then\n",
    "        path_prefix=$'\\xef\\x81\\xbc '\n",
    "    fi\n",
    "    local body=\"\"\n",
    "    if [[ \"$__ls_p_style\" == \"minimal\" ]]; then\n",
    "        local p_rgb p_txt\n",
    "        if (( is_dark )); then p_rgb='156;176;214'; else p_rgb='55;77;115'; fi\n",
    "        p_txt=\"$(__ls_ps1_escape \"${path_prefix}$(__ls_short_path 1)\")\"\n",
    "        body=\"\\[${esc}[38;2;${p_rgb}m\\]${p_txt}${rst} \\[${esc}[1;38;2;${chev_rgb}m\\]${chev}${rst} \"\n",
    "    else\n",
    "        local path_txt git_txt=\"\" dur_txt=\"\" err_txt=\"\"\n",
    "        path_txt=\"$(__ls_ps1_escape \"${path_prefix}$(__ls_short_path 0)\")\"\n",
    "        if [[ \"$__ls_p_git\" == \"1\" ]]; then\n",
    "            git_txt=\"$(__ls_ps1_escape \"$(__ls_git_badge)\")\"\n",
    "        fi\n",
    "        if [[ \"$__ls_p_dur\" == \"1\" ]] && (( __ls_ran_cmd && __ls_cmd_elapsed_ms >= thresh )); then\n",
    "            dur_txt=\"$(__ls_fmt_duration \"$__ls_cmd_elapsed_ms\")\"\n",
    "            [[ \"$__ls_p_nerd\" == \"1\" ]] && dur_txt=$'\\xef\\x80\\x97 '\"$dur_txt\"\n",
    "        fi\n",
    "        if [[ \"$__ls_p_exit\" == \"1\" ]] && (( __ls_ran_cmd && __ls_last_ec != 0 )); then\n",
    "            err_txt=\"${cross} ${__ls_last_ec}\"\n",
    "        fi\n",
    "        if [[ \"$__ls_p_style\" == \"starship\" ]]; then\n",
    "            local c_p c_g c_d c_e\n",
    "            if (( is_dark )); then\n",
    "                c_p='122;168;255'; c_g='196;165;255'; c_d='242;190;107'; c_e='248;113;113'\n",
    "            else\n",
    "                c_p='29;86;184'; c_g='106;57;181'; c_d='154;91;6'; c_e='200;35;51'\n",
    "            fi\n",
    "            body=\"\\[${esc}[1;38;2;${c_p}m\\]${path_txt}${rst}\"\n",
    "            [[ -n \"$git_txt\" ]] && body+=\" \\[${esc}[38;2;${c_g}m\\](${git_txt})${rst}\"\n",
    "            [[ -n \"$dur_txt\" ]] && body+=\" \\[${esc}[38;2;${c_d}m\\]${dur_txt}${rst}\"\n",
    "            [[ -n \"$err_txt\" ]] && body+=\" \\[${esc}[1;38;2;${c_e}m\\]${err_txt}${rst}\"\n",
    "            body+=\" \\[${esc}[1;38;2;${chev_rgb}m\\]${chev}${rst} \"\n",
    "        else\n",
    "            local bg_p fg_p bg_g fg_g bg_d fg_d bg_e fg_e\n",
    "            if (( is_dark )); then\n",
    "                bg_p='49;72;115'; fg_p='241;245;255'\n",
    "                bg_g='86;65;122'; fg_g='245;238;255'\n",
    "                bg_d='138;96;36'; fg_d='255;247;230'\n",
    "                bg_e='158;59;74'; fg_e='255;241;243'\n",
    "            else\n",
    "                bg_p='220;232;252'; fg_p='27;58;107'\n",
    "                bg_g='232;223;251'; fg_g='72;40;120'\n",
    "                bg_d='252;236;201'; fg_d='110;68;9'\n",
    "                bg_e='250;220;224'; fg_e='140;29;44'\n",
    "            fi\n",
    "            local prev_bg=\"$bg_p\"\n",
    "            body=\"\\[${esc}[38;2;${bg_p}m\\]${pl_l}\\[${esc}[1;38;2;${fg_p};48;2;${bg_p}m\\] ${path_txt} \"\n",
    "            if [[ -n \"$git_txt\" ]]; then\n",
    "                body+=\"\\[${esc}[0;38;2;${prev_bg};48;2;${bg_g}m\\]${pl_a}\\[${esc}[1;38;2;${fg_g};48;2;${bg_g}m\\] ${git_txt} \"\n",
    "                prev_bg=\"$bg_g\"\n",
    "            fi\n",
    "            if [[ -n \"$dur_txt\" ]]; then\n",
    "                body+=\"\\[${esc}[0;38;2;${prev_bg};48;2;${bg_d}m\\]${pl_a}\\[${esc}[1;38;2;${fg_d};48;2;${bg_d}m\\] ${dur_txt} \"\n",
    "                prev_bg=\"$bg_d\"\n",
    "            fi\n",
    "            if [[ -n \"$err_txt\" ]]; then\n",
    "                body+=\"\\[${esc}[0;38;2;${prev_bg};48;2;${bg_e}m\\]${pl_a}\\[${esc}[1;38;2;${fg_e};48;2;${bg_e}m\\] ${err_txt} \"\n",
    "                prev_bg=\"$bg_e\"\n",
    "            fi\n",
    "            body+=\"${rst}\\[${esc}[38;2;${prev_bg}m\\]${pl_r}${rst} \\[${esc}[1;38;2;${chev_rgb}m\\]${chev}${rst} \"\n",
    "        fi\n",
    "    fi\n",
    "    PS1='\\[\\e]133;A\\a\\]'\"${body}\"'\\[\\e]133;B\\a\\]'\n",
    "}\n\n",
    "__ls_emit_osc7() {\n",
    "    local p\n",
    "    if [[ \"$OSTYPE\" == msys* || \"$OSTYPE\" == cygwin* ]]; then\n",
    "        p=\"/$(pwd -W 2>/dev/null || printf '%s' \"$PWD\")\"\n",
    "    else\n",
    "        p=\"$PWD\"\n",
    "    fi\n",
    "    printf '\\e]7;file://%s%s\\a' \"${HOSTNAME:-localhost}\" \"$(__ls_url_encode \"$p\")\"\n",
    "}\n\n",
    "__ls_preexec() {\n",
    "    [[ \"$__ls_in_prompt\" == \"1\" || \"$__ls_in_command\" == \"1\" ]] && return\n",
    "    [[ -n \"$COMP_LINE\" ]] && return\n",
    "    case \"$BASH_COMMAND\" in\n",
    "        __ls_*) return ;;\n",
    "    esac\n",
    "    __ls_in_command=1\n",
    "    __ls_cmd_start_ms=\"$(__ls_now_ms)\"\n",
    "    printf '\\e]633;E;%s\\a\\e]133;C\\a' \"$(__ls_escape_633 \"$BASH_COMMAND\")\"\n",
    "}\n\n",
    "__ls_prompt_start() {\n",
    "    local ec=$?\n",
    "    __ls_last_ec=\"$ec\"\n",
    "    __ls_in_prompt=1\n",
    "    __ls_ran_cmd=\"$__ls_in_command\"\n",
    "    __ls_cmd_elapsed_ms=-1\n",
    "    if [[ \"$__ls_initialized\" == \"1\" ]]; then\n",
    "        if [[ \"$__ls_in_command\" == \"1\" ]]; then\n",
    "            local now_ms=\"$(__ls_now_ms)\"\n",
    "            __ls_cmd_elapsed_ms=$(( now_ms - __ls_cmd_start_ms ))\n",
    "            (( __ls_cmd_elapsed_ms < 0 )) && __ls_cmd_elapsed_ms=0\n",
    "            printf '\\e]133;D;%d\\a' \"$ec\"\n",
    "        else\n",
    "            printf '\\e]133;D\\a'\n",
    "        fi\n",
    "    fi\n",
    "    __ls_emit_osc7\n",
    "    return \"$ec\"\n",
    "}\n\n",
    "__ls_prompt_end() {\n",
    "    __ls_build_ps1\n",
    "    __ls_initialized=1\n",
    "    __ls_in_command=0\n",
    "    __ls_in_prompt=0\n",
    "}\n\n",
    "if [[ \"$(declare -p PROMPT_COMMAND 2>/dev/null)\" =~ \"declare -a\" ]]; then\n",
    "    PROMPT_COMMAND=(__ls_prompt_start \"${PROMPT_COMMAND[@]}\" __ls_prompt_end)\n",
    "elif [[ -n \"$PROMPT_COMMAND\" ]]; then\n",
    "    PROMPT_COMMAND=\"__ls_prompt_start; ${PROMPT_COMMAND%;}; __ls_prompt_end\"\n",
    "else\n",
    "    PROMPT_COMMAND=\"__ls_prompt_start; __ls_prompt_end\"\n",
    "fi\n\n",
    "trap '__ls_preexec' DEBUG\n"
);

const ZSH_ENV_SCRIPT: &str =
    "[[ -r \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zshenv\" ]] && . \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zshenv\"\n";
const ZSH_PROFILE_SCRIPT: &str =
    "[[ -r \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zprofile\" ]] && . \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zprofile\"\n";
const ZSH_LOGIN_SCRIPT: &str =
    "[[ -r \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zlogin\" ]] && . \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zlogin\"\n";

/// Zero-invasive Zsh `.zshrc` wrapper + built-in colorful prompt beautifier loaded via
/// `ZDOTDIR` delegation (strictly LF-only, all non-printing escapes wrapped in `%{...%}`).
pub const ZSH_RC_SCRIPT: &str = concat!(
    "if [[ -n \"$LOVELYSHELL_ORIG_ZDOTDIR\" && \"$LOVELYSHELL_ORIG_ZDOTDIR\" != \"$HOME\" ]]; then\n",
    "    export ZDOTDIR=\"$LOVELYSHELL_ORIG_ZDOTDIR\"\n",
    "else\n",
    "    unset ZDOTDIR\n",
    "fi\n",
    "[[ -r \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zshrc\" ]] && . \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zshrc\"\n\n",
    "autoload -Uz add-zsh-hook\n",
    "zmodload -F zsh/datetime p:EPOCHREALTIME 2>/dev/null || true\n",
    "typeset -g __ls_orig_prompt=\"$PROMPT\"\n",
    "typeset -g __ls_zsh_init=0\n",
    "typeset -g __ls_zsh_cmd_ran=0\n",
    "typeset -g __ls_zsh_cmd_start_ms=0\n\n",
    "__ls_zsh_now_ms() {\n",
    "    if [[ -n \"${EPOCHREALTIME:-}\" ]]; then\n",
    "        local LC_ALL=C t=\"$EPOCHREALTIME\" sec frac\n",
    "        sec=\"${t%%.*}\"\n",
    "        frac=\"${t#*.}\"\n",
    "        frac=\"${frac[1,3]}\"\n",
    "        while (( ${#frac} < 3 )); do frac+=\"0\"; done\n",
    "        print -rn -- \"$(( sec * 1000 + 10#$frac ))\"\n",
    "    else\n",
    "        print -rn -- \"$(( SECONDS * 1000 ))\"\n",
    "    fi\n",
    "}\n\n",
    "__ls_zsh_escape_prompt() {\n",
    "    local s=\"$1\" bs='\\' dl='$' bt='`'\n",
    "    s=\"${s//%/%%}\"\n",
    "    s=\"${s//\"$dl\"/\"$bs$dl\"}\"\n",
    "    s=\"${s//\"$bt\"/\"$bs$bt\"}\"\n",
    "    print -rn -- \"$s\"\n",
    "}\n\n",
    "__ls_zsh_decode_hex() {\n",
    "    local hex=\"$1\" i len=\"${#1}\" esc_seq=\"\"\n",
    "    (( len == 0 || len % 2 != 0 )) && return 0\n",
    "    [[ \"$hex\" =~ ^[0-9a-fA-F]+$ ]] || return 0\n",
    "    for ((i = 1; i <= len; i += 2)); do\n",
    "        esc_seq+=\"\\\\x${hex[i,i+1]}\"\n",
    "    done\n",
    "    printf '%b' \"$esc_seq\"\n",
    "}\n\n",
    "__ls_zsh_read_prompt_cfg() {\n",
    "    __ls_p_style=\"${LOVELYSHELL_PROMPT_STYLE:-powerline}\"\n",
    "    __ls_p_git=\"${LOVELYSHELL_PROMPT_GIT:-1}\"\n",
    "    __ls_p_dur=\"${LOVELYSHELL_PROMPT_DURATION:-1}\"\n",
    "    __ls_p_exit=\"${LOVELYSHELL_PROMPT_EXIT:-1}\"\n",
    "    __ls_p_nerd=\"${LOVELYSHELL_PROMPT_NERD:-0}\"\n",
    "    __ls_p_thresh=\"${LOVELYSHELL_PROMPT_THRESHOLD_MS:-500}\"\n",
    "    __ls_p_dark=\"${LOVELYSHELL_PROMPT_DARK:-1}\"\n",
    "    __ls_p_prefix_hex=\"${LOVELYSHELL_PROMPT_PREFIX_HEX:-}\"\n",
    "    if [[ -n \"${LOVELYSHELL_PROMPT_FILE:-}\" && -r \"$LOVELYSHELL_PROMPT_FILE\" ]]; then\n",
    "        local k v\n",
    "        while IFS='=' read -r k v; do\n",
    "            v=\"${v%$'\\r'}\"\n",
    "            case \"$k\" in\n",
    "                LOVELYSHELL_PROMPT_STYLE) __ls_p_style=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_GIT) __ls_p_git=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_DURATION) __ls_p_dur=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_EXIT) __ls_p_exit=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_NERD) __ls_p_nerd=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_THRESHOLD_MS) __ls_p_thresh=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_DARK) __ls_p_dark=\"$v\" ;;\n",
    "                LOVELYSHELL_PROMPT_PREFIX_HEX) __ls_p_prefix_hex=\"$v\" ;;\n",
    "            esac\n",
    "        done < \"$LOVELYSHELL_PROMPT_FILE\"\n",
    "    fi\n",
    "}\n\n",
    "__ls_zsh_short_path() {\n",
    "    local minimal=\"$1\" p=\"$PWD\" h=\"${HOME%/}\"\n",
    "    if [[ -n \"$h\" && \"$p\" == \"$h\" ]]; then\n",
    "        p=\"~\"\n",
    "    elif [[ -n \"$h\" && \"$p\" == \"$h/\"* ]]; then\n",
    "        p=\"~${p#\"$h\"}\"\n",
    "    fi\n",
    "    if [[ \"$minimal\" == \"1\" ]]; then\n",
    "        if [[ \"$p\" == \"~\" || \"$p\" == \"/\" ]]; then\n",
    "            print -rn -- \"$p\"\n",
    "        else\n",
    "            print -rn -- \"${p:t}\"\n",
    "        fi\n",
    "        return\n",
    "    fi\n",
    "    local -a parts\n",
    "    parts=(${(s:/:)p})\n",
    "    local ell=$'\\xe2\\x80\\xa6'\n",
    "    if [[ \"$p\" == \"~\"* ]]; then\n",
    "        if (( ${#parts} > 4 )); then\n",
    "            print -rn -- \"~/${ell}/${parts[-2]}/${parts[-1]}\"\n",
    "            return\n",
    "        fi\n",
    "    elif (( ${#parts} > 4 )); then\n",
    "        print -rn -- \"/${parts[1]}/${ell}/${parts[-2]}/${parts[-1]}\"\n",
    "        return\n",
    "    fi\n",
    "    print -rn -- \"$p\"\n",
    "}\n\n",
    "__ls_zsh_has_git_dir() {\n",
    "    local d=\"$PWD\" depth=0\n",
    "    while (( depth < 24 )); do\n",
    "        [[ -e \"$d/.git\" ]] && return 0\n",
    "        [[ -z \"$d\" || \"$d\" == \"/\" ]] && return 1\n",
    "        local next=\"${d:h}\"\n",
    "        [[ \"$next\" == \"$d\" ]] && return 1\n",
    "        d=\"$next\"\n",
    "        (( depth++ ))\n",
    "    done\n",
    "    return 1\n",
    "}\n\n",
    "__ls_zsh_git_badge() {\n",
    "    __ls_zsh_has_git_dir || return 0\n",
    "    (( $+commands[git] )) || return 0\n",
    "    local line branch=\"\" oid=\"\" ahead=0 behind=0 dirty=0\n",
    "    while IFS= read -r line; do\n",
    "        case \"$line\" in\n",
    "            '# branch.head '*) branch=\"${line#'# branch.head '}\" ;;\n",
    "            '# branch.oid '*) oid=\"${line#'# branch.oid '}\" ;;\n",
    "            '# branch.ab '*)\n",
    "                local ab=\"${line#'# branch.ab '}\"\n",
    "                local a=\"${ab%% *}\" b=\"${ab#* }\"\n",
    "                ahead=\"${a#+}\"; behind=\"${b#-}\"\n",
    "                ;;\n",
    "            '#'*|'') ;;\n",
    "            *) dirty=1 ;;\n",
    "        esac\n",
    "    done < <(git --no-optional-locks status --porcelain=v2 --branch 2>/dev/null)\n",
    "    if [[ \"$branch\" == \"(detached)\" ]]; then\n",
    "        if [[ -n \"$oid\" ]]; then branch=\"@${oid[1,7]}\"; else branch=\"@HEAD\"; fi\n",
    "    fi\n",
    "    [[ -z \"$branch\" ]] && return 0\n",
    "    local out=$'\\xee\\x82\\xa0 '\"$branch\"\n",
    "    (( dirty )) && out+=\" *\"\n",
    "    (( ahead > 0 )) && out+=$' \\xe2\\x86\\x91'\"$ahead\"\n",
    "    (( behind > 0 )) && out+=$' \\xe2\\x86\\x93'\"$behind\"\n",
    "    print -rn -- \"$out\"\n",
    "}\n\n",
    "__ls_zsh_fmt_duration() {\n",
    "    local ms=\"$1\"\n",
    "    if (( ms < 1000 )); then\n",
    "        print -rn -- \"${ms}ms\"\n",
    "    elif (( ms < 60000 )); then\n",
    "        print -rn -- \"$(( ms / 1000 )).$(( (ms % 1000) / 100 ))s\"\n",
    "    else\n",
    "        local sec=$(( ms / 1000 ))\n",
    "        local mins=$(( sec / 60 ))\n",
    "        local rem=$(( sec % 60 ))\n",
    "        if (( mins >= 60 )); then\n",
    "            print -rn -- \"$(( mins / 60 ))h$(( mins % 60 ))m\"\n",
    "        else\n",
    "            print -rn -- \"${mins}m${rem}s\"\n",
    "        fi\n",
    "    fi\n",
    "}\n\n",
    "__ls_zsh_build_prompt() {\n",
    "    local ec=\"$1\" ran=\"$2\" elapsed_ms=\"$3\"\n",
    "    __ls_zsh_read_prompt_cfg\n",
    "    if [[ \"$__ls_p_style\" == \"off\" ]]; then\n",
    "        if [[ \"$__ls_orig_prompt\" == *$'\\x1b]133;A'* ]]; then\n",
    "            PROMPT=\"$__ls_orig_prompt\"\n",
    "        else\n",
    "            PROMPT=$'%{\\e]133;A\\a%}'\"${__ls_orig_prompt}\"$'%{\\e]133;B\\a%}'\n",
    "        fi\n",
    "        return\n",
    "    fi\n",
    "    local is_dark=1; [[ \"$__ls_p_dark\" == \"0\" ]] && is_dark=0\n",
    "    local thresh=\"$__ls_p_thresh\"\n",
    "    [[ \"$thresh\" == <-> ]] || thresh=500\n",
    "    (( thresh < 100 )) && thresh=100\n",
    "    local esc=$'\\x1b' rst=$'%{\\x1b[0m%}'\n",
    "    local chev=$'\\xe2\\x9d\\xaf' cross=$'\\xe2\\x9c\\x97'\n",
    "    local pl_l=$'\\xee\\x82\\xb6' pl_a=$'\\xee\\x82\\xb0' pl_r=$'\\xee\\x82\\xb4'\n",
    "    local chev_rgb\n",
    "    if (( ran && ec != 0 )); then\n",
    "        if (( is_dark )); then chev_rgb='248;113;113'; else chev_rgb='200;35;51'; fi\n",
    "    else\n",
    "        if (( is_dark )); then chev_rgb='93;211;158'; else chev_rgb='21;128;61'; fi\n",
    "    fi\n",
    "    local custom_prefix path_prefix=\"\"\n",
    "    custom_prefix=\"$(__ls_zsh_decode_hex \"$__ls_p_prefix_hex\")\"\n",
    "    if [[ -n \"$custom_prefix\" ]]; then\n",
    "        path_prefix=\"${custom_prefix} \"\n",
    "    elif [[ \"$__ls_p_nerd\" == \"1\" ]]; then\n",
    "        path_prefix=$'\\xef\\x81\\xbc '\n",
    "    fi\n",
    "    local body=\"\"\n",
    "    if [[ \"$__ls_p_style\" == \"minimal\" ]]; then\n",
    "        local p_rgb p_txt\n",
    "        if (( is_dark )); then p_rgb='156;176;214'; else p_rgb='55;77;115'; fi\n",
    "        p_txt=\"$(__ls_zsh_escape_prompt \"${path_prefix}$(__ls_zsh_short_path 1)\")\"\n",
    "        body=\"%{${esc}[38;2;${p_rgb}m%}${p_txt}${rst} %{${esc}[1;38;2;${chev_rgb}m%}${chev}${rst} \"\n",
    "    else\n",
    "        local path_txt git_txt=\"\" dur_txt=\"\" err_txt=\"\"\n",
    "        path_txt=\"$(__ls_zsh_escape_prompt \"${path_prefix}$(__ls_zsh_short_path 0)\")\"\n",
    "        if [[ \"$__ls_p_git\" == \"1\" ]]; then\n",
    "            git_txt=\"$(__ls_zsh_escape_prompt \"$(__ls_zsh_git_badge)\")\"\n",
    "        fi\n",
    "        if [[ \"$__ls_p_dur\" == \"1\" ]] && (( ran && elapsed_ms >= thresh )); then\n",
    "            dur_txt=\"$(__ls_zsh_fmt_duration \"$elapsed_ms\")\"\n",
    "            [[ \"$__ls_p_nerd\" == \"1\" ]] && dur_txt=$'\\xef\\x80\\x97 '\"$dur_txt\"\n",
    "        fi\n",
    "        if [[ \"$__ls_p_exit\" == \"1\" ]] && (( ran && ec != 0 )); then\n",
    "            err_txt=\"${cross} ${ec}\"\n",
    "        fi\n",
    "        if [[ \"$__ls_p_style\" == \"starship\" ]]; then\n",
    "            local c_p c_g c_d c_e\n",
    "            if (( is_dark )); then\n",
    "                c_p='122;168;255'; c_g='196;165;255'; c_d='242;190;107'; c_e='248;113;113'\n",
    "            else\n",
    "                c_p='29;86;184'; c_g='106;57;181'; c_d='154;91;6'; c_e='200;35;51'\n",
    "            fi\n",
    "            body=\"%{${esc}[1;38;2;${c_p}m%}${path_txt}${rst}\"\n",
    "            [[ -n \"$git_txt\" ]] && body+=\" %{${esc}[38;2;${c_g}m%}(${git_txt})${rst}\"\n",
    "            [[ -n \"$dur_txt\" ]] && body+=\" %{${esc}[38;2;${c_d}m%}${dur_txt}${rst}\"\n",
    "            [[ -n \"$err_txt\" ]] && body+=\" %{${esc}[1;38;2;${c_e}m%}${err_txt}${rst}\"\n",
    "            body+=\" %{${esc}[1;38;2;${chev_rgb}m%}${chev}${rst} \"\n",
    "        else\n",
    "            local bg_p fg_p bg_g fg_g bg_d fg_d bg_e fg_e\n",
    "            if (( is_dark )); then\n",
    "                bg_p='49;72;115'; fg_p='241;245;255'\n",
    "                bg_g='86;65;122'; fg_g='245;238;255'\n",
    "                bg_d='138;96;36'; fg_d='255;247;230'\n",
    "                bg_e='158;59;74'; fg_e='255;241;243'\n",
    "            else\n",
    "                bg_p='220;232;252'; fg_p='27;58;107'\n",
    "                bg_g='232;223;251'; fg_g='72;40;120'\n",
    "                bg_d='252;236;201'; fg_d='110;68;9'\n",
    "                bg_e='250;220;224'; fg_e='140;29;44'\n",
    "            fi\n",
    "            local prev_bg=\"$bg_p\"\n",
    "            body=\"%{${esc}[38;2;${bg_p}m%}${pl_l}%{${esc}[1;38;2;${fg_p};48;2;${bg_p}m%} ${path_txt} \"\n",
    "            if [[ -n \"$git_txt\" ]]; then\n",
    "                body+=\"%{${esc}[0;38;2;${prev_bg};48;2;${bg_g}m%}${pl_a}%{${esc}[1;38;2;${fg_g};48;2;${bg_g}m%} ${git_txt} \"\n",
    "                prev_bg=\"$bg_g\"\n",
    "            fi\n",
    "            if [[ -n \"$dur_txt\" ]]; then\n",
    "                body+=\"%{${esc}[0;38;2;${prev_bg};48;2;${bg_d}m%}${pl_a}%{${esc}[1;38;2;${fg_d};48;2;${bg_d}m%} ${dur_txt} \"\n",
    "                prev_bg=\"$bg_d\"\n",
    "            fi\n",
    "            if [[ -n \"$err_txt\" ]]; then\n",
    "                body+=\"%{${esc}[0;38;2;${prev_bg};48;2;${bg_e}m%}${pl_a}%{${esc}[1;38;2;${fg_e};48;2;${bg_e}m%} ${err_txt} \"\n",
    "                prev_bg=\"$bg_e\"\n",
    "            fi\n",
    "            body+=\"${rst}%{${esc}[38;2;${prev_bg}m%}${pl_r}${rst} %{${esc}[1;38;2;${chev_rgb}m%}${chev}${rst} \"\n",
    "        fi\n",
    "    fi\n",
    "    PROMPT=$'%{\\e]133;A\\a%}'\"${body}\"$'%{\\e]133;B\\a%}'\n",
    "}\n\n",
    "__ls_zsh_preexec() {\n",
    "    __ls_zsh_cmd_ran=1\n",
    "    __ls_zsh_cmd_start_ms=\"$(__ls_zsh_now_ms)\"\n",
    "    local escaped=\"$1\"\n",
    "    escaped=\"${escaped//\\\\/\\\\\\\\}\"\n",
    "    escaped=\"${escaped//;/\\\\x3b}\"\n",
    "    escaped=\"${escaped//$'\\n'/\\\\x0a}\"\n",
    "    printf '\\e]633;E;%s\\a\\e]133;C\\a' \"$escaped\"\n",
    "}\n\n",
    "__ls_zsh_precmd() {\n",
    "    local ec=$?\n",
    "    local ran=$__ls_zsh_cmd_ran\n",
    "    local elapsed_ms=-1\n",
    "    if (( __ls_zsh_init )); then\n",
    "        if (( ran )); then\n",
    "            local now_ms=\"$(__ls_zsh_now_ms)\"\n",
    "            elapsed_ms=$(( now_ms - __ls_zsh_cmd_start_ms ))\n",
    "            (( elapsed_ms < 0 )) && elapsed_ms=0\n",
    "            printf '\\e]133;D;%d\\a' \"$ec\"\n",
    "        else\n",
    "            printf '\\e]133;D\\a'\n",
    "        fi\n",
    "    fi\n",
    "    __ls_zsh_init=1\n",
    "    __ls_zsh_cmd_ran=0\n\n",
    "    local LC_ALL=C p=\"$PWD\" i c enc=\"\"\n",
    "    for ((i = 1; i <= ${#p}; i++)); do\n",
    "        c=\"${p[i]}\"\n",
    "        case \"$c\" in\n",
    "            [a-zA-Z0-9._~:/-]) enc+=\"$c\" ;;\n",
    "            *) printf -v c '%%%02X' \"'$c\"; enc+=\"$c\" ;;\n",
    "        esac\n",
    "    done\n",
    "    printf '\\e]7;file://%s%s\\a' \"${HOST:-localhost}\" \"$enc\"\n\n",
    "    __ls_zsh_build_prompt \"$ec\" \"$ran\" \"$elapsed_ms\"\n",
    "    return \"$ec\"\n",
    "}\n\n",
    "add-zsh-hook precmd __ls_zsh_precmd\n",
    "add-zsh-hook preexec __ls_zsh_preexec\n"
);

const WSL_DISPATCH_CMD: &str = r#"USER_SHELL="${SHELL:-$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7)}"; [ -x "$USER_SHELL" ] || USER_SHELL="/bin/bash"; case "${USER_SHELL##*/}" in bash) exec "$USER_SHELL" --rcfile "$LOVELYSHELL_INIT_DIR/bash.sh" -i ;; zsh) export LOVELYSHELL_ORIG_ZDOTDIR="${ZDOTDIR:-$HOME}"; export ZDOTDIR="$LOVELYSHELL_INIT_DIR/zsh"; exec "$USER_SHELL" -l ;; *) exec "$USER_SHELL" -l ;; esac"#;

/// Return the default temp directory for zero-invasive init scripts: `%TEMP%\lovelyshell-init\v1`.
pub fn init_scripts_dir() -> PathBuf {
    std::env::temp_dir().join("lovelyshell-init").join("v1")
}

/// Build a [`LaunchSpec`] for `profile` using default prompt settings (preserving any existing
/// synced `prompt.env` on disk).
pub fn prepare_launch(profile: &ShellProfile) -> LaunchSpec {
    prepare_launch_in_dir(profile, &init_scripts_dir())
}

/// Build a [`LaunchSpec`] for `profile`, syncing `%TEMP%\lovelyshell-init\v1\prompt.env` with
/// `prompt` and `is_dark` before launch.
pub fn prepare_launch_with_prompt(
    profile: &ShellProfile,
    prompt: &PromptConfig,
    is_dark: bool,
) -> LaunchSpec {
    prepare_launch_in_dir_with_prompt(profile, &init_scripts_dir(), prompt, is_dark)
}

/// Deterministic helper allowing unit tests to supply a custom temp directory.
pub fn prepare_launch_in_dir(profile: &ShellProfile, base_dir: &Path) -> LaunchSpec {
    prepare_launch_inner(profile, base_dir, &PromptConfig::default(), true, false)
}

/// Deterministic helper writing init scripts & `prompt.env` into `base_dir` for `prompt`/`is_dark`.
pub fn prepare_launch_in_dir_with_prompt(
    profile: &ShellProfile,
    base_dir: &Path,
    prompt: &PromptConfig,
    is_dark: bool,
) -> LaunchSpec {
    prepare_launch_inner(profile, base_dir, prompt, is_dark, true)
}

fn prepare_launch_inner(
    profile: &ShellProfile,
    base_dir: &Path,
    prompt: &PromptConfig,
    is_dark: bool,
    force_sync_prompt_file: bool,
) -> LaunchSpec {
    let mut env = standard_terminal_env();
    for (k, v) in prompt_env_vars(prompt, is_dark) {
        env.insert(k.to_string(), v);
    }
    for (k, v) in &profile.env {
        env.insert(k.clone(), v.clone());
    }

    let fallback = |env_map: &BTreeMap<String, String>| LaunchSpec {
        program: profile.program.clone(),
        args: profile.args.clone(),
        env: env_map.clone(),
        cwd: profile.working_dir.clone(),
        integration_injected: false,
    };

    // CMD has `shell_integration = false` on real discovered profiles because it does not use
    // OSC 133 init scripts, yet still supports ConPTY TrueColor ANSI via the `PROMPT` env var.
    if profile.shell_kind == ShellKind::Cmd {
        if let Some(cmd_prompt) = build_cmd_prompt_env(prompt, is_dark) {
            env.entry("PROMPT".to_string()).or_insert(cmd_prompt);
        }
        return fallback(&env);
    }

    if !profile.shell_integration {
        return fallback(&env);
    }

    // Ensure `prompt.env` exists (always updating when explicit prompt config was supplied).
    let prompt_file_path = base_dir.join("prompt.env");
    if force_sync_prompt_file || !prompt_file_path.exists() {
        let _ = sync_prompt_env_file_in_dir(base_dir, prompt, is_dark);
    }

    match profile.shell_kind {
        ShellKind::Pwsh | ShellKind::PowerShell5 => {
            if has_custom_pwsh_command(&profile.args) {
                return fallback(&env);
            }
            let script_path = base_dir.join("pwsh.ps1");
            if write_script_if_needed(&script_path, PWSH_INIT_SCRIPT.as_bytes()).is_err() {
                return fallback(&env);
            }
            env.entry("LOVELYSHELL_PROMPT_FILE".to_string())
                .or_insert_with(|| prompt_file_path.to_string_lossy().into_owned());

            let escaped = script_path.to_string_lossy().replace('\'', "''");
            let bootstrap = format!(
                "try {{ . ([scriptblock]::Create([System.IO.File]::ReadAllText('{escaped}', [System.Text.Encoding]::UTF8))) }} catch {{}}"
            );

            let mut args = Vec::with_capacity(profile.args.len() + 4);
            let has_nologo = profile
                .args
                .iter()
                .any(|a| a.eq_ignore_ascii_case("-nologo"));
            if !has_nologo {
                args.push("-NoLogo".to_string());
            }
            args.extend(profile.args.iter().cloned());
            let has_noexit = args.iter().any(|a| a.eq_ignore_ascii_case("-noexit"));
            if !has_noexit {
                args.push("-NoExit".to_string());
            }
            args.push("-Command".to_string());
            args.push(bootstrap);

            LaunchSpec {
                program: profile.program.clone(),
                args,
                env,
                cwd: profile.working_dir.clone(),
                integration_injected: true,
            }
        }
        ShellKind::GitBash => {
            if has_custom_bash_command(&profile.args) {
                return fallback(&env);
            }
            let script_path = base_dir.join("bash.sh");
            if write_script_if_needed(&script_path, BASH_INIT_SCRIPT.as_bytes()).is_err() {
                return fallback(&env);
            }
            let posix_path = script_path.to_string_lossy().replace('\\', "/");
            let posix_prompt_file = prompt_file_path.to_string_lossy().replace('\\', "/");

            env.insert("LOVELYSHELL_IS_LOGIN".to_string(), "1".to_string());
            env.entry("LOVELYSHELL_PROMPT_FILE".to_string())
                .or_insert(posix_prompt_file);
            env.entry("MSYSTEM".to_string())
                .or_insert_with(|| "MINGW64".to_string());

            let mut args: Vec<String> = profile
                .args
                .iter()
                .filter(|a| !matches!(a.as_str(), "-l" | "--login"))
                .cloned()
                .collect();
            args.push("--init-file".to_string());
            args.push(posix_path);
            if !args.iter().any(|a| a == "-i" || a == "--interactive") {
                args.push("-i".to_string());
            }

            LaunchSpec {
                program: profile.program.clone(),
                args,
                env,
                cwd: profile.working_dir.clone(),
                integration_injected: true,
            }
        }
        ShellKind::Wsl => {
            if has_custom_wsl_command(&profile.args) {
                return fallback(&env);
            }
            let bash_path = base_dir.join("bash.sh");
            let zsh_dir = base_dir.join("zsh");
            let ok = write_script_if_needed(&bash_path, BASH_INIT_SCRIPT.as_bytes()).is_ok()
                && write_script_if_needed(&zsh_dir.join(".zshenv"), ZSH_ENV_SCRIPT.as_bytes())
                    .is_ok()
                && write_script_if_needed(
                    &zsh_dir.join(".zprofile"),
                    ZSH_PROFILE_SCRIPT.as_bytes(),
                )
                .is_ok()
                && write_script_if_needed(&zsh_dir.join(".zlogin"), ZSH_LOGIN_SCRIPT.as_bytes())
                    .is_ok()
                && write_script_if_needed(&zsh_dir.join(".zshrc"), ZSH_RC_SCRIPT.as_bytes()).is_ok();
            if !ok {
                return fallback(&env);
            }

            env.insert("WSL_UTF8".to_string(), "1".to_string());
            env.insert(
                "LOVELYSHELL_INIT_DIR".to_string(),
                base_dir.to_string_lossy().into_owned(),
            );
            env.entry("LOVELYSHELL_PROMPT_FILE".to_string())
                .or_insert_with(|| prompt_file_path.to_string_lossy().into_owned());
            env.insert("LOVELYSHELL_IS_LOGIN".to_string(), "1".to_string());
            append_wslenv(
                &mut env,
                concat!(
                    "LOVELYSHELL:COLORTERM:TERM_PROGRAM:LOVELYSHELL_IS_LOGIN:",
                    "LOVELYSHELL_INIT_DIR/p:LOVELYSHELL_PROMPT_FILE/p:",
                    "LOVELYSHELL_PROMPT_STYLE:LOVELYSHELL_PROMPT_GIT:",
                    "LOVELYSHELL_PROMPT_DURATION:LOVELYSHELL_PROMPT_EXIT:",
                    "LOVELYSHELL_PROMPT_NERD:LOVELYSHELL_PROMPT_THRESHOLD_MS:",
                    "LOVELYSHELL_PROMPT_DARK:LOVELYSHELL_PROMPT_PREFIX_HEX"
                ),
            );

            let mut args = Vec::new();
            let has_distro_arg = profile
                .args
                .iter()
                .any(|a| a == "-d" || a == "--distribution");
            if !has_distro_arg
                && let Some(ref distro) = profile.wsl_distro
                && !distro.trim().is_empty()
            {
                args.push("-d".to_string());
                args.push(distro.clone());
            }
            args.extend(profile.args.iter().cloned());
            args.push("--".to_string());
            args.push("sh".to_string());
            args.push("-c".to_string());
            args.push(WSL_DISPATCH_CMD.to_string());

            LaunchSpec {
                program: profile.program.clone(),
                args,
                env,
                cwd: profile.working_dir.clone(),
                integration_injected: true,
            }
        }
        ShellKind::Cmd | ShellKind::NuShell | ShellKind::Custom => fallback(&env),
    }
}

/// Standard terminal environment variables injected into every spawned PTY.
pub fn standard_terminal_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("TERM".to_string(), "xterm-256color".to_string());
    env.insert("COLORTERM".to_string(), "truecolor".to_string());
    env.insert("TERM_PROGRAM".to_string(), "LovelyShell".to_string());
    env.insert(
        "TERM_PROGRAM_VERSION".to_string(),
        env!("CARGO_PKG_VERSION").to_string(),
    );
    env.insert("LOVELYSHELL".to_string(), "1".to_string());
    env.insert("WT_SESSION".to_string(), Uuid::new_v4().to_string());
    env.insert("WSL_UTF8".to_string(), "1".to_string());
    env
}

fn append_wslenv(env: &mut BTreeMap<String, String>, extra: &str) {
    let existing = env
        .get("WSLENV")
        .cloned()
        .or_else(|| std::env::var("WSLENV").ok())
        .unwrap_or_default();
    let merged = if existing.trim().is_empty() {
        extra.to_string()
    } else {
        format!("{}:{}", existing.trim_end_matches(':'), extra)
    };
    env.insert("WSLENV".to_string(), merged);
}

fn has_custom_pwsh_command(args: &[String]) -> bool {
    args.iter().any(|a| {
        a.eq_ignore_ascii_case("-command")
            || a.eq_ignore_ascii_case("-c")
            || a.eq_ignore_ascii_case("-file")
            || a.eq_ignore_ascii_case("-f")
            || a.eq_ignore_ascii_case("-encodedcommand")
            || a.eq_ignore_ascii_case("-enc")
    })
}

fn has_custom_bash_command(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "-c" || a == "--rcfile" || a == "--init-file")
}

fn has_custom_wsl_command(args: &[String]) -> bool {
    args.iter().any(|a| a == "--" || a == "-e" || a == "--exec")
}

fn write_script_if_needed(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Ok(existing) = fs::read(path)
        && existing == content
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    fs::write(&tmp, content)?;
    if fs::rename(&tmp, path).is_err() {
        // Windows `rename` can fail if another tab raced creating `path`.
        let _ = fs::remove_file(&tmp);
        if fs::read(path).is_ok_and(|existing| existing == content) {
            return Ok(());
        }
        fs::write(path, content)?;
    }
    Ok(())
}
