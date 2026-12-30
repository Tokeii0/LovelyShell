//! Error types for `lovely-config`.

use std::path::PathBuf;
use thiserror::Error;

/// Unified error type for configuration loading, validation, persistence, and watching.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("文件读写失败 ({path}): {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("配置解析失败 ({path}): {source}")]
    TomlDeserialize {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("配置序列化失败: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("数据序列化失败: {0}")]
    Json(#[from] serde_json::Error),

    #[error("文件监控初始化失败: {0}")]
    Watch(#[from] notify::Error),

    #[error("无效快捷键: {0}")]
    InvalidKeyChord(String),

    #[error("无效颜色值: {0}")]
    InvalidColor(String),
}

/// Convenience result alias for `lovely-config`.
pub type Result<T> = std::result::Result<T, ConfigError>;
