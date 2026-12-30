//! Live regex & literal search over the `alacritty_terminal` grid and scrollback buffer.
//!
//! `alacritty_terminal::term::search::RegexSearch::new` applies automatic smart-case
//! internally (all-lowercase queries become case-insensitive; any uppercase character forces
//! case-sensitive). This module explicitly wraps patterns in `(?i)` / `(?-i)` so the UI's
//! `Aa` case-sensitivity toggle behaves deterministically.

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::search::{RegexIter, RegexSearch};

/// Cap match count per recompute so pathological patterns like `.*` stay instant.
const MAX_SEARCH_MATCHES: usize = 20_000;

/// Single inclusive match span in `alacritty_terminal` grid coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    pub start_line: i32,
    pub start_col: usize,
    pub end_line: i32,
    pub end_col: usize,
}

impl SearchMatch {
    /// Start coordinate as an `alacritty_terminal::index::Point`.
    #[inline]
    pub const fn start_point(self) -> Point {
        Point {
            line: Line(self.start_line),
            column: Column(self.start_col),
        }
    }

    /// End coordinate as an `alacritty_terminal::index::Point`.
    #[inline]
    pub const fn end_point(self) -> Point {
        Point {
            line: Line(self.end_line),
            column: Column(self.end_col),
        }
    }

    /// Return `true` if grid coordinate `(line, col)` falls within this inclusive match.
    #[inline]
    pub const fn contains(self, line: i32, col: usize) -> bool {
        if line < self.start_line || line > self.end_line {
            return false;
        }
        if line == self.start_line && col < self.start_col {
            return false;
        }
        if line == self.end_line && col > self.end_col {
            return false;
        }
        true
    }
}

/// Per-pane live search state.
#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub query: String,
    pub regex_enabled: bool,
    pub case_sensitive: bool,
    pub matches: Vec<SearchMatch>,
    pub current_index: Option<usize>,
    pub error: Option<String>,
}

impl SearchState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a non-empty query is active.
    #[inline]
    pub fn is_active(&self) -> bool {
        !self.query.is_empty()
    }

    /// Clear query, matches, and any compilation error.
    pub fn clear(&mut self) {
        self.query.clear();
        self.matches.clear();
        self.current_index = None;
        self.error = None;
    }

    /// Build the effective regex pattern passed to `RegexSearch::new`, respecting
    /// `regex_enabled` and overriding `alacritty_terminal`'s built-in smart-case.
    pub fn effective_pattern(&self) -> String {
        let body = if self.regex_enabled {
            self.query.clone()
        } else {
            regex::escape(&self.query)
        };
        if self.case_sensitive {
            format!("(?-i){body}")
        } else {
            format!("(?i){body}")
        }
    }

    /// Recompute all matches across scrollback + live screen.
    pub fn recompute<T>(&mut self, term: &Term<T>) {
        self.matches.clear();
        self.error = None;

        if self.query.is_empty() {
            self.current_index = None;
            return;
        }

        let pattern = self.effective_pattern();
        let mut dfa = match RegexSearch::new(&pattern) {
            Ok(dfa) => dfa,
            Err(first_err) => {
                // `regex-automata::hybrid::dfa` used by `alacritty_terminal` rejects Unicode
                // `\b` / `\B` word boundaries. Retry with ASCII word boundaries `(?-u:\b)`
                // so common regexes like `\b404\b` work seamlessly.
                let ascii_wb = rewrite_word_boundaries_ascii(&pattern);
                if ascii_wb != pattern {
                    match RegexSearch::new(&ascii_wb) {
                        Ok(dfa) => dfa,
                        Err(_) => {
                            self.current_index = None;
                            self.error = Some(first_err.to_string());
                            return;
                        }
                    }
                } else {
                    self.current_index = None;
                    self.error = Some(first_err.to_string());
                    return;
                }
            }
        };

        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());

        for m in RegexIter::new(start, end, Direction::Right, term, &mut dfa)
            .take(MAX_SEARCH_MATCHES)
        {
            let s = *m.start();
            let e = *m.end();
            self.matches.push(SearchMatch {
                start_line: s.line.0,
                start_col: s.column.0,
                end_line: e.line.0,
                end_col: e.column.0,
            });
        }

        if self.matches.is_empty() {
            self.current_index = None;
        } else {
            match self.current_index {
                Some(idx) if idx < self.matches.len() => {}
                _ => {
                    // Default focus to the last match (closest to bottom/live output).
                    self.current_index = Some(self.matches.len() - 1);
                }
            }
        }
    }

    /// Currently focused match.
    pub fn current(&self) -> Option<SearchMatch> {
        self.current_index.and_then(|i| self.matches.get(i).copied())
    }

    /// Advance to the next match (wrapping around).
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<SearchMatch> {
        if self.matches.is_empty() {
            self.current_index = None;
            return None;
        }
        let next_idx = match self.current_index {
            Some(i) => (i + 1) % self.matches.len(),
            None => 0,
        };
        self.current_index = Some(next_idx);
        self.matches.get(next_idx).copied()
    }

    /// Move to the previous match (wrapping around).
    pub fn prev(&mut self) -> Option<SearchMatch> {
        if self.matches.is_empty() {
            self.current_index = None;
            return None;
        }
        let prev_idx = match self.current_index {
            Some(0) | None => self.matches.len() - 1,
            Some(i) => i - 1,
        };
        self.current_index = Some(prev_idx);
        self.matches.get(prev_idx).copied()
    }

    /// Compact UI badge counter (e.g. `"2/14"` or `"0/0"`).
    pub fn count_label(&self) -> String {
        if self.matches.is_empty() {
            "0/0".to_string()
        } else {
            let cur = self.current_index.map(|i| i + 1).unwrap_or(0);
            format!("{cur}/{}", self.matches.len())
        }
    }

    /// Classify a grid cell `(line, col)` as `(is_any_match, is_current_match)`.
    pub fn cell_match_state(&self, line: i32, col: usize) -> (bool, bool) {
        if self.matches.is_empty() {
            return (false, false);
        }
        let mut matched = false;
        let mut is_current = false;
        for (idx, m) in self.matches.iter().enumerate() {
            if m.end_line < line {
                continue;
            }
            if m.start_line > line {
                break;
            }
            if m.contains(line, col) {
                matched = true;
                if self.current_index == Some(idx) {
                    is_current = true;
                    break;
                }
            }
        }
        (matched, is_current)
    }
}

fn rewrite_word_boundaries_ascii(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek().copied() {
                Some('b') => {
                    chars.next();
                    out.push_str(r"(?-u:\b)");
                }
                Some('B') => {
                    chars.next();
                    out.push_str(r"(?-u:\B)");
                }
                Some(next) => {
                    chars.next();
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}
