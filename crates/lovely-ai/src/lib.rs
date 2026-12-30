//! OpenAI-compatible, Anthropic-compatible, and Ollama streaming AI client for
//! natural-language command generation (`Ctrl+K`), command explanation, OSC 133
//! error diagnosis, sidebar chat, model discovery, and connection testing.

pub mod client;
pub mod error;
pub mod prompts;
pub mod types;

/// Crate identifier.
pub const CRATE_NAME: &str = "lovely-ai";

pub use client::{
    AiClient, AiRequestHandle, CancellationFlag, WakeupCallback, resolve_chat_endpoint,
    resolve_models_endpoint,
};
pub use error::{AiError, extract_concise_error_detail};
pub use prompts::{
    PromptMessage, build_chat_messages, build_diagnose_messages, build_inline_messages,
    shell_fence_lang,
};
pub use types::{
    AiStreamEvent, ChatMessage, ChatRole, ConnectionTestResult, ExtractedBlock,
    FailedCommandContext, InlineAiMode, MarkdownSegment, TerminalContext, extract_commands,
    primary_command, split_markdown_segments,
};
