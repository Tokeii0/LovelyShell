//! CPUI 0.4.3 user interface for LovelyShell: Arc/Zed vertical tab sidebar,
//! custom top bar, recursive split-pane terminal canvas, rich bottom status bar,
//! command palette, `Ctrl+K` AI bar, search overlay, and live settings modal.

pub mod app;
pub mod command_palette;
pub mod inline_overlays;
pub mod model;
pub mod settings_view;
pub mod sidebar;
pub mod split_view;
pub mod statusbar;
pub mod terminal_view;
pub mod theme_bridge;
pub mod titlebar;
pub mod wallpaper;
pub mod widgets;

/// Crate identifier.
pub const CRATE_NAME: &str = "lovely-ui";

pub use command_palette::{
    CommandPaletteState, PaletteCategory, PaletteItem, PaletteSelection, filter_palette_items,
    render_command_palette,
};
pub use model::{
    GutterMenuState, InlineAiOverlayState, LastCommandStatus, OverlayAction, ProfileSummary,
    SearchOverlayState, SidebarAction, SidebarSection, SidebarTabSummary, SidebarUiState,
    SidebarView, SnippetDraft, SplitViewAction, SshHostDraft, StatusbarAction, StatusbarView,
    TabStatusDot, TerminalPaneAction, TerminalPaneMeta, TitlebarAction, TitlebarView, ToastState,
    ToastTone, WorkspaceSummary,
};
pub use settings_view::{SettingsAction, SettingsState, SettingsTab, render_settings_modal};
pub use theme_bridge::{
    BUILTIN_MONO_FAMILIES, SystemFontEntry, UiTokens, apply_runtime_fonts, build_font_set,
    build_font_set_for, list_installed_fonts, mono_font_for, mono_font_kind_for,
    refresh_installed_fonts, rgb_alpha_to_cpui, rgb_to_cpui, rgba_to_cpui, with_alpha,
};
