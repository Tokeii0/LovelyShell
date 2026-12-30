//! Concise Simplified Chinese prompt builders for inline AI, error diagnosis, and chat.

use lovely_config::AiConfig;
use serde::Serialize;

use crate::types::{
    ChatMessage, ChatRole, FailedCommandContext, InlineAiMode, TerminalContext, truncate_tail_chars,
};

/// Wire-ready chat message passed to OpenAI-compatible or Ollama chat APIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptMessage {
    pub role: ChatRole,
    pub content: String,
}

impl PromptMessage {
    pub fn new(role: ChatRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
        }
    }
}

/// Infer a fenced code block language hint from the active shell display name.
pub fn shell_fence_lang(shell_name: &str) -> &'static str {
    let lower = shell_name.trim().to_ascii_lowercase();
    if lower.contains("powershell") || lower.contains("pwsh") {
        "powershell"
    } else if lower.contains("cmd") || lower.contains("命令提示符") {
        "cmd"
    } else if lower.contains("nushell")
        || lower == "nu"
        || lower.ends_with(" nu")
        || lower.ends_with("nu.exe")
    {
        "nu"
    } else {
        "bash"
    }
}

/// Build messages for the `Ctrl+K` inline AI bar (`生成` / `解释`).
pub fn build_inline_messages(
    config: &AiConfig,
    mode: InlineAiMode,
    input: &str,
    ctx: &TerminalContext,
) -> Vec<PromptMessage> {
    let fence = shell_fence_lang(&ctx.shell_name);
    match mode {
        InlineAiMode::Generate => {
            let system = format!(
                "你是 Windows 终端命令生成助手。请严格遵循：\n\
                 1. 适配当前 Shell（{}），优先输出一个可直接执行的命令并包裹在 ```{} 代码块中。\n\
                 2. 代码块后仅附一句简短简体中文说明（不超过 25 字）。\n\
                 3. 不要寒暄、不要免责声明、不要多余铺垫。",
                ctx.shell_name, fence
            );
            let context_block =
                ctx.format_for_prompt(config.max_context_lines, config.include_terminal_context);
            let user = format!("{context_block}\n需求: {}", input.trim());
            vec![
                PromptMessage::new(ChatRole::System, system),
                PromptMessage::new(ChatRole::User, user),
            ]
        }
        InlineAiMode::Explain => {
            let system = "你是终端命令解释助手。请用简明简体中文直接拆解命令作用、关键参数与潜在副作用（使用精简条目），不要寒暄或冗长铺垫。";
            let user = format!("Shell: {}\n命令: {}", ctx.shell_name, input.trim());
            vec![
                PromptMessage::new(ChatRole::System, system),
                PromptMessage::new(ChatRole::User, user),
            ]
        }
    }
}

/// Build messages for OSC 133 failed-command diagnosis & fix generation.
pub fn build_diagnose_messages(
    _config: &AiConfig,
    failed: &FailedCommandContext,
) -> Vec<PromptMessage> {
    let fence = shell_fence_lang(&failed.shell_name);
    let system = format!(
        "你是终端排障助手。请针对失败命令：\n\
         1. 用 1-2 句简明简体中文直指根因。\n\
         2. 给出适配当前 Shell（{}）的修复命令并包裹在 ```{} 代码块中。\n\
         3. 不要寒暄、不要道歉、不要冗余说明。",
        failed.shell_name, fence
    );

    let mut user = String::new();
    user.push_str(&format!("Shell: {}\n", failed.shell_name));
    if let Some(ref cwd) = failed.cwd
        && !cwd.trim().is_empty()
    {
        user.push_str(&format!("目录: {}\n", cwd.trim()));
    }
    if let Some(code) = failed.exit_code {
        user.push_str(&format!("退出码: {code}\n"));
    }
    user.push_str(&format!("命令: {}\n", failed.command.trim()));

    let output_tail = truncate_tail_chars(failed.output.trim(), 4000);
    if !output_tail.is_empty() {
        user.push_str("输出:\n```\n");
        user.push_str(output_tail);
        user.push_str("\n```");
    }

    vec![
        PromptMessage::new(ChatRole::System, system),
        PromptMessage::new(ChatRole::User, user),
    ]
}

/// Build messages for multi-turn sidebar AI chat, injecting `TerminalContext` only when provided.
pub fn build_chat_messages(
    config: &AiConfig,
    history: &[ChatMessage],
    ctx: Option<&TerminalContext>,
) -> Vec<PromptMessage> {
    let base_system = if config.system_prompt.trim().is_empty() {
        "你是 LovelyShell 终端开发助手。请使用简洁清晰的简体中文回答，命令行方案使用代码块包裹，避免冗长客套。"
    } else {
        config.system_prompt.trim()
    };

    let mut system = base_system.to_string();
    if let Some(term_ctx) = ctx {
        let formatted = term_ctx.format_for_prompt(config.max_context_lines, true);
        if !formatted.trim().is_empty() {
            system.push_str("\n\n当前终端上下文：\n");
            system.push_str(formatted.trim());
        }
    }

    let mut messages = Vec::with_capacity(history.len() + 1);
    messages.push(PromptMessage::new(ChatRole::System, system));

    for msg in history {
        if msg.role == ChatRole::System || msg.content.trim().is_empty() {
            continue;
        }
        messages.push(PromptMessage::new(msg.role, msg.content.clone()));
    }

    messages
}
