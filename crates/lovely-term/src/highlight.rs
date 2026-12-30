//! Live regex log syntax highlighter for non-`ALT_SCREEN` terminal rows.

use lovely_config::{ColorRgb, ColorRgba, LogHighlightRule};
use regex::Regex;

use crate::snapshot::{HighlightOverride, RenderCell};

#[derive(Debug, Clone)]
struct CompiledRule {
    regex: Regex,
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
            compiled.push(CompiledRule {
                regex,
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

        // Build row string and byte-offset -> column mapping in a single pass.
        let mut text = String::with_capacity(cells.len());
        let mut byte_to_col: Vec<usize> = Vec::with_capacity(cells.len() + 1);
        let mut last_non_space_byte = 0usize;

        for (col, cell) in cells.iter().enumerate() {
            if cell.flags.is_spacer() {
                continue;
            }
            let start_len = text.len();
            text.push(cell.c);
            if let Some(ref zw) = cell.zerowidth {
                for &ch in zw {
                    text.push(ch);
                }
            }
            let added = text.len() - start_len;
            for _ in 0..added {
                byte_to_col.push(col);
            }
            if cell.c != ' ' {
                last_non_space_byte = text.len();
            }
        }

        if last_non_space_byte == 0 {
            return;
        }
        text.truncate(last_non_space_byte);
        byte_to_col.truncate(last_non_space_byte);
        let end_col = byte_to_col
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
        byte_to_col.push(end_col);

        let spans = self.collect_spans(&text, &byte_to_col, cells.len());
        for span in spans {
            let start = span.start_col.min(cells.len());
            let mut end = span.end_col.min(cells.len());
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
                    cell.highlight = Some(span.style);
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
        for rule in &self.rules {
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
