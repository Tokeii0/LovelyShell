//! Live regex log syntax highlighter for non-`ALT_SCREEN` terminal rows.

use lovely_config::{ColorRgb, ColorRgba, LogHighlightRule};
use regex::Regex;

use crate::snapshot::{HighlightOverride, RenderCell};

/// Conservative fast pre-filter derived from a rule's regex pattern at compile time.
///
/// Guarantees ZERO false negatives: if a rule's pattern cannot be proven to require a
/// simple ASCII byte/needle condition, it falls back to [`RulePrefilter::Always`].
#[derive(Debug, Clone)]
enum RulePrefilter {
    /// Always run the regex (conservative fallback for arbitrary custom regexes).
    Always,
    /// Row must contain at least one ASCII digit AND every literal ASCII byte in the slice.
    RequiresDigitAndBytes(&'static [u8]),
    /// Row must contain at least one lowercase ASCII needle (matched case-insensitively),
    /// optionally also requiring at least one ASCII digit.
    AnyAsciiNeedle {
        needles: Vec<Box<[u8]>>,
        require_digit: bool,
    },
}

impl RulePrefilter {
    fn from_pattern(pattern: &str) -> Self {
        let p = pattern.trim();
        if p.is_empty() {
            return Self::Always;
        }

        // Known high-frequency built-in structural patterns (verified zero false negatives):
        if p == r"(?i)\b(?:HTTP/\d(?:\.\d)?\s+|status[=:]\s*)[45]\d{2}\b" {
            return Self::AnyAsciiNeedle {
                needles: vec![
                    b"http/".to_vec().into_boxed_slice(),
                    b"status".to_vec().into_boxed_slice(),
                ],
                require_digit: true,
            };
        }
        if p == r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b" {
            return Self::RequiresDigitAndBytes(b"-:");
        }
        if p == r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b" {
            return Self::RequiresDigitAndBytes(b".");
        }

        // Strip optional leading inline case flag `(?i)` / `(?-i)` and outer `\b` anchors.
        let mut s = p;
        if let Some(rest) = s.strip_prefix("(?i)").or_else(|| s.strip_prefix("(?-i)")) {
            s = rest;
        }
        if let Some(rest) = s.strip_prefix(r"\b") {
            s = rest;
        }
        if let Some(rest) = s.strip_suffix(r"\b") {
            s = rest;
        }

        // Pure ASCII word alternation: `(W1|W2|...)` or `(?:W1|W2|...)` where every branch is
        // a non-empty plain ASCII literal (no regex metacharacters).
        if let Some(inner) = s
            .strip_prefix("(?:")
            .and_then(|r| r.strip_suffix(')'))
            .or_else(|| s.strip_prefix('(').and_then(|r| r.strip_suffix(')')))
            && !inner.is_empty()
            && !inner.contains('(')
            && !inner.contains(')')
        {
            let mut needles = Vec::new();
            let mut all_plain = true;
            for part in inner.split('|') {
                if part.len() < 2 || !part.bytes().all(is_plain_literal_byte) {
                    all_plain = false;
                    break;
                }
                needles.push(
                    part.to_ascii_lowercase()
                        .into_bytes()
                        .into_boxed_slice(),
                );
            }
            if all_plain && !needles.is_empty() {
                return Self::AnyAsciiNeedle {
                    needles,
                    require_digit: false,
                };
            }
        }

        // Single plain ASCII literal word/token (no regex metacharacters at all).
        if s.len() >= 2 && s.bytes().all(is_plain_literal_byte) {
            return Self::AnyAsciiNeedle {
                needles: vec![s.to_ascii_lowercase().into_bytes().into_boxed_slice()],
                require_digit: false,
            };
        }

        Self::Always
    }

    #[inline]
    fn may_match(&self, bytes: &[u8], has_digit: bool) -> bool {
        match self {
            Self::Always => true,
            Self::RequiresDigitAndBytes(req) => {
                has_digit && req.iter().all(|b| bytes.contains(b))
            }
            Self::AnyAsciiNeedle {
                needles,
                require_digit,
            } => {
                if *require_digit && !has_digit {
                    return false;
                }
                needles
                    .iter()
                    .any(|needle| contains_ascii_case_insensitive(bytes, needle))
            }
        }
    }
}

#[inline]
const fn is_plain_literal_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'/')
}

/// Fast ASCII case-insensitive substring check (`needle` MUST already be ASCII lowercase).
#[inline]
fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    let nlen = needle.len();
    if nlen == 0 {
        return true;
    }
    if haystack.len() < nlen {
        return false;
    }
    let first = needle[0];
    let last_start = haystack.len() - nlen;
    let mut i = 0usize;
    while i <= last_start {
        if haystack[i].to_ascii_lowercase() == first {
            let mut j = 1usize;
            while j < nlen && haystack[i + j].to_ascii_lowercase() == needle[j] {
                j += 1;
            }
            if j == nlen {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[derive(Debug, Clone)]
struct CompiledRule {
    regex: Regex,
    prefilter: RulePrefilter,
    style: HighlightOverride,
    whole_line: bool,
}

/// Highlighted column range produced by [`LogHighlighter::highlight_line`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan {
    /// Inclusive starting terminal column index.
    pub start_col: usize,
    /// Exclusive ending terminal column index.
    pub end_col: usize,
    pub style: HighlightOverride,
}

/// Pre-compiled collection of [`LogHighlightRule`] patterns applied to primary-screen rows.
#[derive(Debug, Clone, Default)]
pub struct LogHighlighter {
    rules: Vec<CompiledRule>,
}

impl LogHighlighter {
    /// Compile all enabled and syntactically valid rules from `rules`.
    pub fn new(rules: &[LogHighlightRule]) -> Self {
        let mut compiled = Vec::new();
        for rule in rules {
            if !rule.enabled || rule.pattern.trim().is_empty() {
                continue;
            }
            let Ok(regex) = rule.compile() else {
                continue;
            };
            let fg = rule
                .fg
                .as_deref()
                .and_then(|s| ColorRgb::from_hex(s).ok());
            let bg = rule
                .bg
                .as_deref()
                .and_then(|s| ColorRgba::from_hex(s).ok());
            if fg.is_none() && bg.is_none() && !rule.bold {
                continue;
            }
            let prefilter = RulePrefilter::from_pattern(&rule.pattern);
            compiled.push(CompiledRule {
                regex,
                prefilter,
                style: HighlightOverride {
                    fg,
                    bg,
                    bold: rule.bold,
                },
                whole_line: rule.whole_line,
            });
        }
        Self { rules: compiled }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    #[inline]
    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// Compute column-indexed highlight spans for a plain text line (assuming 1 char = 1 col
    /// unless a custom `byte_to_col` map is used via [`Self::highlight_row_cells`]).
    pub fn highlight_line(&self, line_text: &str) -> Vec<HighlightSpan> {
        if self.rules.is_empty() || line_text.is_empty() {
            return Vec::new();
        }
        // Build byte -> display column map using unicode_width.
        let mut byte_to_col = vec![0usize; line_text.len() + 1];
        let mut col = 0usize;
        for (byte_idx, ch) in line_text.char_indices() {
            let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            let end_byte = byte_idx + ch.len_utf8();
            for slot in &mut byte_to_col[byte_idx..end_byte] {
                *slot = col;
            }
            col += w;
        }
        byte_to_col[line_text.len()] = col;

        self.collect_spans(line_text, &byte_to_col, col)
    }

    /// Apply log highlight rules directly onto a slice of viewport row [`RenderCell`]s.
    ///
    /// Handles wide CJK characters and trailing spacers accurately. Callers MUST skip
    /// calling this when `TermModeFlags::alt_screen` is active.
    pub fn highlight_row_cells(&self, cells: &mut [RenderCell]) {
        if self.rules.is_empty() || cells.is_empty() {
            return;
        }
        let mut line_buf = String::with_capacity(cells.len());
        let mut col_map = Vec::with_capacity(cells.len() + 1);
        self.highlight_row_cells_with_scratch(cells, &mut line_buf, &mut col_map);
    }

    /// Zero-allocation-per-row variant of [`Self::highlight_row_cells`] reusing caller-owned
    /// `line_buf` and `col_map` scratch buffers across viewport rows.
    ///
    /// Fast-skips blank/whitespace rows in nanoseconds and applies conservative per-rule
    /// ASCII pre-filters before invoking full regex matching.
    pub fn highlight_row_cells_with_scratch(
        &self,
        cells: &mut [RenderCell],
        line_buf: &mut String,
        col_map: &mut Vec<usize>,
    ) {
        if self.rules.is_empty() || cells.is_empty() {
            return;
        }

        // Fast blank/whitespace row skip & trailing trim point (avoids copying trailing spaces).
        let Some(last_non_ws_idx) = cells.iter().rposition(|cell| {
            !cell.flags.is_spacer()
                && (cell.zerowidth.is_some()
                    || (!matches!(cell.c, ' ' | '\0' | '\t') && !cell.c.is_whitespace()))
        }) else {
            return;
        };

        line_buf.clear();
        col_map.clear();

        for (col, cell) in cells.iter().enumerate().take(last_non_ws_idx + 1) {
            if cell.flags.is_spacer() {
                continue;
            }
            let start_len = line_buf.len();
            line_buf.push(cell.c);
            if let Some(ref zw) = cell.zerowidth {
                for &ch in zw {
                    line_buf.push(ch);
                }
            }
            let added = line_buf.len() - start_len;
            for _ in 0..added {
                col_map.push(col);
            }
        }

        if line_buf.is_empty() {
            return;
        }

        let end_col = col_map
            .last()
            .copied()
            .map(|c| {
                let extra = if cells.get(c).is_some_and(|cell| cell.flags.is_wide()) {
                    2
                } else {
                    1
                };
                (c + extra).min(cells.len())
            })
            .unwrap_or(0);
        col_map.push(end_col);

        let bytes = line_buf.as_bytes();
        let has_digit = bytes.iter().any(u8::is_ascii_digit);
        let total_cols = cells.len();

        for rule in &self.rules {
            if !rule.prefilter.may_match(bytes, has_digit) {
                continue;
            }
            if rule.whole_line {
                if rule.regex.is_match(line_buf) {
                    apply_span_to_cells(cells, 0, total_cols, rule.style);
                }
            } else {
                for m in rule.regex.find_iter(line_buf) {
                    if m.start() == m.end() {
                        continue;
                    }
                    let start_col = col_map[m.start()];
                    let end_col = col_map[m.end()];
                    if end_col > start_col {
                        apply_span_to_cells(cells, start_col, end_col, rule.style);
                    }
                }
            }
        }
    }

    fn collect_spans(
        &self,
        text: &str,
        byte_to_col: &[usize],
        total_cols: usize,
    ) -> Vec<HighlightSpan> {
        let mut spans = Vec::new();
        let bytes = text.as_bytes();
        let has_digit = bytes.iter().any(u8::is_ascii_digit);
        for rule in &self.rules {
            if !rule.prefilter.may_match(bytes, has_digit) {
                continue;
            }
            if rule.whole_line {
                if rule.regex.is_match(text) {
                    spans.push(HighlightSpan {
                        start_col: 0,
                        end_col: total_cols,
                        style: rule.style,
                    });
                }
            } else {
                for m in rule.regex.find_iter(text) {
                    if m.start() == m.end() {
                        continue;
                    }
                    let start_col = byte_to_col[m.start()];
                    let end_col = byte_to_col[m.end()];
                    if end_col > start_col {
                        spans.push(HighlightSpan {
                            start_col,
                            end_col,
                            style: rule.style,
                        });
                    }
                }
            }
        }
        spans
    }
}

#[inline]
fn apply_span_to_cells(
    cells: &mut [RenderCell],
    start_col: usize,
    end_col: usize,
    style: HighlightOverride,
) {
    let start = start_col.min(cells.len());
    let mut end = end_col.min(cells.len());
    // Extend across trailing wide-char spacer if end lands on a wide char.
    if end < cells.len()
        && end > start
        && cells[end - 1].flags.is_wide()
        && cells[end].flags.is_spacer()
    {
        end += 1;
    }
    for cell in &mut cells[start..end] {
        if cell.highlight.is_none() {
            cell.highlight = Some(style);
        }
    }
}
