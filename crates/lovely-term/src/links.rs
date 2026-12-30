//! Smart `Ctrl+Click` link, Windows path, WSL path, and `file:line:col` detector.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use unicode_width::UnicodeWidthChar;

/// Semantic target of a detected clickable link on a terminal line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// HTTP/HTTPS/FTP/file URL.
    Url(String),
    /// Native Windows absolute or CWD-resolved local file path with optional line/col.
    FilePath {
        path: String,
        line: Option<u32>,
        col: Option<u32>,
    },
    /// WSL2 Linux path (optionally mapped to `\\wsl.localhost\<distro>\...`).
    WslPath {
        distro: Option<String>,
        path: String,
        line: Option<u32>,
        col: Option<u32>,
    },
}

/// Detected clickable link span on a single terminal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedLink {
    /// Inclusive starting display column (accounting for CJK double-width glyphs).
    pub start_col: usize,
    /// Exclusive ending display column.
    pub end_col: usize,
    /// Raw matched substring shown in the terminal.
    pub raw_text: String,
    /// Parsed structured target.
    pub target: LinkTarget,
}

impl DetectedLink {
    /// Format a Windows-openable path or URL (converting WSL paths via `\\wsl.localhost\<distro>`).
    pub fn windows_open_target(&self) -> String {
        match &self.target {
            LinkTarget::Url(u) => u.clone(),
            LinkTarget::FilePath { path, .. } => path.clone(),
            LinkTarget::WslPath { distro, path, .. } => {
                // `/mnt/c/foo/bar` -> `C:\foo\bar`
                if let Some(rest) = path.strip_prefix("/mnt/") {
                    let bytes = rest.as_bytes();
                    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b'/' {
                        let drive = (bytes[0] as char).to_ascii_uppercase();
                        let tail = rest[2..].replace('/', "\\");
                        return format!("{drive}:\\{tail}");
                    }
                }
                if let Some(d) = distro
                    && !d.trim().is_empty()
                {
                    let tail = path.trim_start_matches('/').replace('/', "\\");
                    return format!("\\\\wsl.localhost\\{d}\\{tail}");
                }
                path.clone()
            }
        }
    }
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\b(?:https?|ftp|file)://[^\s<>"'`\x00-\x1f]+"#).expect("url regex")
    })
}

fn win_abs_path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Matches `C:\dir\file.rs:42:10`, `E:/proj/a.rs(12,4)`, or UNC `\\server\share\file`
        Regex::new(
            r#"(?:[A-Za-z]:[\\/]|\\\\[A-Za-z0-9._$-]+[\\/])[^\s<>"'|*?`()\[\]{},;]+(?:\(\d+(?:,\d+)?\)|:\d+(?::\d+)?)?"#,
        )
        .expect("win path regex")
    })
}

fn posix_path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:^|[\s(\['"`])(/(?:[A-Za-z0-9._~@+-]+/)*[A-Za-z0-9._~@+-]+(?::\d+(?::\d+)?)?)"#)
            .expect("posix path regex")
    })
}

fn rel_path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:^|[\s(\['"`])((?:\.\.?[\\/])?(?:[A-Za-z0-9._-]+[\\/])*[A-Za-z0-9._-]+\.[A-Za-z0-9]{1,10}(?:\(\d+(?:,\d+)?\)|:\d+(?::\d+)?)?)"#,
        )
        .expect("rel path regex")
    })
}

/// Detect all clickable links (URLs, Windows paths, WSL paths, `file:line:col`) in `line_text`.
pub fn detect_links_in_line(
    line_text: &str,
    cwd: Option<&str>,
    wsl_distro: Option<&str>,
) -> Vec<DetectedLink> {
    if line_text.is_empty() {
        return Vec::new();
    }

    let byte_to_col = build_byte_to_col_map(line_text);
    let mut results: Vec<DetectedLink> = Vec::new();

    // 1. URLs (highest priority)
    for m in url_regex().find_iter(line_text) {
        let trimmed = trim_url_trailing(m.as_str());
        if trimmed.is_empty() {
            continue;
        }
        let start_byte = m.start();
        let end_byte = start_byte + trimmed.len();
        push_if_non_overlapping(
            &mut results,
            DetectedLink {
                start_col: byte_to_col[start_byte],
                end_col: byte_to_col[end_byte],
                raw_text: trimmed.to_string(),
                target: LinkTarget::Url(trimmed.to_string()),
            },
        );
    }

    // 2. Windows absolute / UNC paths
    for m in win_abs_path_regex().find_iter(line_text) {
        let raw = trim_path_trailing(m.as_str());
        if raw.len() < 3 {
            continue;
        }
        let start_byte = m.start();
        let end_byte = start_byte + raw.len();
        let (path, line, col) = split_path_line_col(raw);
        let target = if let Some((distro, wsl_path)) = parse_wsl_unc(path) {
            LinkTarget::WslPath {
                distro: Some(distro),
                path: wsl_path,
                line,
                col,
            }
        } else {
            LinkTarget::FilePath {
                path: path.to_string(),
                line,
                col,
            }
        };
        push_if_non_overlapping(
            &mut results,
            DetectedLink {
                start_col: byte_to_col[start_byte],
                end_col: byte_to_col[end_byte],
                raw_text: raw.to_string(),
                target,
            },
        );
    }

    // 3. WSL / POSIX absolute paths
    let is_wsl_context = wsl_distro.is_some() || cwd.is_some_and(|c| c.starts_with('/'));
    for caps in posix_path_regex().captures_iter(line_text) {
        let Some(m) = caps.get(1) else {
            continue;
        };
        let raw = trim_path_trailing(m.as_str());
        if raw.len() < 2 {
            continue;
        }
        let (path, line, col) = split_path_line_col(raw);
        if !is_wsl_context && !looks_like_linux_path(path) {
            continue;
        }
        let start_byte = m.start();
        let end_byte = start_byte + raw.len();
        push_if_non_overlapping(
            &mut results,
            DetectedLink {
                start_col: byte_to_col[start_byte],
                end_col: byte_to_col[end_byte],
                raw_text: raw.to_string(),
                target: LinkTarget::WslPath {
                    distro: wsl_distro.map(ToOwned::to_owned),
                    path: path.to_string(),
                    line,
                    col,
                },
            },
        );
    }

    // 4. Relative paths with file extension (e.g. `src/main.rs:42:5`, `./Cargo.toml`)
    for caps in rel_path_regex().captures_iter(line_text) {
        let Some(m) = caps.get(1) else {
            continue;
        };
        let raw = trim_path_trailing(m.as_str());
        let (rel_path, line, col) = split_path_line_col(raw);
        // Avoid matching version numbers like `v1.2` or bare decimals like `3.14`.
        if looks_like_number_or_version(rel_path) {
            continue;
        }
        let has_dir_sep = rel_path.contains('/') || rel_path.contains('\\');
        let has_line = line.is_some();

        let target = if is_wsl_context {
            if !has_dir_sep && !has_line {
                continue;
            }
            let base = cwd.unwrap_or("/");
            let joined = format!(
                "{}/{}",
                base.trim_end_matches('/'),
                rel_path.trim_start_matches("./")
            );
            LinkTarget::WslPath {
                distro: wsl_distro.map(ToOwned::to_owned),
                path: joined,
                line,
                col,
            }
        } else if let Some(cwd_str) = cwd {
            let candidate = Path::new(cwd_str).join(rel_path);
            if !candidate.exists() && !has_dir_sep && !has_line {
                continue;
            }
            let resolved = candidate.to_string_lossy().into_owned();
            LinkTarget::FilePath {
                path: resolved,
                line,
                col,
            }
        } else if has_dir_sep || has_line {
            LinkTarget::FilePath {
                path: rel_path.to_string(),
                line,
                col,
            }
        } else {
            continue;
        };

        let start_byte = m.start();
        let end_byte = start_byte + raw.len();
        push_if_non_overlapping(
            &mut results,
            DetectedLink {
                start_col: byte_to_col[start_byte],
                end_col: byte_to_col[end_byte],
                raw_text: raw.to_string(),
                target,
            },
        );
    }

    results.sort_by_key(|l| l.start_col);
    results
}

/// Find the clickable link covering display column `col` on `line_text`, if any.
pub fn detect_link_at(
    line_text: &str,
    col: usize,
    cwd: Option<&str>,
    wsl_distro: Option<&str>,
) -> Option<DetectedLink> {
    detect_links_in_line(line_text, cwd, wsl_distro)
        .into_iter()
        .find(|link| col >= link.start_col && col < link.end_col)
}

fn push_if_non_overlapping(list: &mut Vec<DetectedLink>, candidate: DetectedLink) {
    if candidate.end_col <= candidate.start_col {
        return;
    }
    let overlaps = list
        .iter()
        .any(|existing| candidate.start_col < existing.end_col && candidate.end_col > existing.start_col);
    if !overlaps {
        list.push(candidate);
    }
}

fn build_byte_to_col_map(text: &str) -> Vec<usize> {
    let mut map = vec![0usize; text.len() + 1];
    let mut col = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let w = ch.width().unwrap_or(1);
        let end = byte_idx + ch.len_utf8();
        for slot in &mut map[byte_idx..end] {
            *slot = col;
        }
        col += w;
    }
    map[text.len()] = col;
    map
}

fn trim_url_trailing(mut s: &str) -> &str {
    while let Some(last) = s.chars().next_back() {
        let strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => s.matches(')').count() > s.matches('(').count(),
            ']' => s.matches(']').count() > s.matches('[').count(),
            '}' => s.matches('}').count() > s.matches('{').count(),
            _ => false,
        };
        if strip {
            s = &s[..s.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    s
}

fn trim_path_trailing(s: &str) -> &str {
    s.trim_end_matches(['.', ',', ';', '\'', '"', '`'])
}

/// Split trailing `:line`, `:line:col`, or `(line,col)` / `(line)` from a path.
pub fn split_path_line_col(raw: &str) -> (&str, Option<u32>, Option<u32>) {
    // Handle MSVC / MSBuild `(line,col)` or `(line)` suffix.
    if raw.ends_with(')')
        && let Some(open) = raw.rfind('(')
    {
        let inside = &raw[open + 1..raw.len() - 1];
        let mut parts = inside.split(',');
        if let Some(line_s) = parts.next()
            && let Ok(line) = line_s.parse::<u32>()
        {
            let col = parts.next().and_then(|c| c.parse::<u32>().ok());
            if parts.next().is_none() {
                return (&raw[..open], Some(line), col);
            }
        }
    }

    // Handle `:line:col` or `:line` without splitting Windows drive letter `C:`.
    let min_colon = if raw.len() >= 2 && raw.as_bytes()[1] == b':' {
        2
    } else {
        0
    };

    if let Some(last_colon) = raw.rfind(':')
        && last_colon > min_colon
        && let Ok(last_num) = raw[last_colon + 1..].parse::<u32>()
    {
        let prefix = &raw[..last_colon];
        if let Some(prev_colon) = prefix.rfind(':')
            && prev_colon > min_colon
            && let Ok(prev_num) = prefix[prev_colon + 1..].parse::<u32>()
        {
            return (&prefix[..prev_colon], Some(prev_num), Some(last_num));
        }
        return (prefix, Some(last_num), None);
    }

    (raw, None, None)
}

fn parse_wsl_unc(path: &str) -> Option<(String, String)> {
    let rest = path
        .strip_prefix("\\\\wsl.localhost\\")
        .or_else(|| path.strip_prefix("\\\\wsl$\\"))?;
    let sep = rest.find(['\\', '/'])?;
    let distro = rest[..sep].to_string();
    let linux_tail = rest[sep..].replace('\\', "/");
    Some((distro, linux_tail))
}

fn looks_like_linux_path(path: &str) -> bool {
    const ROOTS: &[&str] = &[
        "/home/", "/mnt/", "/etc/", "/usr/", "/var/", "/tmp/", "/opt/", "/root/", "/srv/",
    ];
    ROOTS.iter().any(|r| path.starts_with(r))
}

fn looks_like_number_or_version(s: &str) -> bool {
    let stripped = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
    stripped
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.')
}
