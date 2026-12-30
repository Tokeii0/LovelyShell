//! Zero-invasive temporary shell integration scripts for Windows shells.
//!
//! All temporary scripts live inside `%TEMP%\lovelyshell-init\v1\` and are written atomically
//! with LF line endings for POSIX shells. User configuration files (`$PROFILE`, `.bashrc`,
//! `.bash_profile`, `.zshrc`) are NEVER modified and are always loaded first.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lovely_config::{ShellKind, ShellProfile};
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

/// Zero-invasive PowerShell 5.1 & PowerShell 7+ integration script.
pub const PWSH_INIT_SCRIPT: &str = r#"# LovelyShell Zero-Invasive PowerShell Integration (PS 5.1 & PS 7+)
if ($global:__ls_shell_init_done) { return }
$global:__ls_shell_init_done = $true

$global:__ls_esc = [char]0x1b
$global:__ls_bel = [char]0x07
$global:__ls_first_prompt = $true
$global:__ls_cmd_ran = $false
$global:__ls_err_count = $global:Error.Count
$global:__ls_orig_prompt = $function:prompt

function global:__ls_escape_633([string]$s) {
    if ([string]::IsNullOrEmpty($s)) { return '' }
    $sb = [System.Text.StringBuilder]::new($s.Length)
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

    $prefix = ''
    if (-not $global:__ls_first_prompt) {
        if ($global:__ls_cmd_ran) {
            $prefix += "$global:__ls_esc]133;D;$resolved_code$global:__ls_bel"
        } else {
            $prefix += "$global:__ls_esc]133;D$global:__ls_bel"
        }
    }
    $global:__ls_first_prompt = $false
    $global:__ls_cmd_ran = $false

    $prefix += (& global:__ls_osc7)

    $global:LASTEXITCODE = $ec
    $user_prompt = if ($null -ne $global:__ls_orig_prompt) {
        & $global:__ls_orig_prompt
    } else {
        "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
    }

    return "$prefix$global:__ls_esc]133;A$global:__ls_bel$user_prompt$global:__ls_esc]133;B$global:__ls_bel"
}

if (Test-Path Function:\PSConsoleHostReadLine) {
    $global:__ls_orig_readline = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = & $global:__ls_orig_readline
        if (-not [string]::IsNullOrWhiteSpace($line)) {
            $global:__ls_cmd_ran = $true
            $escaped = & global:__ls_escape_633 $line
            [Console]::Write("$global:__ls_esc]633;E;$escaped$global:__ls_bel$global:__ls_esc]133;C$global:__ls_bel")
        }
        return $line
    }
}
"#;

/// Zero-invasive Bash integration script (shared by Git Bash & WSL2 Bash; strictly LF-only).
pub const BASH_INIT_SCRIPT: &str = concat!(
    "# LovelyShell Zero-Invasive Bash Integration (Git Bash & WSL2 Bash)\n",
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
    "__ls_in_prompt=1\n",
    "__ls_in_command=0\n",
    "__ls_initialized=0\n\n",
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
    "    printf '\\e]633;E;%s\\a\\e]133;C\\a' \"$(__ls_escape_633 \"$BASH_COMMAND\")\"\n",
    "}\n\n",
    "__ls_prompt_start() {\n",
    "    local ec=$?\n",
    "    __ls_in_prompt=1\n",
    "    if [[ \"$__ls_initialized\" == \"1\" ]]; then\n",
    "        if [[ \"$__ls_in_command\" == \"1\" ]]; then\n",
    "            printf '\\e]133;D;%d\\a' \"$ec\"\n",
    "        else\n",
    "            printf '\\e]133;D\\a'\n",
    "        fi\n",
    "    fi\n",
    "    __ls_emit_osc7\n",
    "    return \"$ec\"\n",
    "}\n\n",
    "__ls_prompt_end() {\n",
    "    if [[ \"$PS1\" != *$'\\x1b]133;A'* ]]; then\n",
    "        PS1='\\[\\e]133;A\\a\\]'\"$PS1\"'\\[\\e]133;B\\a\\]'\n",
    "    fi\n",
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

/// Zero-invasive Zsh `.zshrc` wrapper loaded via `ZDOTDIR` delegation (strictly LF-only).
pub const ZSH_RC_SCRIPT: &str = concat!(
    "if [[ -n \"$LOVELYSHELL_ORIG_ZDOTDIR\" && \"$LOVELYSHELL_ORIG_ZDOTDIR\" != \"$HOME\" ]]; then\n",
    "    export ZDOTDIR=\"$LOVELYSHELL_ORIG_ZDOTDIR\"\n",
    "else\n",
    "    unset ZDOTDIR\n",
    "fi\n",
    "[[ -r \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zshrc\" ]] && . \"${LOVELYSHELL_ORIG_ZDOTDIR}/.zshrc\"\n\n",
    "autoload -Uz add-zsh-hook\n",
    "typeset -g __ls_zsh_init=0\n",
    "typeset -g __ls_zsh_cmd_ran=0\n\n",
    "__ls_zsh_preexec() {\n",
    "    __ls_zsh_cmd_ran=1\n",
    "    local escaped=\"$1\"\n",
    "    escaped=\"${escaped//\\\\/\\\\\\\\}\"\n",
    "    escaped=\"${escaped//;/\\\\x3b}\"\n",
    "    escaped=\"${escaped//$'\\n'/\\\\x0a}\"\n",
    "    printf '\\e]633;E;%s\\a\\e]133;C\\a' \"$escaped\"\n",
    "}\n\n",
    "__ls_zsh_precmd() {\n",
    "    local ec=$?\n",
    "    if (( __ls_zsh_init )); then\n",
    "        if (( __ls_zsh_cmd_ran )); then\n",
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
    "    if [[ \"$PROMPT\" != *$'\\x1b]133;A'* ]]; then\n",
    "        PROMPT=$'%{\\e]133;A\\a%}'\"${PROMPT}\"$'%{\\e]133;B\\a%}'\n",
    "    fi\n",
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

/// Build a [`LaunchSpec`] for `profile`, writing temp init scripts under `%TEMP%\lovelyshell-init\v1`
/// when `profile.shell_integration` is enabled and supported.
pub fn prepare_launch(profile: &ShellProfile) -> LaunchSpec {
    prepare_launch_in_dir(profile, &init_scripts_dir())
}

/// Deterministic helper allowing unit tests to supply a custom temp directory.
pub fn prepare_launch_in_dir(profile: &ShellProfile, base_dir: &Path) -> LaunchSpec {
    let mut env = standard_terminal_env();
    for (k, v) in &profile.env {
        env.insert(k.clone(), v.clone());
    }

    let fallback = || LaunchSpec {
        program: profile.program.clone(),
        args: profile.args.clone(),
        env: env.clone(),
        cwd: profile.working_dir.clone(),
        integration_injected: false,
    };

    if !profile.shell_integration {
        return fallback();
    }

    match profile.shell_kind {
        ShellKind::Pwsh | ShellKind::PowerShell5 => {
            if has_custom_pwsh_command(&profile.args) {
                return fallback();
            }
            let script_path = base_dir.join("pwsh.ps1");
            if write_script_if_needed(&script_path, PWSH_INIT_SCRIPT.as_bytes()).is_err() {
                return fallback();
            }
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
                return fallback();
            }
            let script_path = base_dir.join("bash.sh");
            if write_script_if_needed(&script_path, BASH_INIT_SCRIPT.as_bytes()).is_err() {
                return fallback();
            }
            let posix_path = script_path.to_string_lossy().replace('\\', "/");

            env.insert("LOVELYSHELL_IS_LOGIN".to_string(), "1".to_string());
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
                return fallback();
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
                return fallback();
            }

            env.insert("WSL_UTF8".to_string(), "1".to_string());
            env.insert(
                "LOVELYSHELL_INIT_DIR".to_string(),
                base_dir.to_string_lossy().into_owned(),
            );
            env.insert("LOVELYSHELL_IS_LOGIN".to_string(), "1".to_string());
            append_wslenv(
                &mut env,
                "LOVELYSHELL:COLORTERM:TERM_PROGRAM:LOVELYSHELL_IS_LOGIN:LOVELYSHELL_INIT_DIR/p",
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
        ShellKind::Cmd | ShellKind::NuShell | ShellKind::Custom => fallback(),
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
