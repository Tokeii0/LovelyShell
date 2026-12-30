//! Serializable configuration, profile, highlight, AI, snippet, history, SSH, and session models.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::keybindings::{KeybindingEntry, KeybindingMap};
use crate::theme::{DEFAULT_THEME_ID, ThemePalette, resolve_theme};

fn default_true() -> bool {
    true
}

fn default_theme_id() -> String {
    DEFAULT_THEME_ID.to_string()
}

fn default_window_opacity() -> f32 {
    0.94
}

fn default_font_family() -> String {
    "Cascadia Mono".to_string()
}

fn default_cjk_font_family() -> String {
    "Microsoft YaHei UI".to_string()
}

fn default_ui_font_family() -> String {
    "Microsoft YaHei UI".to_string()
}

fn default_font_size() -> f32 {
    13.5
}

fn default_line_height() -> f32 {
    1.28
}

fn default_sidebar_width() -> f32 {
    232.0
}

fn default_inactive_pane_dim() -> f32 {
    0.12
}

fn default_padding_x() -> f32 {
    10.0
}

fn default_padding_y() -> f32 {
    8.0
}

fn default_wallpaper_opacity() -> f32 {
    0.34
}

fn default_wallpaper_blur() -> f32 {
    0.0
}

fn default_scrollback_lines() -> usize {
    10_000
}

fn default_prompt_duration_threshold_ms() -> u64 {
    500
}

fn default_word_separators() -> String {
    " \t\"'`()[]{}<>|;,=".to_string()
}

fn default_window_width() -> f32 {
    1280.0
}

fn default_window_height() -> f32 {
    820.0
}

fn default_quake_hotkey() -> String {
    "Ctrl+`".to_string()
}

fn default_ai_base_url() -> String {
    "https://api.openai.com/v1".to_string()
}

fn default_ai_model() -> String {
    "gpt-4o-mini".to_string()
}

fn default_ai_temperature() -> f32 {
    0.2
}

fn default_ai_auto_temperature() -> bool {
    true
}

fn default_ai_max_context_lines() -> usize {
    80
}

fn default_ai_timeout_secs() -> u64 {
    60
}

fn default_ai_system_prompt() -> String {
    "你是 LovelyShell 内置终端助手，面向 Windows PowerShell / WSL / Bash / CMD 环境，请用简洁清晰的简体中文回答并给出可直接执行的命令。".to_string()
}

fn default_notify_threshold_secs() -> u64 {
    10
}

fn default_ssh_port() -> u16 {
    22
}

fn default_session_version() -> u32 {
    1
}

fn default_run_count() -> u32 {
    1
}

fn clamp_finite(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

/// Windows 11 DWM backdrop material.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropMode {
    #[default]
    Mica,
    MicaAlt,
    Acrylic,
    None,
}

impl BackdropMode {
    pub const ALL: &'static [Self] = &[Self::Mica, Self::MicaAlt, Self::Acrylic, Self::None];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mica => "Mica",
            Self::MicaAlt => "Mica Alt",
            Self::Acrylic => "亚克力",
            Self::None => "纯色",
        }
    }
}

/// Terminal cursor visual style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    #[default]
    Bar,
    Block,
    Underline,
}

impl CursorStyle {
    pub const ALL: &'static [Self] = &[Self::Bar, Self::Block, Self::Underline];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bar => "竖线",
            Self::Block => "方块",
            Self::Underline => "下划线",
        }
    }
}

/// Wallpaper rendering scope.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperScope {
    #[default]
    Window,
    Terminal,
}

impl WallpaperScope {
    pub const ALL: &'static [Self] = &[Self::Window, Self::Terminal];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Window => "整窗",
            Self::Terminal => "仅终端",
        }
    }
}

/// Wallpaper image scaling/fit mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperFit {
    #[default]
    Cover,
    Contain,
    Stretch,
    Tile,
}

impl WallpaperFit {
    pub const ALL: &'static [Self] = &[Self::Cover, Self::Contain, Self::Stretch, Self::Tile];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cover => "填充",
            Self::Contain => "适应",
            Self::Stretch => "拉伸",
            Self::Tile => "平铺",
        }
    }
}

/// Custom software wallpaper settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperConfig {
    pub path: Option<String>,
    pub scope: WallpaperScope,
    pub fit: WallpaperFit,
    #[serde(default = "default_wallpaper_opacity")]
    pub opacity: f32,
    #[serde(default = "default_wallpaper_blur")]
    pub blur: f32,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            path: None,
            scope: WallpaperScope::Window,
            fit: WallpaperFit::Cover,
            opacity: default_wallpaper_opacity(),
            blur: default_wallpaper_blur(),
        }
    }
}

impl WallpaperConfig {
    /// True when a non-empty wallpaper image path is configured.
    pub fn is_active(&self) -> bool {
        self.path
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
    }
}

/// Visual appearance configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    pub backdrop: BackdropMode,
    #[serde(default = "default_window_opacity")]
    pub window_opacity: f32,
    #[serde(default = "default_font_family")]
    pub font_family: String,
    #[serde(default = "default_cjk_font_family")]
    pub cjk_font_family: String,
    #[serde(default = "default_ui_font_family")]
    pub ui_font_family: String,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_true")]
    pub sidebar_visible: bool,
    #[serde(default = "default_inactive_pane_dim")]
    pub inactive_pane_dim: f32,
    #[serde(default = "default_padding_x")]
    pub padding_x: f32,
    #[serde(default = "default_padding_y")]
    pub padding_y: f32,
    #[serde(default)]
    pub wallpaper: WallpaperConfig,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme_id: default_theme_id(),
            backdrop: BackdropMode::Mica,
            window_opacity: default_window_opacity(),
            font_family: default_font_family(),
            cjk_font_family: default_cjk_font_family(),
            ui_font_family: default_ui_font_family(),
            font_size: default_font_size(),
            line_height: default_line_height(),
            sidebar_width: default_sidebar_width(),
            sidebar_visible: true,
            inactive_pane_dim: default_inactive_pane_dim(),
            padding_x: default_padding_x(),
            padding_y: default_padding_y(),
            wallpaper: WallpaperConfig::default(),
        }
    }
}

/// Built-in native colorful prompt style (Starship / Powerlevel10k inspired).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStyle {
    #[default]
    Powerline,
    Starship,
    Minimal,
    Off,
}

impl PromptStyle {
    pub const ALL: &'static [Self] = &[Self::Powerline, Self::Starship, Self::Minimal, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Powerline => "彩块",
            Self::Starship => "简约",
            Self::Minimal => "极简",
            Self::Off => "原生",
        }
    }
}

/// Built-in prompt beautifier settings (zero external dependencies).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptConfig {
    pub style: PromptStyle,
    #[serde(default = "default_true")]
    pub show_git: bool,
    #[serde(default = "default_true")]
    pub show_duration: bool,
    #[serde(default = "default_true")]
    pub show_exit_code: bool,
    pub nerd_icons: bool,
    #[serde(default = "default_prompt_duration_threshold_ms")]
    pub duration_threshold_ms: u64,
    /// Custom symbol/icon/text rendered before the path segment (empty = none / default).
    #[serde(default)]
    pub prefix: String,
}

impl Default for PromptConfig {
    fn default() -> Self {
        Self {
            style: PromptStyle::Powerline,
            show_git: true,
            show_duration: true,
            show_exit_code: true,
            nerd_icons: false,
            duration_threshold_ms: default_prompt_duration_threshold_ms(),
            prefix: String::new(),
        }
    }
}

impl PromptConfig {
    /// Maximum number of Unicode scalar values permitted in `prefix`.
    pub const MAX_PREFIX_CHARS: usize = 16;

    /// Strip control characters, trim outer whitespace, and safely truncate to `MAX_PREFIX_CHARS`.
    pub fn sanitize_prefix(raw: &str) -> String {
        let no_ctrl: String = raw.chars().filter(|&c| !c.is_control()).collect();
        no_ctrl
            .trim()
            .chars()
            .take(Self::MAX_PREFIX_CHARS)
            .collect()
    }

    /// Normalize prompt fields into safe bounds.
    pub fn sanitize(&mut self) {
        self.duration_threshold_ms = self.duration_threshold_ms.clamp(100, 60_000);
        self.prefix = Self::sanitize_prefix(&self.prefix);
    }
}

/// Terminal behavior configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    #[serde(default = "default_scrollback_lines")]
    pub scrollback_lines: usize,
    pub cursor_style: CursorStyle,
    #[serde(default = "default_true")]
    pub cursor_blink: bool,
    pub copy_on_select: bool,
    #[serde(default = "default_true")]
    pub right_click_paste: bool,
    #[serde(default = "default_true")]
    pub shell_integration_default: bool,
    #[serde(default = "default_true")]
    pub log_highlight_enabled: bool,
    #[serde(default = "default_true")]
    pub restore_session: bool,
    pub confirm_close_running: bool,
    #[serde(default = "default_word_separators")]
    pub word_separators: String,
    #[serde(default)]
    pub prompt: PromptConfig,
    /// Pass single-Ctrl shortcuts (`Ctrl+B`, `Ctrl+K`, `Alt+Arrows`, etc.) through to full-screen TUIs.
    #[serde(default = "default_true")]
    pub tui_passthrough_shortcuts: bool,
    /// Automatically strengthen wallpaper scrim contrast while a full-screen Alt-Screen TUI is active.
    #[serde(default = "default_true")]
    pub tui_enhance_contrast: bool,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            scrollback_lines: default_scrollback_lines(),
            cursor_style: CursorStyle::Bar,
            cursor_blink: true,
            copy_on_select: false,
            right_click_paste: true,
            shell_integration_default: true,
            log_highlight_enabled: true,
            restore_session: true,
            confirm_close_running: false,
            word_separators: default_word_separators(),
            prompt: PromptConfig::default(),
            tui_passthrough_shortcuts: true,
            tui_enhance_contrast: true,
        }
    }
}

/// Window geometry, tray, and Quake hotkey settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    #[serde(default = "default_window_width")]
    pub width: f32,
    #[serde(default = "default_window_height")]
    pub height: f32,
    pub maximized: bool,
    #[serde(default = "default_true")]
    pub quake_enabled: bool,
    #[serde(default = "default_quake_hotkey")]
    pub quake_hotkey: String,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    #[serde(default = "default_true")]
    pub check_updates_on_startup: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: default_window_width(),
            height: default_window_height(),
            maximized: false,
            quake_enabled: true,
            quake_hotkey: default_quake_hotkey(),
            minimize_to_tray: true,
            start_minimized: false,
            check_updates_on_startup: true,
        }
    }
}

/// Recognized Windows shell runtime type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellKind {
    #[default]
    Pwsh,
    PowerShell5,
    Cmd,
    Wsl,
    GitBash,
    NuShell,
    Custom,
}

impl ShellKind {
    /// Whether zero-invasive OSC 133/7 shell integration is supported for this shell kind.
    pub const fn supports_shell_integration(self) -> bool {
        matches!(
            self,
            Self::Pwsh | Self::PowerShell5 | Self::Wsl | Self::GitBash | Self::NuShell
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pwsh => "PowerShell 7",
            Self::PowerShell5 => "Windows PowerShell",
            Self::Cmd => "命令提示符",
            Self::Wsl => "WSL2",
            Self::GitBash => "Git Bash",
            Self::NuShell => "NuShell",
            Self::Custom => "自定义",
        }
    }
}

/// Launch profile for a terminal session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellProfile {
    pub id: String,
    pub name: String,
    pub shell_kind: ShellKind,
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: Option<String>,
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub shell_integration: bool,
    pub icon: String,
    pub wsl_distro: Option<String>,
    pub auto_discovered: bool,
}

impl Default for ShellProfile {
    fn default() -> Self {
        Self {
            id: "powershell5".into(),
            name: "Windows PowerShell".into(),
            shell_kind: ShellKind::PowerShell5,
            program: "powershell.exe".into(),
            args: Vec::new(),
            working_dir: None,
            env: BTreeMap::new(),
            shell_integration: true,
            icon: "terminal".into(),
            wsl_distro: None,
            auto_discovered: true,
        }
    }
}

/// Custom regex rule for live terminal log highlighting (paused in full-screen TUI alt-screen).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogHighlightRule {
    pub id: String,
    pub name: String,
    pub pattern: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub bold: bool,
    pub whole_line: bool,
}

impl Default for LogHighlightRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            pattern: String::new(),
            enabled: true,
            fg: None,
            bg: None,
            bold: false,
            whole_line: false,
        }
    }
}

impl LogHighlightRule {
    /// Compile the rule's regular expression pattern.
    pub fn compile(&self) -> std::result::Result<regex::Regex, regex::Error> {
        regex::Regex::new(&self.pattern)
    }

    /// Return `true` if `pattern` is non-empty and compiles cleanly.
    pub fn is_valid(&self) -> bool {
        !self.pattern.trim().is_empty() && self.compile().is_ok()
    }
}

/// Default built-in log highlight rules.
pub fn default_log_highlight_rules() -> Vec<LogHighlightRule> {
    vec![
        LogHighlightRule {
            id: "log-error".into(),
            name: "错误".into(),
            pattern: r"(?i)\b(ERROR|FATAL|PANIC|CRITICAL|EXCEPTION)\b".into(),
            enabled: true,
            fg: Some("#E57373".into()),
            bg: Some("#E5737322".into()),
            bold: true,
            whole_line: false,
        },
        LogHighlightRule {
            id: "log-warn".into(),
            name: "警告".into(),
            pattern: r"(?i)\b(WARN|WARNING|DEPRECATED)\b".into(),
            enabled: true,
            fg: Some("#E5C07B".into()),
            bg: Some("#E5C07B1E".into()),
            bold: true,
            whole_line: false,
        },
        LogHighlightRule {
            id: "log-info".into(),
            name: "信息".into(),
            pattern: r"(?i)\b(INFO|SUCCESS|READY|OK)\b".into(),
            enabled: true,
            fg: Some("#73C991".into()),
            bg: None,
            bold: false,
            whole_line: false,
        },
        LogHighlightRule {
            id: "log-debug".into(),
            name: "调试".into(),
            pattern: r"(?i)\b(DEBUG|TRACE)\b".into(),
            enabled: true,
            fg: Some("#7F8C9E".into()),
            bg: None,
            bold: false,
            whole_line: false,
        },
        LogHighlightRule {
            id: "log-timestamp".into(),
            name: "时间戳".into(),
            pattern: r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b"
                .into(),
            enabled: true,
            fg: Some("#7DCFFF".into()),
            bg: None,
            bold: false,
            whole_line: false,
        },
        LogHighlightRule {
            id: "log-http-err".into(),
            name: "HTTP 错误".into(),
            pattern: r"(?i)\b(?:HTTP/\d(?:\.\d)?\s+|status[=:]\s*)[45]\d{2}\b".into(),
            enabled: true,
            fg: Some("#F38BA8".into()),
            bg: None,
            bold: true,
            whole_line: false,
        },
        LogHighlightRule {
            id: "log-ipv4".into(),
            name: "IPv4 地址".into(),
            pattern: r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b".into(),
            enabled: true,
            fg: Some("#89B4FA".into()),
            bg: None,
            bold: false,
            whole_line: false,
        },
    ]
}

/// Supported AI backend protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    #[default]
    OpenAiCompatible,
    AnthropicCompatible,
    Ollama,
}

impl AiProvider {
    pub const ALL: &'static [Self] = &[
        Self::OpenAiCompatible,
        Self::AnthropicCompatible,
        Self::Ollama,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "OpenAI 兼容",
            Self::AnthropicCompatible => "Anthropic 兼容",
            Self::Ollama => "Ollama",
        }
    }
}

/// AI provider & prompt settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    pub provider: AiProvider,
    pub base_url: String,
    pub api_key: String,
    #[serde(default = "default_ai_model")]
    pub model: String,
    #[serde(default = "default_ai_auto_temperature")]
    pub auto_temperature: bool,
    #[serde(default = "default_ai_temperature")]
    pub temperature: f32,
    #[serde(default = "default_true")]
    pub include_terminal_context: bool,
    #[serde(default = "default_ai_max_context_lines")]
    pub max_context_lines: usize,
    #[serde(default = "default_ai_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_ai_system_prompt")]
    pub system_prompt: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: AiProvider::OpenAiCompatible,
            base_url: String::new(),
            api_key: String::new(),
            model: default_ai_model(),
            auto_temperature: default_ai_auto_temperature(),
            temperature: default_ai_temperature(),
            include_terminal_context: true,
            max_context_lines: default_ai_max_context_lines(),
            timeout_secs: default_ai_timeout_secs(),
            system_prompt: default_ai_system_prompt(),
        }
    }
}

impl AiConfig {
    /// Resolve API key from config first, then provider-appropriate environment variables.
    pub fn effective_api_key(&self) -> Option<String> {
        let trimmed = self.api_key.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        let env_keys: &[&str] = match self.provider {
            AiProvider::AnthropicCompatible => &["LOVELYSHELL_AI_API_KEY", "ANTHROPIC_API_KEY"],
            AiProvider::OpenAiCompatible | AiProvider::Ollama => {
                &["LOVELYSHELL_AI_API_KEY", "OPENAI_API_KEY"]
            }
        };
        for env_key in env_keys {
            if let Ok(val) = std::env::var(env_key) {
                let v = val.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
        None
    }

    /// Resolve effective base URL, supplying each provider's canonical default when blank.
    /// Preserves a trailing `#` marker used to opt out of endpoint auto-completion.
    pub fn effective_base_url(&self) -> String {
        let trimmed = self.base_url.trim();
        if !trimmed.is_empty() {
            if trimmed.ends_with('#') {
                return trimmed.to_string();
            }
            return trimmed.trim_end_matches('/').to_string();
        }
        match self.provider {
            AiProvider::OpenAiCompatible => default_ai_base_url(),
            AiProvider::AnthropicCompatible => "https://api.anthropic.com".to_string(),
            AiProvider::Ollama => "http://127.0.0.1:11434".to_string(),
        }
    }
}

/// Desktop toast notification settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_notify_threshold_secs")]
    pub long_command_threshold_secs: u64,
    #[serde(default = "default_true")]
    pub only_when_unfocused: bool,
    pub notify_on_bell: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            long_command_threshold_secs: default_notify_threshold_secs(),
            only_when_unfocused: true,
            notify_on_bell: false,
        }
    }
}

/// Reusable saved command snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetEntry {
    pub id: Uuid,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub auto_run: bool,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

impl SnippetEntry {
    pub fn new(name: impl Into<String>, command: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            command: command.into(),
            tags: Vec::new(),
            folder: None,
            auto_run: false,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Cross-session command history entry captured via OSC 133 or manual submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub shell: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default = "Utc::now")]
    pub timestamp: DateTime<Utc>,
    #[serde(default = "default_run_count")]
    pub run_count: u32,
}

/// SSH host entry (either parsed from `~/.ssh/config` or created in LovelyShell).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshHostEntry {
    pub id: String,
    pub alias: String,
    pub host_name: String,
    pub user: Option<String>,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub identity_file: Option<String>,
    pub extra_args: Vec<String>,
    pub group: Option<String>,
    pub favorite: bool,
    pub from_ssh_config: bool,
}

impl Default for SshHostEntry {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            alias: String::new(),
            host_name: String::new(),
            user: None,
            port: default_ssh_port(),
            identity_file: None,
            extra_args: Vec::new(),
            group: None,
            favorite: false,
            from_ssh_config: false,
        }
    }
}

impl SshHostEntry {
    /// Build arguments for Windows native `ssh.exe`.
    pub fn build_ssh_args(&self) -> Vec<String> {
        if self.from_ssh_config && !self.alias.trim().is_empty() && self.extra_args.is_empty() {
            return vec![self.alias.clone()];
        }
        let mut args = Vec::new();
        if self.port != 22 && self.port != 0 {
            args.push("-p".into());
            args.push(self.port.to_string());
        }
        if let Some(ref key) = self.identity_file
            && !key.trim().is_empty()
        {
            args.push("-i".into());
            args.push(key.clone());
        }
        args.extend(self.extra_args.iter().cloned());

        let host = if !self.host_name.trim().is_empty() {
            self.host_name.trim()
        } else {
            self.alias.trim()
        };
        if let Some(ref user) = self.user
            && !user.trim().is_empty()
        {
            args.push(format!("{}@{}", user.trim(), host));
        } else if !host.is_empty() {
            args.push(host.to_string());
        }
        args
    }
}

/// Split orientation persisted in session snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxisState {
    Horizontal,
    Vertical,
}

/// Recursive binary split-pane tree persisted in `session.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SplitNodeState {
    Leaf {
        pane_id: Uuid,
        profile_id: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        title: Option<String>,
    },
    Split {
        axis: SplitAxisState,
        ratio: f32,
        first: Box<SplitNodeState>,
        second: Box<SplitNodeState>,
    },
}

/// Persisted tab state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    pub id: Uuid,
    pub title: String,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub split_root: SplitNodeState,
    pub active_pane_id: Uuid,
}

/// Persisted workspace state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub active_tab_id: Option<Uuid>,
}

/// Full restorable session snapshot saved in `session.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    #[serde(default = "default_session_version")]
    pub version: u32,
    pub workspaces: Vec<WorkspaceState>,
    pub active_workspace_id: Option<Uuid>,
    #[serde(default = "default_true")]
    pub sidebar_visible: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "Utc::now")]
    pub saved_at: DateTime<Utc>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            version: default_session_version(),
            workspaces: Vec::new(),
            active_workspace_id: None,
            sidebar_visible: true,
            sidebar_width: default_sidebar_width(),
            saved_at: Utc::now(),
        }
    }
}

/// Root `config.toml` configuration model (single source of truth).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub appearance: AppearanceConfig,
    pub terminal: TerminalConfig,
    pub window: WindowConfig,
    pub profiles: Vec<ShellProfile>,
    pub default_profile_id: Option<String>,
    pub keybindings: Vec<KeybindingEntry>,
    #[serde(default = "default_log_highlight_rules")]
    pub log_highlights: Vec<LogHighlightRule>,
    pub ssh_hosts: Vec<SshHostEntry>,
    pub ai: AiConfig,
    pub notifications: NotificationConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            appearance: AppearanceConfig::default(),
            terminal: TerminalConfig::default(),
            window: WindowConfig::default(),
            profiles: Vec::new(),
            default_profile_id: None,
            keybindings: Vec::new(),
            log_highlights: default_log_highlight_rules(),
            ssh_hosts: Vec::new(),
            ai: AiConfig::default(),
            notifications: NotificationConfig::default(),
        }
    }
}

impl AppConfig {
    /// Resolve active theme palette from `appearance.theme_id`.
    pub fn theme(&self) -> ThemePalette {
        resolve_theme(&self.appearance.theme_id)
    }

    /// Resolve active shortcut map combining defaults and user overrides.
    pub fn keybinding_map(&self) -> KeybindingMap {
        KeybindingMap::from_overrides(&self.keybindings)
    }

    /// Clamp numeric settings into safe UI/rendering bounds (recovering NaN/Inf to defaults).
    pub fn sanitize(&mut self) {
        self.appearance.window_opacity = clamp_finite(
            self.appearance.window_opacity,
            default_window_opacity(),
            0.70,
            1.0,
        );
        self.appearance.font_size =
            clamp_finite(self.appearance.font_size, default_font_size(), 8.0, 48.0);
        self.appearance.line_height =
            clamp_finite(self.appearance.line_height, default_line_height(), 1.0, 2.5);
        self.appearance.sidebar_width = clamp_finite(
            self.appearance.sidebar_width,
            default_sidebar_width(),
            180.0,
            360.0,
        );
        self.appearance.inactive_pane_dim = clamp_finite(
            self.appearance.inactive_pane_dim,
            default_inactive_pane_dim(),
            0.0,
            0.5,
        );
        self.appearance.padding_x =
            clamp_finite(self.appearance.padding_x, default_padding_x(), 0.0, 40.0);
        self.appearance.padding_y =
            clamp_finite(self.appearance.padding_y, default_padding_y(), 0.0, 40.0);
        if self.appearance.font_family.trim().is_empty() {
            self.appearance.font_family = default_font_family();
        }
        if self.appearance.cjk_font_family.trim().is_empty() {
            self.appearance.cjk_font_family = default_cjk_font_family();
        }
        if self.appearance.ui_font_family.trim().is_empty() {
            self.appearance.ui_font_family = default_ui_font_family();
        }
        self.appearance.wallpaper.path = self
            .appearance
            .wallpaper
            .path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(ToString::to_string);
        self.appearance.wallpaper.opacity = clamp_finite(
            self.appearance.wallpaper.opacity,
            default_wallpaper_opacity(),
            0.05,
            1.0,
        );
        self.appearance.wallpaper.blur = clamp_finite(
            self.appearance.wallpaper.blur,
            default_wallpaper_blur(),
            0.0,
            24.0,
        );

        self.terminal.scrollback_lines = self.terminal.scrollback_lines.clamp(500, 200_000);
        self.terminal.prompt.sanitize();

        self.window.width = clamp_finite(self.window.width, default_window_width(), 640.0, 7680.0);
        self.window.height =
            clamp_finite(self.window.height, default_window_height(), 420.0, 4320.0);

        self.ai.temperature =
            clamp_finite(self.ai.temperature, default_ai_temperature(), 0.0, 2.0);
        self.ai.max_context_lines = self.ai.max_context_lines.clamp(10, 500);
        self.ai.timeout_secs = self.ai.timeout_secs.clamp(5, 300);

        self.notifications.long_command_threshold_secs =
            self.notifications.long_command_threshold_secs.clamp(1, 3600);
    }

    /// Merge auto-discovered Windows shells into `profiles` without overwriting user-edited profiles.
    pub fn merge_discovered_profiles(&mut self, discovered: Vec<ShellProfile>) {
        for mut prof in discovered {
            if !self
                .profiles
                .iter()
                .any(|existing| existing.id.eq_ignore_ascii_case(&prof.id))
            {
                prof.shell_integration =
                    self.terminal.shell_integration_default && prof.shell_kind.supports_shell_integration();
                self.profiles.push(prof);
            }
        }

        let default_valid = self
            .default_profile_id
            .as_deref()
            .is_some_and(|id| self.profiles.iter().any(|p| p.id == id));

        if !default_valid {
            // Prefer pwsh -> Windows PowerShell -> CMD -> first available profile.
            let preferred = self
                .profiles
                .iter()
                .find(|p| p.shell_kind == ShellKind::Pwsh)
                .or_else(|| {
                    self.profiles
                        .iter()
                        .find(|p| p.shell_kind == ShellKind::PowerShell5)
                })
                .or_else(|| self.profiles.iter().find(|p| p.shell_kind == ShellKind::Cmd))
                .or_else(|| self.profiles.first());

            self.default_profile_id = preferred.map(|p| p.id.clone());
        }
    }

    /// Return the configured default shell profile, falling back to the first profile.
    pub fn active_default_profile(&self) -> Option<&ShellProfile> {
        if let Some(ref id) = self.default_profile_id
            && let Some(profile) = self.profiles.iter().find(|p| p.id == *id)
        {
            return Some(profile);
        }
        self.profiles.first()
    }
}
