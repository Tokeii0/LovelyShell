//! Windows desktop toast notifications via `cpui-notify 0.4.3`.

use cpui::Waker;
use cpui_notify::{Notification, Notifications, Permission};

use crate::error::Result;

const PANE_KEY_PREFIX: &str = "pane:";

/// Payload delivered when a user clicks a desktop toast notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationClick {
    /// Raw notification key.
    pub key: String,
    /// Associated terminal pane identifier when sent by [`NotificationManager::send_command_finished`].
    pub pane_id: Option<String>,
}

/// Manages Windows toast notifications and click callbacks.
///
/// Thread-safe: methods take `&self`, so it can be shared via `Arc`.
#[derive(Debug)]
pub struct NotificationManager {
    inner: Notifications,
}

impl NotificationManager {
    /// Connect to the Windows notification service.
    ///
    /// Reuses the process `AppUserModelID` when configured via `Options::app_id`.
    pub fn new(app_name: &str, waker: Waker) -> Result<Self> {
        let inner = Notifications::new(app_name, waker)?;
        Ok(Self { inner })
    }

    /// Send a concise Simplified Chinese toast notifying that a background command finished.
    ///
    /// Clicking the toast wakes the app and yields `pane_id` in [`Self::poll_clicked`].
    pub fn send_command_finished(
        &self,
        command_summary: &str,
        duration_secs: u64,
        success: bool,
        pane_id: &str,
    ) -> Result<()> {
        self.send_command_finished_with_options(
            command_summary,
            duration_secs,
            success,
            pane_id,
            false,
            false,
        )
    }

    /// Like [`Self::send_command_finished`], with explicit foreground/sound controls.
    pub fn send_command_finished_with_options(
        &self,
        command_summary: &str,
        duration_secs: u64,
        success: bool,
        pane_id: &str,
        show_in_front: bool,
        silent: bool,
    ) -> Result<()> {
        let (title, body) = format_command_notification(command_summary, duration_secs, success);
        let key = format!("{PANE_KEY_PREFIX}{pane_id}");
        self.send_toast(&key, &title, Some(&body), show_in_front, silent)
    }

    /// Send a toast with pre-formatted `title` and `body` bound to `pane_id` (§8.4 contract).
    pub fn send_command_finished_toast(
        &self,
        title: &str,
        body: &str,
        pane_id: &str,
    ) -> Result<()> {
        let key = format!("{PANE_KEY_PREFIX}{pane_id}");
        self.send_toast(&key, title, Some(body), false, false)
    }

    /// Send an arbitrary toast under `key` (same key replaces existing toast).
    pub fn send_toast(
        &self,
        key: &str,
        title: &str,
        body: Option<&str>,
        show_in_front: bool,
        silent: bool,
    ) -> Result<()> {
        let mut note = Notification::new(title)
            .show_in_front(show_in_front)
            .silent(silent);
        if let Some(body) = body
            && !body.trim().is_empty()
        {
            note = note.body(body);
        }
        self.inner.send(key, note)?;
        Ok(())
    }

    /// Drain all notifications clicked since the last call, oldest first.
    pub fn poll_clicked(&self) -> Vec<NotificationClick> {
        self.inner
            .clicked()
            .into_iter()
            .map(|key| {
                let pane_id = parse_notification_pane_id(&key).map(str::to_owned);
                NotificationClick { key, pane_id }
            })
            .collect()
    }

    /// Remove a specific notification by key.
    pub fn remove(&self, key: &str) {
        self.inner.remove(key);
    }

    /// Clear all active notifications posted by LovelyShell (call on quit if desired).
    pub fn clear(&self) {
        self.inner.clear();
    }

    /// Query Windows notification permission state.
    pub fn permission(&self) -> Permission {
        self.inner.permission()
    }
}

/// Format concise Simplified Chinese title and body for a finished command notification.
pub fn format_command_notification(
    command_summary: &str,
    duration_secs: u64,
    success: bool,
) -> (String, String) {
    let title = if success {
        "命令已完成".to_string()
    } else {
        "命令执行失败".to_string()
    };

    let duration = format_duration_zh(duration_secs);
    let summary = truncate_chars(command_summary.trim(), 72);
    let body = if summary.is_empty() {
        duration
    } else {
        format!("{summary} · {duration}")
    };
    (title, body)
}

/// Extract the `pane_id` embedded in a command notification key.
pub fn parse_notification_pane_id(key: &str) -> Option<&str> {
    key.strip_prefix(PANE_KEY_PREFIX).filter(|id| !id.is_empty())
}

fn format_duration_zh(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}秒")
    } else if secs < 3600 {
        let m = secs / 60;
        let s = secs % 60;
        if s == 0 {
            format!("{m}分钟")
        } else {
            format!("{m}分{s}秒")
        }
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("{h}小时")
        } else {
            format!("{h}小时{m}分")
        }
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_notification_formats_concise_chinese_copy() {
        let (title, body) = format_command_notification("cargo test --workspace", 14, true);
        assert_eq!(title, "命令已完成");
        assert_eq!(body, "cargo test --workspace · 14秒");

        let (title, body) = format_command_notification("npm run build", 135, false);
        assert_eq!(title, "命令执行失败");
        assert_eq!(body, "npm run build · 2分15秒");
    }

    #[test]
    fn pane_id_roundtrips_through_notification_key() {
        let key = format!("{PANE_KEY_PREFIX}abc-123");
        assert_eq!(parse_notification_pane_id(&key), Some("abc-123"));
        assert_eq!(parse_notification_pane_id("other-key"), None);
        assert_eq!(parse_notification_pane_id(PANE_KEY_PREFIX), None);
    }
}
