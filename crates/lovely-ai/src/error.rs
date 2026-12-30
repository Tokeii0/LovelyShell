//! Error types for `lovely-ai`.

use thiserror::Error;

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

    #[error("接口错误 ({status})")]
    HttpStatus { status: u16, detail: String },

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
            Self::HttpStatus { status, .. } => format!("接口错误 ({status})"),
            Self::ParseError(_) => "响应解析失败".into(),
            Self::Cancelled => "已取消".into(),
        }
    }
}
