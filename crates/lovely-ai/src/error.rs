//! Error types for `lovely-ai`.

use serde_json::Value;
use thiserror::Error;

const MAX_ERROR_DETAIL_CHARS: usize = 120;

/// Concise error type for AI requests and response parsing.
#[derive(Debug, Error)]
pub enum AiError {
    #[error("未配置 API Key")]
    MissingApiKey,

    #[error("接口地址无效: {0}")]
    InvalidEndpoint(String),

    #[error("连接失败: {0}")]
    ConnectionFailed(String),

    #[error("请求超时")]
    Timeout,

    #[error("接口错误 ({status}): {detail}")]
    HttpStatus { status: u16, detail: String },

    #[error("接口错误: {0}")]
    ServerError(String),

    #[error("响应解析失败: {0}")]
    ParseError(String),

    #[error("已取消")]
    Cancelled,
}

impl AiError {
    /// Short, direct Simplified Chinese message suitable for inline UI display.
    pub fn ui_message(&self) -> String {
        match self {
            Self::MissingApiKey => "未配置 API Key".into(),
            Self::InvalidEndpoint(_) => "接口地址无效".into(),
            Self::ConnectionFailed(_) => "连接失败".into(),
            Self::Timeout => "请求超时".into(),
            Self::HttpStatus { status, detail } => {
                if let Some(reason) = extract_concise_error_detail(detail) {
                    format!("接口错误 ({status}): {reason}")
                } else {
                    format!("接口错误 ({status})")
                }
            }
            Self::ServerError(detail) => {
                if let Some(reason) = extract_concise_error_detail(detail) {
                    format!("接口错误: {reason}")
                } else {
                    "接口错误".into()
                }
            }
            Self::ParseError(_) => "响应解析失败".into(),
            Self::Cancelled => "已取消".into(),
        }
    }
}

/// Extract a concise single-line reason (at most 120 chars) from an AI server error payload.
///
/// Supports JSON envelopes (`error.message`, `error`, `message`, `detail`, `msg`) as well as
/// plain-text responses.
pub fn extract_concise_error_detail(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let extracted = serde_json::from_str::<Value>(trimmed)
        .ok()
        .and_then(|json| extract_json_error_text(&json))
        .unwrap_or_else(|| {
            trimmed
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or(trimmed)
                .to_string()
        });

    let collapsed = extracted
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }

    if collapsed.chars().count() <= MAX_ERROR_DETAIL_CHARS {
        Some(collapsed)
    } else {
        let truncated: String = collapsed
            .chars()
            .take(MAX_ERROR_DETAIL_CHARS.saturating_sub(1))
            .collect();
        Some(format!("{truncated}…"))
    }
}

fn extract_json_error_text(json: &Value) -> Option<String> {
    if let Some(err_val) = json.get("error") {
        if let Some(msg) = err_val
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(msg.to_string());
        }
        if let Some(s) = err_val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
        if let Some(detail) = err_val
            .get("detail")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(detail.to_string());
        }
    }

    for key in ["message", "detail", "msg"] {
        if let Some(s) = json
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
    }

    None
}
