//! Core AI conversation, context, streaming event, and command extraction types.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Participant role in a chat conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

impl ChatRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// Single chat message in the sidebar conversation history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: Uuid,
    pub role: ChatRole,
    pub content: String,
    pub timestamp: DateTime<Utc>,
    #[serde(default)]
    pub streaming: bool,
}

impl ChatMessage {
    pub fn new(role: ChatRole, content: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            role,
            content: content.into(),
            timestamp: Utc::now(),
            streaming: false,
        }
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self::new(ChatRole::System, content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::new(ChatRole::User, content)
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::new(ChatRole::Assistant, content)
    }

    pub fn assistant_streaming() -> Self {
        Self {
            id: Uuid::new_v4(),
            role: ChatRole::Assistant,
            content: String::new(),
            timestamp: Utc::now(),
            streaming: true,
        }
    }
}

/// Operation mode of the `Ctrl+K` inline AI command bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InlineAiMode {
    #[default]
    Generate,
    Explain,
}

impl InlineAiMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Generate => "生成",
            Self::Explain => "解释",
        }
    }
}

/// Active pane context explicitly attached to an AI request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalContext {
    pub cwd: Option<String>,
    pub shell_name: String,
    pub os_info: String,
    pub recent_lines: Vec<String>,
}

impl Default for TerminalContext {
    fn default() -> Self {
        Self {
            cwd: None,
            shell_name: "PowerShell".into(),
            os_info: "Windows".into(),
            recent_lines: Vec::new(),
        }
    }
}

impl TerminalContext {
    /// Format compact context block for prompts, capping recent output to `max_lines`.
    pub fn format_for_prompt(&self, max_lines: usize, include_recent: bool) -> String {
        let mut out = String::new();
        out.push_str(&format!("系统: {}\n", self.os_info));
        out.push_str(&format!("Shell: {}\n", self.shell_name));
        if let Some(ref cwd) = self.cwd
            && !cwd.trim().is_empty()
        {
            out.push_str(&format!("当前目录: {}\n", cwd.trim()));
        }
        if include_recent && max_lines > 0 && !self.recent_lines.is_empty() {
            let start = self.recent_lines.len().saturating_sub(max_lines);
            let slice = &self.recent_lines[start..];
            let joined = slice.join("\n");
            let trimmed = truncate_tail_chars(joined.trim(), 4000);
            if !trimmed.is_empty() {
                out.push_str("近期终端输出:\n```\n");
                out.push_str(trimmed);
                out.push_str("\n```\n");
            }
        }
        out
    }
}

/// Failed OSC 133 command snapshot used for one-click AI error diagnosis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedCommandContext {
    pub command: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub cwd: Option<String>,
    pub shell_name: String,
}

/// Incremental event streamed from a background AI HTTP worker thread to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiStreamEvent {
    Delta(String),
    Done,
    Error(String),
}

/// Result returned by [`crate::AiClient::test_connection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub model_count: Option<usize>,
}

/// Extracted runnable code/command block parsed from AI Markdown output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedBlock {
    pub language: Option<String>,
    pub code: String,
}

/// Segment produced when splitting AI Markdown replies for UI rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSegment {
    Text(String),
    Code(ExtractedBlock),
}

/// Split Markdown text into alternating prose and fenced code block segments.
pub fn split_markdown_segments(markdown: &str) -> Vec<MarkdownSegment> {
    let mut segments = Vec::new();
    let mut text_buf = String::new();
    let mut in_fence = false;
    let mut fence_lang: Option<String> = None;
    let mut code_buf = String::new();

    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if !in_fence {
                if !text_buf.trim().is_empty() {
                    segments.push(MarkdownSegment::Text(text_buf.trim().to_string()));
                }
                text_buf.clear();
                let lang = rest.trim();
                fence_lang = if lang.is_empty() {
                    None
                } else {
                    Some(lang.to_string())
                };
                code_buf.clear();
                in_fence = true;
            } else {
                let code = code_buf.trim_matches(['\r', '\n']).to_string();
                if !code.trim().is_empty() {
                    segments.push(MarkdownSegment::Code(ExtractedBlock {
                        language: fence_lang.take(),
                        code,
                    }));
                } else {
                    fence_lang = None;
                }
                code_buf.clear();
                in_fence = false;
            }
        } else if in_fence {
            if !code_buf.is_empty() {
                code_buf.push('\n');
            }
            code_buf.push_str(raw_line.trim_end_matches('\r'));
        } else {
            if !text_buf.is_empty() {
                text_buf.push('\n');
            }
            text_buf.push_str(raw_line.trim_end_matches('\r'));
        }
    }

    // Handle an unclosed trailing code fence gracefully during streaming previews.
    if in_fence {
        let code = code_buf.trim_matches(['\r', '\n']).to_string();
        if !code.trim().is_empty() {
            segments.push(MarkdownSegment::Code(ExtractedBlock {
                language: fence_lang,
                code,
            }));
        }
    } else if !text_buf.trim().is_empty() {
        segments.push(MarkdownSegment::Text(text_buf.trim().to_string()));
    }

    segments
}

/// Extract runnable commands from fenced code blocks or single-line AI replies.
pub fn extract_commands(markdown: &str) -> Vec<ExtractedBlock> {
    let mut blocks: Vec<ExtractedBlock> = split_markdown_segments(markdown)
        .into_iter()
        .filter_map(|seg| match seg {
            MarkdownSegment::Code(block) => {
                let cleaned = clean_command_block(&block.code);
                if cleaned.is_empty() {
                    None
                } else {
                    Some(ExtractedBlock {
                        language: block.language,
                        code: cleaned,
                    })
                }
            }
            MarkdownSegment::Text(_) => None,
        })
        .collect();

    if !blocks.is_empty() {
        return blocks;
    }

    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return blocks;
    }

    // Fallback 1: entire reply wrapped in inline backticks (`cmd args`).
    if let Some(inner) = trimmed
        .strip_prefix('`')
        .and_then(|s| s.strip_suffix('`'))
        .map(str::trim)
        && !inner.is_empty()
        && !inner.contains('`')
    {
        blocks.push(ExtractedBlock {
            language: None,
            code: clean_command_block(inner),
        });
        return blocks;
    }

    // Fallback 2: single-line bare command (no CJK prose punctuation).
    let non_empty_lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if non_empty_lines.len() == 1 {
        let line = non_empty_lines[0];
        let looks_like_prose = line.contains('。')
            || line.contains('？')
            || line.contains('！')
            || line.contains('：');
        if !looks_like_prose {
            let cleaned = clean_command_block(line);
            if !cleaned.is_empty() {
                blocks.push(ExtractedBlock {
                    language: None,
                    code: cleaned,
                });
            }
        }
    }

    blocks
}

/// Convenience helper returning the first extracted command, if any.
pub fn primary_command(markdown: &str) -> Option<String> {
    extract_commands(markdown).into_iter().next().map(|b| b.code)
}

fn clean_command_block(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.contains('\n') {
        if let Some(rest) = trimmed.strip_prefix("$ ") {
            return rest.trim().to_string();
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

/// Safely truncate a string to at most `max_chars` trailing scalar values (preserving UTF-8).
pub(crate) fn truncate_tail_chars(input: &str, max_chars: usize) -> &str {
    let total = input.chars().count();
    if total <= max_chars {
        return input;
    }
    let skip = total - max_chars;
    match input.char_indices().nth(skip) {
        Some((byte_idx, _)) => &input[byte_idx..],
        None => input,
    }
}
