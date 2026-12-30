//! Error types for `lovely-win`.

use thiserror::Error;

/// Errors returned by Windows native integration routines.
#[derive(Debug, Error)]
pub enum WinError {
    /// Failed to parse or validate a configured hotkey string.
    #[error("快捷键无效: {0}")]
    InvalidHotkey(String),
    /// Global shortcut is already registered by another application.
    #[error("快捷键已被占用")]
    HotkeyTaken,
    /// Global shortcut uses a key or modifier unsupported by Windows `RegisterHotKey`.
    #[error("不支持该快捷键")]
    HotkeyUnsupported,
    /// Desktop integration (`cpui-desktop`) error.
    #[error("桌面集成失败: {0}")]
    Desktop(String),
    /// Desktop notification (`cpui-notify`) error.
    #[error("通知发送失败: {0}")]
    Notify(String),
    /// Failed to open a URL, path, or external editor.
    #[error("打开失败: {0}")]
    OpenFailed(String),
    /// Default terminal registration or COM handoff error.
    #[error("默认终端错误: {0}")]
    DefaultTerminal(String),
    /// Underlying I/O error.
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

impl From<cpui_desktop::Error> for WinError {
    fn from(err: cpui_desktop::Error) -> Self {
        match err {
            cpui_desktop::Error::Taken => Self::HotkeyTaken,
            cpui_desktop::Error::Unsupported => Self::HotkeyUnsupported,
            other => Self::Desktop(other.to_string()),
        }
    }
}

impl From<cpui_notify::Error> for WinError {
    fn from(err: cpui_notify::Error) -> Self {
        Self::Notify(err.to_string())
    }
}

/// Convenience result alias for `lovely-win`.
pub type Result<T> = std::result::Result<T, WinError>;
