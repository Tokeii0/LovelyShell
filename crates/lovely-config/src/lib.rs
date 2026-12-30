//! Configuration, themes, profiles, keybindings, snippets, smart history,
//! SSH host store, session persistence, and TOML hot-reload for LovelyShell.

pub mod error;
pub mod keybindings;
pub mod model;
pub mod paths;
pub mod store;
pub mod theme;

/// Crate identifier.
pub const CRATE_NAME: &str = "lovely-config";

pub use error::{ConfigError, Result};
pub use keybindings::{
    KeyAction, KeyChord, KeyCode, KeybindingEntry, KeybindingMap, Modifiers, default_keybindings,
};
pub use model::{
    AiConfig, AiProvider, AppConfig, AppearanceConfig, BackdropMode, CursorStyle, HistoryEntry,
    LogHighlightRule, NotificationConfig, PromptConfig, PromptStyle, SessionState, ShellKind,
    ShellProfile, SnippetEntry, SplitAxisState, SplitNodeState, SshHostEntry, TabState,
    TerminalConfig, WallpaperConfig, WallpaperFit, WallpaperScope, WindowConfig, WorkspaceState,
    default_log_highlight_rules,
};
pub use paths::AppPaths;
pub use store::{
    ConfigEvent, ConfigManager, HistoryStore, SessionStore, SnippetStore, SshStore, WakeupCallback,
    write_atomic,
};
pub use theme::{
    AnsiPalette, ColorRgb, ColorRgba, DEFAULT_THEME_ID, ThemePalette, builtin_themes,
    resolve_theme, theme_catppuccin_latte, theme_catppuccin_mocha, theme_mist_dusk,
    theme_mist_frost, theme_nord, theme_rose_pine, theme_tokyo_night,
};
