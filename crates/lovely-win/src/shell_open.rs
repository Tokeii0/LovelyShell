//! Opening URLs, files in external code editors (with line/column jumping),
//! and revealing paths in Windows File Explorer.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::discovery::find_in_path;
use crate::error::{Result, WinError};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Recognized external editor CLI conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    /// Visual Studio Code (`code --goto file:line:col`)
    VsCode,
    /// Cursor (`cursor --goto file:line:col`)
    Cursor,
    /// Antigravity (`antigravity --goto file:line:col`)
    Antigravity,
    /// Notepad++ (`notepad++ -n<line> -c<col> file`)
    NotepadPlusPlus,
    /// Arbitrary executable (`<editor> file`)
    Custom,
}

/// Resolved external editor command and argument vector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorLaunchSpec {
    pub kind: EditorKind,
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Infer [`EditorKind`] from an editor executable name or path.
pub fn detect_editor_kind(name_or_path: &str) -> EditorKind {
    let stem = Path::new(name_or_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name_or_path)
        .to_ascii_lowercase();

    match stem.as_str() {
        "code" | "code-insiders" => EditorKind::VsCode,
        "cursor" => EditorKind::Cursor,
        "antigravity" | "agy" => EditorKind::Antigravity,
        "notepad++" | "notepadpp" => EditorKind::NotepadPlusPlus,
        _ => EditorKind::Custom,
    }
}

/// Build CLI arguments for opening `path` at optional `line` / `col` in `kind`.
pub fn build_editor_args(
    kind: EditorKind,
    path: &Path,
    line: Option<u32>,
    col: Option<u32>,
) -> Vec<String> {
    let path_str = path.to_string_lossy().into_owned();
    match kind {
        EditorKind::VsCode | EditorKind::Cursor | EditorKind::Antigravity => {
            if let Some(line) = line {
                let target = match col {
                    Some(col) => format!("{path_str}:{line}:{col}"),
                    None => format!("{path_str}:{line}"),
                };
                vec!["--goto".into(), target]
            } else {
                vec![path_str]
            }
        }
        EditorKind::NotepadPlusPlus => {
            let mut args = Vec::new();
            if let Some(line) = line {
                args.push(format!("-n{line}"));
            }
            if let Some(col) = col {
                args.push(format!("-c{col}"));
            }
            args.push(path_str);
            args
        }
        EditorKind::Custom => vec![path_str],
    }
}

/// Resolve an external editor launch specification.
///
/// Honors `preferred_editor` first, otherwise auto-detects VS Code (`code`),
/// Cursor (`cursor`), Antigravity (`antigravity`), and Notepad++.
pub fn resolve_editor(
    path: &Path,
    line: Option<u32>,
    col: Option<u32>,
    preferred_editor: Option<&str>,
) -> Option<EditorLaunchSpec> {
    if let Some(pref) = preferred_editor.map(str::trim).filter(|s| !s.is_empty())
        && let Some(program) = resolve_editor_executable(pref)
    {
        let kind = detect_editor_kind(pref);
        let args = build_editor_args(kind, path, line, col);
        return Some(EditorLaunchSpec {
            kind,
            program,
            args,
        });
    }

    let auto_order = [
        (EditorKind::VsCode, find_vscode()),
        (EditorKind::Cursor, find_cursor()),
        (EditorKind::Antigravity, find_antigravity()),
        (EditorKind::NotepadPlusPlus, find_notepadpp()),
    ];

    for (kind, found) in auto_order {
        if let Some(program) = found {
            let args = build_editor_args(kind, path, line, col);
            return Some(EditorLaunchSpec {
                kind,
                program,
                args,
            });
        }
    }

    None
}

fn resolve_editor_executable(name_or_path: &str) -> Option<PathBuf> {
    let direct = PathBuf::from(name_or_path);
    if direct.is_file() {
        return Some(direct);
    }
    if let Some(found) = find_in_path(name_or_path) {
        return Some(found);
    }
    if !name_or_path.to_ascii_lowercase().ends_with(".exe")
        && !name_or_path.to_ascii_lowercase().ends_with(".cmd")
    {
        for ext in [".cmd", ".exe", ".bat"] {
            if let Some(found) = find_in_path(&format!("{name_or_path}{ext}")) {
                return Some(found);
            }
        }
    }
    match detect_editor_kind(name_or_path) {
        EditorKind::VsCode => find_vscode(),
        EditorKind::Cursor => find_cursor(),
        EditorKind::Antigravity => find_antigravity(),
        EditorKind::NotepadPlusPlus => find_notepadpp(),
        EditorKind::Custom => None,
    }
}

fn find_vscode() -> Option<PathBuf> {
    for exe in ["code.cmd", "code.exe"] {
        if let Some(p) = find_in_path(exe) {
            return Some(p);
        }
    }
    let mut candidates = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\Microsoft VS Code\bin\code.cmd"));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join(r"Microsoft VS Code\bin\code.cmd"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn find_cursor() -> Option<PathBuf> {
    for exe in ["cursor.cmd", "cursor.exe"] {
        if let Some(p) = find_in_path(exe) {
            return Some(p);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        for rel in [
            r"Programs\cursor\resources\app\bin\cursor.cmd",
            r"Programs\Cursor\resources\app\bin\cursor.cmd",
        ] {
            let p = local.join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn find_antigravity() -> Option<PathBuf> {
    for exe in ["antigravity.cmd", "antigravity.exe", "agy.cmd", "agy.exe"] {
        if let Some(p) = find_in_path(exe) {
            return Some(p);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join(r"Programs\Antigravity\bin\antigravity.cmd");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn find_notepadpp() -> Option<PathBuf> {
    if let Some(p) = find_in_path("notepad++.exe") {
        return Some(p);
    }
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(env_key) {
            let p = PathBuf::from(pf).join(r"Notepad++\notepad++.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Open a URL (`http://`, `https://`), file, directory, or UNC path with the Windows default handler.
pub fn open_url_or_path(target: &str) -> Result<()> {
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(WinError::OpenFailed("路径无效".into()));
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
        let file: Vec<u16> = trimmed.encode_utf16().chain([0]).collect();
        // SAFETY: `verb` and `file` are NUL-terminated UTF-16 strings outliving the call.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result as isize) <= 32 {
            return Err(WinError::OpenFailed(format!(
                "{trimmed} (code {})",
                result as isize
            )));
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        Err(WinError::OpenFailed(trimmed.into()))
    }
}

/// Open `path` at optional `line` and `col` in a detected external editor,
/// falling back to [`open_url_or_path`] if no supported editor is installed.
pub fn open_file_in_editor(
    path: &Path,
    line: Option<u32>,
    col: Option<u32>,
    preferred_editor: Option<&str>,
) -> Result<()> {
    let Some(spec) = resolve_editor(path, line, col, preferred_editor) else {
        return open_url_or_path(&path.to_string_lossy());
    };

    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|err| WinError::OpenFailed(format!("{}: {err}", spec.program.display())))?;
    Ok(())
}

fn normalize_windows_explorer_path(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let normalized = trimmed.replace('/', "\\");
    let stripped = if let Some(unc) = normalized.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(plain) = normalized.strip_prefix(r"\\?\") {
        plain.to_string()
    } else {
        normalized
    };
    let cleaned = stripped.replace('"', "");
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Normalize a path for `explorer.exe /select,"..."` (backslashes, no `\\?\` verbatim prefix).
pub fn format_explorer_select_arg(path: &Path) -> Option<String> {
    normalize_windows_explorer_path(path).map(|p| format!("/select,\"{p}\""))
}

/// Reveal `path` in Windows File Explorer (opens the folder if directory, or selects the file).
pub fn reveal_in_explorer(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let mut cmd = Command::new("explorer.exe");
        if path.is_dir() {
            let dir = normalize_windows_explorer_path(path)
                .ok_or_else(|| WinError::OpenFailed("路径无效".into()))?;
            cmd.arg(dir);
        } else {
            let select_arg = format_explorer_select_arg(path)
                .ok_or_else(|| WinError::OpenFailed("路径无效".into()))?;
            cmd.raw_arg(select_arg);
        }
        cmd.spawn()
            .map_err(|err| WinError::OpenFailed(format!("{}: {err}", path.display())))?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        Err(WinError::OpenFailed(path.display().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_editor_kind_recognizes_common_editors() {
        assert_eq!(detect_editor_kind("code"), EditorKind::VsCode);
        assert_eq!(
            detect_editor_kind(r"C:\Program Files\Microsoft VS Code\bin\code.cmd"),
            EditorKind::VsCode
        );
        assert_eq!(detect_editor_kind("cursor.exe"), EditorKind::Cursor);
        assert_eq!(
            detect_editor_kind("antigravity.cmd"),
            EditorKind::Antigravity
        );
        assert_eq!(
            detect_editor_kind(r"C:\Program Files\Notepad++\notepad++.exe"),
            EditorKind::NotepadPlusPlus
        );
        assert_eq!(detect_editor_kind("hx.exe"), EditorKind::Custom);
    }

    #[test]
    fn build_editor_args_formats_line_and_column_flags() {
        let p = Path::new(r"E:\LovelyShell\src\main.rs");

        assert_eq!(
            build_editor_args(EditorKind::VsCode, p, Some(42), Some(10)),
            vec!["--goto", r"E:\LovelyShell\src\main.rs:42:10"]
        );
        assert_eq!(
            build_editor_args(EditorKind::Cursor, p, Some(42), None),
            vec!["--goto", r"E:\LovelyShell\src\main.rs:42"]
        );
        assert_eq!(
            build_editor_args(EditorKind::Antigravity, p, None, None),
            vec![r"E:\LovelyShell\src\main.rs"]
        );
        assert_eq!(
            build_editor_args(EditorKind::NotepadPlusPlus, p, Some(15), Some(3)),
            vec!["-n15", "-c3", r"E:\LovelyShell\src\main.rs"]
        );
        assert_eq!(
            build_editor_args(EditorKind::Custom, p, Some(10), Some(2)),
            vec![r"E:\LovelyShell\src\main.rs"]
        );
    }

    #[test]
    fn format_explorer_select_arg_normalizes_slashes_and_verbatim_prefix() {
        assert_eq!(
            format_explorer_select_arg(Path::new("E:/LovelyShell/Cargo.toml")).as_deref(),
            Some(r#"/select,"E:\LovelyShell\Cargo.toml""#)
        );
        assert_eq!(
            format_explorer_select_arg(Path::new(r"\\?\E:\LovelyShell\Cargo.toml")).as_deref(),
            Some(r#"/select,"E:\LovelyShell\Cargo.toml""#)
        );
        assert_eq!(
            format_explorer_select_arg(Path::new(r"\\?\UNC\server\share\a.txt")).as_deref(),
            Some(r#"/select,"\\server\share\a.txt""#)
        );
        assert_eq!(format_explorer_select_arg(Path::new("")), None);
    }
}
