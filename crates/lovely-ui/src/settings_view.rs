//! Live 2-column Settings modal (`Ctrl+,`) with two-way TOML hot-reload synchronization.

use std::path::Path;

use cpui::{Bitmap, FileDialog, IconName, Key, Rect, Sizing, Ui};
use lovely_ai::{ConnectionTestResult, resolve_chat_endpoint};
use lovely_config::{
    AiConfig, AiProvider, AppConfig, BackdropMode, ColorRgba, CursorStyle, KeyAction, KeyChord,
    KeybindingEntry, LogHighlightRule, PromptConfig, PromptStyle, ThemePalette, WallpaperFit,
    WallpaperScope, builtin_themes,
};
use uuid::Uuid;

use crate::model::{DefaultTerminalAction, DefaultTerminalViewStatus};
use crate::theme_bridge::{
    SystemFontEntry, UiTokens, list_installed_fonts, refresh_installed_fonts, rgb_to_cpui,
    rgba_to_cpui,
};
use crate::widgets::{
    choice_chips, empty_state, hairline_divider, icon_button, keycap_badge, modal_backdrop,
    modal_card, pill_button, section_title, setting_row, slider_row, status_dot, toggle_row,
    vertical_hairline,
};

const WALLPAPER_DIALOG_KEY: &str = "lovelyshell-wallpaper";

/// Which font family slot is currently being edited by the inline system font picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontSlot {
    Terminal,
    Cjk,
    Ui,
}

impl FontSlot {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Terminal => "终端字体",
            Self::Cjk => "中文回退",
            Self::Ui => "界面字体",
        }
    }
}

/// Optional borrowed context supplied by the app shell for Settings previews (wallpaper thumb/error).
#[derive(Debug, Clone, Copy, Default)]
pub struct SettingsViewContext<'a> {
    pub wallpaper_thumb: Option<&'a Bitmap>,
    pub wallpaper_error: Option<&'a str>,
}

/// Category tabs in the left navigation rail of the Settings modal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Terminal,
    LogHighlight,
    Shell,
    Keybindings,
    Ai,
    Desktop,
}

impl SettingsTab {
    pub const ALL: &'static [Self] = &[
        Self::Appearance,
        Self::Terminal,
        Self::LogHighlight,
        Self::Shell,
        Self::Keybindings,
        Self::Ai,
        Self::Desktop,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::Terminal => "终端",
            Self::LogHighlight => "日志高亮",
            Self::Shell => "Shell",
            Self::Keybindings => "快捷键",
            Self::Ai => "AI 助手",
            Self::Desktop => "桌面",
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Terminal => IconName::Terminal,
            Self::LogHighlight => IconName::FileSearch,
            Self::Shell => IconName::FileShell,
            Self::Keybindings => IconName::Keyboard,
            Self::Ai => IconName::Sparkle,
            Self::Desktop => IconName::Settings,
        }
    }
}

/// Action emitted by [`render_settings_modal`] back to the application controller.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum SettingsAction {
    Save(AppConfig),
    OpenConfigFile,
    ReloadConfig,
    Close,
}

/// Asynchronous AI maintenance command requested from the Settings modal.
#[derive(Debug, Clone)]
pub enum SettingsAiCommand {
    FetchModels(AiConfig),
    TestConnection(AiConfig),
}

/// Stateful backing data for the Settings modal.
#[derive(Debug, Clone)]
pub struct SettingsState {
    pub open: bool,
    pub active_tab: SettingsTab,
    pub draft: AppConfig,
    pub keybinding_filter: String,
    pub editing_action: Option<KeyAction>,
    pub editing_keys_buf: String,
    pub keybinding_error: Option<String>,
    pub show_api_key: bool,
    pub scrollback_input: String,
    pub notify_threshold_input: String,
    pub selected_profile_id: Option<String>,
    pub profile_args_buf: String,
    pub profile_cwd_buf: String,
    pub system_fonts: Vec<SystemFontEntry>,
    pub fonts_loading: bool,
    pub active_font_picker: Option<FontSlot>,
    pub font_search: String,
    pub mono_only: bool,
    just_opened_font_picker: bool,
    pub ai_models: Vec<String>,
    pub ai_models_loading: bool,
    pub ai_models_error: Option<String>,
    pub ai_model_dropdown_open: bool,
    pub ai_test_loading: bool,
    pub ai_test_result: Option<ConnectionTestResult>,
    pending_ai_cmd: Option<SettingsAiCommand>,
    check_updates_requested: bool,
    pub default_terminal: DefaultTerminalViewStatus,
    pending_default_terminal_action: Option<DefaultTerminalAction>,
}

impl SettingsState {
    pub fn new(config: &AppConfig) -> Self {
        let mut state = Self {
            open: false,
            active_tab: SettingsTab::Appearance,
            draft: config.clone(),
            keybinding_filter: String::new(),
            editing_action: None,
            editing_keys_buf: String::new(),
            keybinding_error: None,
            show_api_key: false,
            scrollback_input: config.terminal.scrollback_lines.to_string(),
            notify_threshold_input: config.notifications.long_command_threshold_secs.to_string(),
            selected_profile_id: None,
            profile_args_buf: String::new(),
            profile_cwd_buf: String::new(),
            system_fonts: Vec::new(),
            fonts_loading: false,
            active_font_picker: None,
            font_search: String::new(),
            mono_only: true,
            just_opened_font_picker: false,
            ai_models: Vec::new(),
            ai_models_loading: false,
            ai_models_error: None,
            ai_model_dropdown_open: false,
            ai_test_loading: false,
            ai_test_result: None,
            pending_ai_cmd: None,
            check_updates_requested: false,
            default_terminal: DefaultTerminalViewStatus::default(),
            pending_default_terminal_action: None,
        };
        state.sync_selected_profile_buffers();
        state
    }

    /// Open the settings modal seeded with the latest active `AppConfig`.
    pub fn open_with(&mut self, config: &AppConfig) {
        self.sync_from_config(config);
        self.ensure_fonts_loaded();
        self.open = true;
    }

    /// Synchronize draft and text buffers after external TOML reload.
    pub fn sync_from_config(&mut self, config: &AppConfig) {
        self.draft = config.clone();
        self.scrollback_input = config.terminal.scrollback_lines.to_string();
        self.notify_threshold_input = config.notifications.long_command_threshold_secs.to_string();
        self.editing_action = None;
        self.editing_keys_buf.clear();
        self.keybinding_error = None;
        self.active_font_picker = None;
        self.font_search.clear();
        self.ai_model_dropdown_open = false;
        self.sync_selected_profile_buffers();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.editing_action = None;
        self.keybinding_error = None;
        self.active_font_picker = None;
        self.font_search.clear();
        self.ai_model_dropdown_open = false;
    }

    /// Take the next pending asynchronous AI command (`FetchModels` or `TestConnection`).
    pub fn take_pending_ai_command(&mut self) -> Option<SettingsAiCommand> {
        self.pending_ai_cmd.take()
    }

    /// Take and clear any pending manual software update check requested from Settings.
    pub fn take_check_updates_requested(&mut self) -> bool {
        std::mem::replace(&mut self.check_updates_requested, false)
    }

    /// Update the live Windows 11 Default Terminal status displayed under Settings -> Desktop.
    pub fn set_default_terminal_status(&mut self, status: DefaultTerminalViewStatus) {
        self.default_terminal = status;
    }

    /// Take and clear the next pending Windows 11 Default Terminal action requested from Settings.
    pub fn take_default_terminal_action(&mut self) -> Option<DefaultTerminalAction> {
        self.pending_default_terminal_action.take()
    }

    /// Deliver the asynchronous result of `AiClient::fetch_models` into the Settings UI.
    pub fn set_ai_models_result(&mut self, result: Result<Vec<String>, String>) {
        self.ai_models_loading = false;
        match result {
            Ok(models) => {
                self.ai_models = models;
                self.ai_models_error = None;
                self.ai_model_dropdown_open = !self.ai_models.is_empty();
            }
            Err(err) => {
                self.ai_models_error = Some(err);
                self.ai_model_dropdown_open = false;
            }
        }
    }

    /// Deliver the asynchronous result of `AiClient::test_connection` into the Settings UI.
    pub fn set_ai_test_result(&mut self, result: ConnectionTestResult) {
        self.ai_test_loading = false;
        self.ai_test_result = Some(result);
    }

    /// Lazily populate `system_fonts` from the OS font catalog if not yet loaded.
    pub fn ensure_fonts_loaded(&mut self) {
        if self.system_fonts.is_empty() {
            self.system_fonts = list_installed_fonts();
        }
        self.fonts_loading = false;
    }

    /// Force a fresh OS font rescan (invoked by the refresh button in the font picker).
    pub fn refresh_fonts(&mut self) {
        self.system_fonts = refresh_installed_fonts();
        self.fonts_loading = false;
    }

    /// Replace the cached system font list directly (useful for deterministic tests).
    pub fn set_system_fonts(&mut self, fonts: Vec<SystemFontEntry>) {
        self.system_fonts = fonts;
        self.fonts_loading = false;
    }

    /// Toggle the inline searchable font picker for `slot`.
    pub fn toggle_font_picker(&mut self, slot: FontSlot) {
        if self.active_font_picker == Some(slot) {
            self.close_font_picker();
            return;
        }
        self.ensure_fonts_loaded();
        self.active_font_picker = Some(slot);
        self.font_search.clear();
        self.mono_only = matches!(slot, FontSlot::Terminal);
        self.just_opened_font_picker = true;
    }

    /// Close the inline font picker panel.
    pub fn close_font_picker(&mut self) {
        self.active_font_picker = None;
        self.font_search.clear();
        self.just_opened_font_picker = false;
    }

    fn sync_selected_profile_buffers(&mut self) {
        if let Some(ref sel_id) = self.selected_profile_id
            && let Some(prof) = self.draft.profiles.iter().find(|p| p.id == *sel_id)
        {
            self.profile_args_buf = prof.args.join(" ");
            self.profile_cwd_buf = prof.working_dir.clone().unwrap_or_default();
        } else {
            self.selected_profile_id = None;
            self.profile_args_buf.clear();
            self.profile_cwd_buf.clear();
        }
    }
}

/// Filter and rank installed system fonts against `query` (matches English names & localized Chinese aliases).
pub fn filter_system_fonts<'a>(
    fonts: &'a [SystemFontEntry],
    query: &str,
    mono_only: bool,
) -> Vec<&'a SystemFontEntry> {
    let q = query.trim().to_lowercase();
    let mut matched: Vec<(u8, &'a SystemFontEntry)> = fonts
        .iter()
        .filter(|entry| !mono_only || entry.monospaced)
        .filter_map(|entry| {
            if q.is_empty() {
                return Some((2, entry));
            }
            let name_l = entry.name.to_lowercase();
            if name_l == q || entry.aliases.iter().any(|a| a.to_lowercase() == q) {
                return Some((0, entry));
            }
            if name_l.starts_with(&q)
                || entry.aliases.iter().any(|a| a.to_lowercase().starts_with(&q))
            {
                return Some((1, entry));
            }
            if name_l.contains(&q) || entry.aliases.iter().any(|a| a.to_lowercase().contains(&q)) {
                return Some((2, entry));
            }
            None
        })
        .collect();

    matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    matched.into_iter().map(|(_, e)| e).collect()
}

/// Filter fetched AI model IDs against `query` (exact match or empty query shows full list so users can switch easily).
pub fn filter_ai_models<'a>(models: &'a [String], query: &str) -> Vec<&'a str> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || models.iter().any(|m| m.eq_ignore_ascii_case(&q)) {
        return models.iter().map(String::as_str).collect();
    }
    let mut matched: Vec<(u8, &'a str)> = models
        .iter()
        .filter_map(|m| {
            let lower = m.to_ascii_lowercase();
            if lower.starts_with(&q) {
                Some((0, m.as_str()))
            } else if lower.contains(&q) {
                Some((1, m.as_str()))
            } else {
                None
            }
        })
        .collect();
    matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    matched.into_iter().map(|(_, m)| m).collect()
}

/// Render the 2-column Settings modal using default empty preview context.
pub fn render_settings_modal(
    ui: &mut Ui<'_>,
    state: &mut SettingsState,
    tokens: &UiTokens,
) -> Option<SettingsAction> {
    render_settings_modal_with_context(ui, state, tokens, SettingsViewContext::default())
}

/// Render the 2-column Settings modal with optional wallpaper preview thumbnail/error context.
pub fn render_settings_modal_with_context(
    ui: &mut Ui<'_>,
    state: &mut SettingsState,
    tokens: &UiTokens,
    ctx: SettingsViewContext<'_>,
) -> Option<SettingsAction> {
    if !state.open {
        return None;
    }

    if ui.take_key(Key::Escape) {
        if state.active_font_picker.is_some() {
            state.close_font_picker();
        } else if state.ai_model_dropdown_open {
            state.ai_model_dropdown_open = false;
        } else if state.editing_action.is_some() {
            state.editing_action = None;
            state.keybinding_error = None;
        } else {
            state.close();
            return Some(SettingsAction::Close);
        }
    }

    let (win_w, win_h) = ui.window_size();
    let modal_w = (win_w - 48.0).clamp(560.0, 780.0);
    let modal_h = (win_h - 48.0).clamp(400.0, 580.0);

    let mut action: Option<SettingsAction> = None;
    let mut dirty = false;

    // Receive native file dialog result for wallpaper picking.
    if let Some([path, ..]) = ui.file_dialog_result(WALLPAPER_DIALOG_KEY) {
        let chosen = path.to_string_lossy().into_owned();
        if !chosen.trim().is_empty() {
            state.draft.appearance.wallpaper.path = Some(chosen);
            dirty = true;
        }
    }

    let ((), clicked_outside) = modal_backdrop(ui, tokens, None, |ui| {
        modal_card(ui, modal_w, modal_h, tokens, |ui| {
            // Main 2-column body
            let body_h = (modal_h - 48.0).max(280.0);
            ui.row().w_fill().h(body_h).children(|ui| {
                // Left navigation rail (compact, title ONLY)
                ui.column()
                    .w(164)
                    .h_fill()
                    .bg(tokens.chrome_bg)
                    .p(10)
                    .gap(4)
                    .children(|ui| {
                        ui.row().w_fill().px(8).pt(4).pb(10).children(|ui| {
                            ui.text("设置")
                                .text_size(15)
                                .font_semibold()
                                .text_color(tokens.fg_primary);
                        });

                        for &tab in SettingsTab::ALL {
                            let active = state.active_tab == tab;
                            let bg = if active {
                                tokens.active_bg
                            } else {
                                tokens.chrome_bg.alpha(0.0)
                            };
                            let fg = if active {
                                tokens.accent
                            } else {
                                tokens.fg_secondary
                            };
                            let (_, resp) = ui.key(tab, |ui| {
                                ui.row()
                                    .w_fill()
                                    .px(10)
                                    .py(7)
                                    .gap(8)
                                    .items_center()
                                    .rounded(tokens.radius_md)
                                    .bg(bg)
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .children_with_response(|ui| {
                                        ui.icon(tab.icon()).size(15).text_color(fg);
                                        ui.text(tab.label())
                                            .text_size(13)
                                            .text_color(if active {
                                                tokens.fg_primary
                                            } else {
                                                tokens.fg_secondary
                                            })
                                            .when(active, |t| t.font_medium());
                                    })
                            });
                            if resp.clicked() && state.active_tab != tab {
                                state.active_tab = tab;
                                state.close_font_picker();
                                state.ai_model_dropdown_open = false;
                                state.editing_action = None;
                                state.keybinding_error = None;
                            }
                        }
                    });

                vertical_hairline(ui, tokens);

                // Right scrollable content pane
                ui.scroll()
                    .w(Sizing::FILL)
                    .h_fill()
                    .scrollbar_gutter()
                    .p(18)
                    .gap(10)
                    .children(|ui| match state.active_tab {
                        SettingsTab::Appearance => {
                            if render_appearance_tab(ui, state, ctx, tokens) {
                                dirty = true;
                            }
                        }
                        SettingsTab::Terminal => {
                            if render_terminal_tab(ui, state, tokens) {
                                dirty = true;
                            }
                        }
                        SettingsTab::LogHighlight => {
                            if render_log_highlight_tab(ui, &mut state.draft, tokens) {
                                dirty = true;
                            }
                        }
                        SettingsTab::Shell => {
                            if render_shell_tab(ui, state, tokens) {
                                dirty = true;
                            }
                        }
                        SettingsTab::Keybindings => {
                            if render_keybindings_tab(ui, state, tokens) {
                                dirty = true;
                            }
                        }
                        SettingsTab::Ai => {
                            if render_ai_tab(ui, state, tokens) {
                                dirty = true;
                            }
                        }
                        SettingsTab::Desktop => {
                            if render_desktop_tab(ui, state, tokens) {
                                dirty = true;
                            }
                        }
                    });
            });

            hairline_divider(ui, tokens);

            // Compact footer bar
            ui.row()
                .w_fill()
                .h(47)
                .px(14)
                .gap(8)
                .items_center()
                .bg(tokens.chrome_bg)
                .children(|ui| {
                    if ui
                        .button("打开 TOML")
                        .icon(IconName::FileConfig)
                        .outline()
                        .small()
                        .clicked()
                    {
                        action = Some(SettingsAction::OpenConfigFile);
                    }
                    if ui
                        .button("重载")
                        .icon(IconName::Refresh)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        action = Some(SettingsAction::ReloadConfig);
                    }
                    ui.spacer();
                    if ui
                        .button("关闭")
                        .icon(IconName::Close)
                        .primary()
                        .small()
                        .clicked()
                    {
                        state.close();
                        action = Some(SettingsAction::Close);
                    }
                });
        })
    });

    if clicked_outside && action.is_none() {
        state.close();
        return Some(SettingsAction::Close);
    }

    if dirty {
        state.draft.sanitize();
        if action.is_none() {
            action = Some(SettingsAction::Save(state.draft.clone()));
        }
    }

    action
}

fn render_appearance_tab(
    ui: &mut Ui<'_>,
    state: &mut SettingsState,
    ctx: SettingsViewContext<'_>,
    tokens: &UiTokens,
) -> bool {
    let mut changed = false;

    section_title(ui, "主题", tokens);
    let themes = builtin_themes();
    ui.grid_cols(3).w_fill().gap(8).children(|ui| {
        for theme in &themes {
            let selected = state
                .draft
                .appearance
                .theme_id
                .eq_ignore_ascii_case(&theme.id);
            let resp = ui.key(&theme.id, |ui| {
                render_theme_swatch_card(ui, theme, selected, tokens)
            });
            if resp.clicked() && !selected {
                state.draft.appearance.theme_id = theme.id.clone();
                changed = true;
            }
        }
    });

    hairline_divider(ui, tokens);
    section_title(ui, "窗口", tokens);

    let backdrop_opts: Vec<(BackdropMode, &str)> = BackdropMode::ALL
        .iter()
        .map(|&m| (m, m.label()))
        .collect();
    if setting_row(ui, "背景材质", tokens, |ui| {
        choice_chips(
            ui,
            &backdrop_opts,
            &mut state.draft.appearance.backdrop,
            tokens,
        )
    }) {
        changed = true;
    }

    let opacity_pct = format!(
        "{}%",
        (state.draft.appearance.window_opacity * 100.0).round() as u32
    );
    if slider_row(
        ui,
        "不透明度",
        &mut state.draft.appearance.window_opacity,
        0.70..=1.0,
        0.01,
        &opacity_pct,
        tokens,
    ) {
        changed = true;
    }

    let dim_pct = format!(
        "{}%",
        (state.draft.appearance.inactive_pane_dim * 100.0).round() as u32
    );
    if slider_row(
        ui,
        "非活动窗格变暗",
        &mut state.draft.appearance.inactive_pane_dim,
        0.0..=0.40,
        0.02,
        &dim_pct,
        tokens,
    ) {
        changed = true;
    }

    hairline_divider(ui, tokens);
    section_title(ui, "壁纸", tokens);
    if render_wallpaper_section(ui, &mut state.draft, ctx, tokens) {
        changed = true;
    }

    hairline_divider(ui, tokens);
    section_title(ui, "字体", tokens);

    for slot in [FontSlot::Terminal, FontSlot::Cjk, FontSlot::Ui] {
        if render_font_slot_row(ui, state, slot, tokens) {
            changed = true;
        }
    }

    let font_size_txt = format!("{:.1}", state.draft.appearance.font_size);
    if slider_row(
        ui,
        "字号",
        &mut state.draft.appearance.font_size,
        10.0..=24.0,
        0.5,
        &font_size_txt,
        tokens,
    ) {
        changed = true;
    }

    let lh_txt = format!("{:.2}", state.draft.appearance.line_height);
    if slider_row(
        ui,
        "行高",
        &mut state.draft.appearance.line_height,
        1.0..=1.8,
        0.02,
        &lh_txt,
        tokens,
    ) {
        changed = true;
    }

    changed
}

fn open_wallpaper_dialog(ui: &mut Ui<'_>) {
    ui.show_file_dialog(
        WALLPAPER_DIALOG_KEY,
        FileDialog::open_file()
            .title("选择壁纸")
            .filter("图片", &["png", "jpg", "jpeg", "webp"]),
    );
}

fn render_wallpaper_section(
    ui: &mut Ui<'_>,
    draft: &mut AppConfig,
    ctx: SettingsViewContext<'_>,
    tokens: &UiTokens,
) -> bool {
    let mut changed = false;
    let wp = &mut draft.appearance.wallpaper;
    let active_path = wp
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(path_str) = active_path {
        let file_name = Path::new(&path_str)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&path_str)
            .to_string();

        let mut clear_now = false;

        ui.row()
            .w_fill()
            .p(8)
            .gap(12)
            .items_center()
            .rounded(tokens.radius_md)
            .bg(tokens.panel_bg)
            .border(1, tokens.border)
            .children(|ui| {
                // Rounded 120×68 thumbnail preview
                ui.row()
                    .w(120)
                    .h(68)
                    .items_center()
                    .justify_center()
                    .rounded(tokens.radius_md)
                    .bg(tokens.surface_bg)
                    .border(1, tokens.border)
                    .overflow_hidden()
                    .children(|ui| {
                        if let Some(thumb) = ctx.wallpaper_thumb {
                            ui.image(thumb).size(120, 68);
                        } else {
                            ui.icon(IconName::Palette)
                                .size(20)
                                .text_color(tokens.fg_muted);
                        }
                    });

                ui.column().w_fill().gap(6).children(|ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        ui.text(&file_name)
                            .text_size(12.5)
                            .font_medium()
                            .text_color(tokens.fg_primary)
                            .truncate();
                        if let Some(err) = ctx.wallpaper_error
                            && !err.trim().is_empty()
                        {
                            ui.row()
                                .px(6)
                                .py(1)
                                .rounded(tokens.radius_sm)
                                .bg(tokens.error.alpha(0.14))
                                .children(|ui| {
                                    ui.text(err).text_size(11).text_color(tokens.error);
                                });
                        }
                    });

                    ui.row().gap(6).items_center().children(|ui| {
                        if ui
                            .button("更换")
                            .icon(IconName::FolderOpen)
                            .outline()
                            .small()
                            .clicked()
                        {
                            open_wallpaper_dialog(ui);
                        }
                        if ui
                            .button("清除")
                            .icon(IconName::Trash)
                            .ghost()
                            .small()
                            .clicked()
                        {
                            clear_now = true;
                        }
                    });
                });
            });

        if clear_now {
            wp.path = None;
            return true;
        }

        let scope_opts: Vec<(WallpaperScope, &str)> = WallpaperScope::ALL
            .iter()
            .map(|&s| (s, s.label()))
            .collect();
        if setting_row(ui, "显示范围", tokens, |ui| {
            choice_chips(ui, &scope_opts, &mut wp.scope, tokens)
        }) {
            changed = true;
        }

        let fit_opts: Vec<(WallpaperFit, &str)> = WallpaperFit::ALL
            .iter()
            .map(|&f| (f, f.label()))
            .collect();
        if setting_row(ui, "填充方式", tokens, |ui| {
            choice_chips(ui, &fit_opts, &mut wp.fit, tokens)
        }) {
            changed = true;
        }

        let wp_opacity_txt = format!("{}%", (wp.opacity * 100.0).round() as u32);
        if slider_row(
            ui,
            "可见度",
            &mut wp.opacity,
            0.05..=1.0,
            0.01,
            &wp_opacity_txt,
            tokens,
        ) {
            changed = true;
        }

        let wp_blur_txt = format!("{:.1}", wp.blur);
        if slider_row(
            ui,
            "模糊度",
            &mut wp.blur,
            0.0..=24.0,
            0.5,
            &wp_blur_txt,
            tokens,
        ) {
            changed = true;
        }
    } else {
        setting_row(ui, "背景图片", tokens, |ui| {
            if ui
                .button("选择图片")
                .icon(IconName::FolderOpen)
                .outline()
                .small()
                .clicked()
            {
                open_wallpaper_dialog(ui);
            }
        });
    }

    changed
}

fn slot_font_value(draft: &AppConfig, slot: FontSlot) -> &str {
    match slot {
        FontSlot::Terminal => &draft.appearance.font_family,
        FontSlot::Cjk => &draft.appearance.cjk_font_family,
        FontSlot::Ui => &draft.appearance.ui_font_family,
    }
}

fn set_slot_font_value(draft: &mut AppConfig, slot: FontSlot, family: String) {
    match slot {
        FontSlot::Terminal => draft.appearance.font_family = family,
        FontSlot::Cjk => draft.appearance.cjk_font_family = family,
        FontSlot::Ui => draft.appearance.ui_font_family = family,
    }
}

fn render_font_slot_row(
    ui: &mut Ui<'_>,
    state: &mut SettingsState,
    slot: FontSlot,
    tokens: &UiTokens,
) -> bool {
    let mut changed = false;
    let is_open = state.active_font_picker == Some(slot);
    let current = slot_font_value(&state.draft, slot).to_string();
    let display_name = if current.trim().is_empty() {
        "默认".to_string()
    } else {
        current.clone()
    };

    ui.key(slot, |ui| {
        let chevron = if is_open {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        let clicked = setting_row(ui, slot.label(), tokens, |ui| {
            ui.button(&display_name)
                .icon(IconName::Font)
                .icon_end(chevron)
                .outline()
                .small()
                .aria_label(slot.label())
                .clicked()
        });
        if clicked {
            state.toggle_font_picker(slot);
        }

        if state.active_font_picker == Some(slot) {
            state.ensure_fonts_loaded();
            let mut picked_font: Option<String> = None;

            let (_, picker_resp) = ui
                .column()
                .w_fill()
                .mb(6)
                .p(8)
                .gap(6)
                .rounded(tokens.radius_md)
                .bg(tokens.panel_bg)
                .border(1, tokens.border_focus.alpha(0.65))
                .children_with_response(|ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        ui.text_input(&mut state.font_search)
                            .placeholder("搜索系统字体")
                            .icon(IconName::Search)
                            .small()
                            .w_fill()
                            .clearable()
                            .aria_label("搜索系统字体");

                        if pill_button(
                            ui,
                            "仅等宽",
                            Some(IconName::Filter),
                            state.mono_only,
                            tokens,
                        )
                        .clicked()
                        {
                            state.mono_only = !state.mono_only;
                        }

                        if icon_button(ui, IconName::Refresh, "刷新字体", false, tokens).clicked() {
                            state.refresh_fonts();
                        }
                    });

                    let filtered =
                        filter_system_fonts(&state.system_fonts, &state.font_search, state.mono_only);

                    ui.scroll()
                        .w_fill()
                        .max_h(190)
                        .scrollbar_gutter()
                        .gap(2)
                        .children(|ui| {
                            if filtered.is_empty() {
                                empty_state(ui, IconName::Font, "无匹配字体", None, tokens);
                                return;
                            }

                            for font in filtered {
                                let selected = current.eq_ignore_ascii_case(&font.name);
                                let row_bg = if selected {
                                    tokens.active_bg
                                } else {
                                    tokens.panel_bg.alpha(0.0)
                                };
                                let cjk_alias = font
                                    .aliases
                                    .iter()
                                    .find(|a| !a.is_ascii() && !a.eq_ignore_ascii_case(&font.name))
                                    .map(String::as_str);
                                let (_, row_resp) = ui.key((slot, &font.name), |ui| {
                                    ui.row()
                                        .w_fill()
                                        .h(28)
                                        .px(8)
                                        .gap(8)
                                        .items_center()
                                        .rounded(tokens.radius_sm)
                                        .bg(row_bg)
                                        .hover(|s| s.bg(tokens.hover_bg))
                                        .children_with_response(|ui| {
                                            ui.text(&font.name)
                                                .text_size(12.5)
                                                .text_color(tokens.fg_primary)
                                                .when(selected, |t| t.font_medium())
                                                .truncate();
                                            if let Some(alias) = cjk_alias {
                                                ui.text(alias)
                                                    .text_size(11)
                                                    .text_color(tokens.fg_muted)
                                                    .truncate();
                                            }
                                            ui.spacer();
                                            if font.monospaced {
                                                ui.row()
                                                    .px(5)
                                                    .py(1)
                                                    .rounded(tokens.radius_sm)
                                                    .bg(tokens.surface_bg)
                                                    .children(|ui| {
                                                        ui.text("等宽")
                                                            .text_size(10.5)
                                                            .text_color(tokens.fg_muted);
                                                    });
                                            }
                                            if selected {
                                                ui.icon(IconName::Check)
                                                    .size(13)
                                                    .text_color(tokens.accent);
                                            }
                                        })
                                });
                                if row_resp.clicked() {
                                    picked_font = Some(font.name.clone());
                                }
                            }
                        });
                });

            if state.just_opened_font_picker {
                ui.scroll_into_view(&picker_resp);
                state.just_opened_font_picker = false;
            }

            if let Some(family) = picked_font {
                if !current.eq_ignore_ascii_case(&family) {
                    set_slot_font_value(&mut state.draft, slot, family);
                    changed = true;
                }
                state.close_font_picker();
            }
        }
    });

    changed
}

fn render_theme_swatch_card(
    ui: &mut Ui<'_>,
    theme: &ThemePalette,
    selected: bool,
    tokens: &UiTokens,
) -> cpui::Response {
    let border_color = if selected {
        tokens.accent
    } else {
        tokens.border
    };
    let chrome = rgba_to_cpui(theme.chrome_bg);
    let bg = rgb_to_cpui(theme.terminal_bg);
    let fg = rgb_to_cpui(theme.terminal_fg);
    let accent = rgba_to_cpui(theme.accent);
    let success = rgba_to_cpui(theme.success);
    let error = rgba_to_cpui(theme.error);

    let (_, resp) = ui
        .column()
        .w_fill()
        .p(6)
        .gap(6)
        .rounded(tokens.radius_md)
        .bg(if selected {
            tokens.accent_soft
        } else {
            tokens.panel_bg
        })
        .border(if selected { 1.5 } else { 1.0 }, border_color)
        .hover(|s| s.bg(tokens.hover_bg))
        .children_with_response(|ui| {
            // Miniature terminal preview swatch (pointer_events_none so clicks pass to card!)
            ui.canvas(Sizing::FILL, 36)
                .pointer_events_none()
                .paint(move |p| {
                let (w, h) = p.size();
                p.rounded(Rect::new(0.0, 0.0, w, h), 4.0, bg);
                p.rect(Rect::new(0.0, 0.0, w, 9.0), chrome);
                p.rounded(Rect::new(6.0, 3.0, 4.0, 3.0), 1.5, error);
                p.rounded(Rect::new(13.0, 3.0, 4.0, 3.0), 1.5, success);
                p.rounded(Rect::new(20.0, 3.0, 4.0, 3.0), 1.5, accent);
                p.rounded(Rect::new(8.0, 15.0, (w * 0.48).max(16.0), 4.0), 2.0, accent);
                p.rounded(
                    Rect::new(8.0, 24.0, (w * 0.66).max(20.0), 4.0),
                    2.0,
                    fg.alpha(0.70),
                );
            });

            ui.row().w_fill().items_center().gap(4).children(|ui| {
                ui.text(&theme.name)
                    .text_size(12)
                    .text_color(tokens.fg_primary)
                    .when(selected, |t| t.font_medium())
                    .truncate();
                ui.spacer();
                if selected {
                    ui.icon(IconName::Check).size(13).text_color(tokens.accent);
                }
            });
        });

    resp
}

fn render_terminal_tab(ui: &mut Ui<'_>, state: &mut SettingsState, tokens: &UiTokens) -> bool {
    let mut changed = false;

    section_title(ui, "光标与缓冲", tokens);

    let cursor_opts: Vec<(CursorStyle, &str)> = CursorStyle::ALL
        .iter()
        .map(|&s| (s, s.label()))
        .collect();
    if setting_row(ui, "光标样式", tokens, |ui| {
        choice_chips(ui, &cursor_opts, &mut state.draft.terminal.cursor_style, tokens)
    }) {
        changed = true;
    }

    if toggle_row(
        ui,
        "光标闪烁",
        &mut state.draft.terminal.cursor_blink,
        tokens,
    ) {
        changed = true;
    }

    let sb_resp = setting_row(ui, "历史缓冲行数", tokens, |ui| {
        ui.text_input(&mut state.scrollback_input)
            .w(112)
            .small()
            .mono()
            .aria_label("历史缓冲行数")
            .response()
    });
    if (sb_resp.changed() || sb_resp.submitted() || sb_resp.lost_focus())
        && let Ok(lines) = state.scrollback_input.trim().parse::<usize>()
        && lines != state.draft.terminal.scrollback_lines
    {
        state.draft.terminal.scrollback_lines = lines;
        changed = true;
    }

    hairline_divider(ui, tokens);
    section_title(ui, "命令行提示符", tokens);

    let prompt_opts: Vec<(PromptStyle, &str)> = PromptStyle::ALL
        .iter()
        .map(|&s| (s, s.label()))
        .collect();
    if setting_row(ui, "提示符样式", tokens, |ui| {
        choice_chips(
            ui,
            &prompt_opts,
            &mut state.draft.terminal.prompt.style,
            tokens,
        )
    }) {
        changed = true;
    }

    if state.draft.terminal.prompt.style != PromptStyle::Off {
        const PROMPT_PREFIX_PRESETS: &[(&str, &str, Option<IconName>)] = &[
            ("无", "", None),
            ("文件夹", "\u{F07C}", Some(IconName::Folder)),
            ("✦", "✦", None),
            ("◆", "◆", None),
            ("λ", "λ", None),
            ("◈", "◈", None),
            ("★", "★", None),
        ];

        ui.column().w_fill().gap(4).children(|ui| {
            let is_vector_folder = matches!(
                state.draft.terminal.prompt.prefix.as_str(),
                "\u{F07C}" | "\u{F07B}"
            );
            let mut input_buf = if is_vector_folder {
                String::new()
            } else {
                state.draft.terminal.prompt.prefix.clone()
            };
            let placeholder = if is_vector_folder {
                "文件夹图标"
            } else {
                "自定义"
            };
            let prefix_resp = setting_row(ui, "路径前缀", tokens, |ui| {
                ui.text_input(&mut input_buf)
                    .w(136)
                    .small()
                    .placeholder(placeholder)
                    .max_length(PromptConfig::MAX_PREFIX_CHARS)
                    .aria_label("路径前缀")
                    .response()
            });
            if prefix_resp.changed() || (prefix_resp.submitted() && !is_vector_folder) {
                let sanitized = PromptConfig::sanitize_prefix(&input_buf);
                if sanitized != state.draft.terminal.prompt.prefix || prefix_resp.submitted() {
                    state.draft.terminal.prompt.prefix = sanitized;
                    changed = true;
                }
            }

            ui.row().w_fill().justify_end().pb(2).children(|ui| {
                ui.flow().gap(6).children(|ui| {
                    for (idx, &(label, value, icon)) in PROMPT_PREFIX_PRESETS.iter().enumerate() {
                        let active = state.draft.terminal.prompt.prefix == value;
                        let resp = ui.key(("prompt-prefix", idx, label), |ui| {
                            pill_button(ui, label, icon, active, tokens)
                        });
                        if resp.clicked() && !active {
                            state.draft.terminal.prompt.prefix = value.to_string();
                            changed = true;
                        }
                    }
                });
            });
        });

        if toggle_row(
            ui,
            "显示 Git 分支",
            &mut state.draft.terminal.prompt.show_git,
            tokens,
        ) {
            changed = true;
        }
        if toggle_row(
            ui,
            "显示执行耗时",
            &mut state.draft.terminal.prompt.show_duration,
            tokens,
        ) {
            changed = true;
        }
        if toggle_row(
            ui,
            "显示退出码",
            &mut state.draft.terminal.prompt.show_exit_code,
            tokens,
        ) {
            changed = true;
        }
        if toggle_row(
            ui,
            "Nerd Font 图标",
            &mut state.draft.terminal.prompt.nerd_icons,
            tokens,
        ) {
            changed = true;
        }
    }

    hairline_divider(ui, tokens);
    section_title(ui, "交互与集成", tokens);

    if toggle_row(
        ui,
        "选中即复制",
        &mut state.draft.terminal.copy_on_select,
        tokens,
    ) {
        changed = true;
    }
    if toggle_row(
        ui,
        "右键粘贴",
        &mut state.draft.terminal.right_click_paste,
        tokens,
    ) {
        changed = true;
    }
    if toggle_row(
        ui,
        "Shell 集成 (OSC 133)",
        &mut state.draft.terminal.shell_integration_default,
        tokens,
    ) {
        changed = true;
    }
    if toggle_row(
        ui,
        "日志语法高亮",
        &mut state.draft.terminal.log_highlight_enabled,
        tokens,
    ) {
        changed = true;
    }
    if toggle_row(
        ui,
        "恢复上次会话",
        &mut state.draft.terminal.restore_session,
        tokens,
    ) {
        changed = true;
    }
    if toggle_row(
        ui,
        "全屏 TUI 穿透单 Ctrl 快捷键",
        &mut state.draft.terminal.tui_passthrough_shortcuts,
        tokens,
    ) {
        changed = true;
    }
    if toggle_row(
        ui,
        "全屏 TUI 自动增强壁纸对比度",
        &mut state.draft.terminal.tui_enhance_contrast,
        tokens,
    ) {
        changed = true;
    }

    changed
}

fn render_log_highlight_tab(ui: &mut Ui<'_>, draft: &mut AppConfig, tokens: &UiTokens) -> bool {
    let mut changed = false;

    section_title(ui, "日志高亮", tokens);
    if toggle_row(
        ui,
        "启用日志高亮",
        &mut draft.terminal.log_highlight_enabled,
        tokens,
    ) {
        changed = true;
    }

    hairline_divider(ui, tokens);

    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .children(|ui| {
            section_title(ui, "规则", tokens);
            if ui
                .button("添加规则")
                .icon(IconName::Plus)
                .outline()
                .small()
                .clicked()
            {
                let idx = draft.log_highlights.len() + 1;
                draft.log_highlights.push(LogHighlightRule {
                    id: format!("custom-{}", Uuid::new_v4()),
                    name: format!("规则 {idx}"),
                    pattern: String::new(),
                    enabled: true,
                    fg: Some("#6EA8FE".into()),
                    bg: None,
                    bold: false,
                    whole_line: false,
                });
                changed = true;
            }
        });

    let mut remove_idx: Option<usize> = None;
    for (idx, rule) in draft.log_highlights.iter_mut().enumerate() {
        let valid = rule.is_valid();
        let preview_color = rule
            .fg
            .as_deref()
            .and_then(|hex| ColorRgba::from_hex(hex).ok())
            .map(rgba_to_cpui)
            .unwrap_or(tokens.fg_secondary);

        ui.key(&rule.id, |ui| {
            ui.column()
                .w_fill()
                .p(8)
                .gap(6)
                .rounded(tokens.radius_md)
                .bg(tokens.panel_bg)
                .border(1, if valid { tokens.border } else { tokens.error })
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if ui.switch(&mut rule.enabled, "").changed() {
                            changed = true;
                        }
                        status_dot(ui, preview_color, 8.0);
                        if ui
                            .text_input(&mut rule.name)
                            .placeholder("名称")
                            .w(110)
                            .small()
                            .changed()
                        {
                            changed = true;
                        }
                        let mut fg_str = rule.fg.clone().unwrap_or_default();
                        if ui
                            .text_input(&mut fg_str)
                            .placeholder("#RRGGBB")
                            .w(88)
                            .small()
                            .mono()
                            .changed()
                        {
                            rule.fg = if fg_str.trim().is_empty() {
                                None
                            } else {
                                Some(fg_str)
                            };
                            changed = true;
                        }
                        if ui.checkbox(&mut rule.bold, "加粗").changed() {
                            changed = true;
                        }
                        ui.spacer();
                        if !valid {
                            ui.row()
                                .px(6)
                                .py(2)
                                .rounded(tokens.radius_sm)
                                .bg(tokens.error.alpha(0.18))
                                .children(|ui| {
                                    ui.text("无效正则")
                                        .text_size(11)
                                        .text_color(tokens.error);
                                });
                        }
                        if ui
                            .button("")
                            .icon(IconName::Trash)
                            .icon_only()
                            .ghost()
                            .small()
                            .tooltip("删除规则")
                            .aria_label("删除规则")
                            .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                    });

                    if ui
                        .text_input(&mut rule.pattern)
                        .placeholder("正则表达式")
                        .w_fill()
                        .small()
                        .mono()
                        .changed()
                    {
                        changed = true;
                    }
                });
        });
    }

    if let Some(idx) = remove_idx {
        draft.log_highlights.remove(idx);
        changed = true;
    }

    changed
}

fn render_shell_tab(ui: &mut Ui<'_>, state: &mut SettingsState, tokens: &UiTokens) -> bool {
    let mut changed = false;

    section_title(ui, "Shell 配置", tokens);
    if state.draft.profiles.is_empty() {
        empty_state(ui, IconName::Terminal, "暂无配置", None, tokens);
        return false;
    }

    let mut select_id: Option<String> = None;
    let mut new_default_id: Option<String> = None;
    let current_default = state.draft.default_profile_id.clone();

    for profile in &mut state.draft.profiles {
        let is_default = current_default.as_deref() == Some(profile.id.as_str());
        let is_selected = state.selected_profile_id.as_deref() == Some(profile.id.as_str());

        ui.key(&profile.id, |ui| {
            ui.column()
                .w_fill()
                .p(10)
                .gap(8)
                .rounded(tokens.radius_md)
                .bg(tokens.panel_bg)
                .border(
                    1,
                    if is_selected {
                        tokens.border_focus
                    } else {
                        tokens.border
                    },
                )
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.icon(IconName::Terminal)
                            .size(15)
                            .text_color(if is_default {
                                tokens.accent
                            } else {
                                tokens.fg_muted
                            });
                        ui.text(&profile.name)
                            .text_size(13)
                            .font_medium()
                            .text_color(tokens.fg_primary);
                        ui.row()
                            .px(6)
                            .py(2)
                            .rounded(tokens.radius_sm)
                            .bg(tokens.chrome_bg)
                            .children(|ui| {
                                ui.text(profile.shell_kind.label())
                                    .text_size(11)
                                    .text_color(tokens.fg_muted);
                            });
                        ui.spacer();
                        if is_default {
                            ui.row()
                                .px(6)
                                .py(2)
                                .rounded(tokens.radius_sm)
                                .bg(tokens.accent_soft)
                                .children(|ui| {
                                    ui.text("默认")
                                        .text_size(11)
                                        .text_color(tokens.accent);
                                });
                        } else if ui
                            .button("设为默认")
                            .icon(IconName::Check)
                            .ghost()
                            .small()
                            .clicked()
                        {
                            new_default_id = Some(profile.id.clone());
                        }
                        if ui
                            .button(if is_selected { "收起" } else { "编辑" })
                            .icon(if is_selected {
                                IconName::ChevronUp
                            } else {
                                IconName::Edit
                            })
                            .outline()
                            .small()
                            .clicked()
                        {
                            select_id = if is_selected {
                                Some(String::new())
                            } else {
                                Some(profile.id.clone())
                            };
                        }
                    });

                    if is_selected {
                        hairline_divider(ui, tokens);
                        if profile.shell_kind.supports_shell_integration()
                            && toggle_row(
                                ui,
                                "Shell 集成",
                                &mut profile.shell_integration,
                                tokens,
                            )
                        {
                            changed = true;
                        }
                        let cwd_changed = setting_row(ui, "工作目录", tokens, |ui| {
                            ui.text_input(&mut state.profile_cwd_buf)
                                .placeholder("默认目录")
                                .w(240)
                                .small()
                                .mono()
                                .changed()
                        });
                        if cwd_changed {
                            let v = state.profile_cwd_buf.trim();
                            profile.working_dir = if v.is_empty() {
                                None
                            } else {
                                Some(v.to_string())
                            };
                            changed = true;
                        }
                        let args_changed = setting_row(ui, "启动参数", tokens, |ui| {
                            ui.text_input(&mut state.profile_args_buf)
                                .placeholder("空格分隔")
                                .w(240)
                                .small()
                                .mono()
                                .changed()
                        });
                        if args_changed {
                            profile.args = state
                                .profile_args_buf
                                .split_whitespace()
                                .map(ToString::to_string)
                                .collect();
                            changed = true;
                        }
                    }
                });
        });
    }

    if let Some(def_id) = new_default_id {
        state.draft.default_profile_id = Some(def_id);
        changed = true;
    }

    if let Some(sel) = select_id {
        state.selected_profile_id = if sel.is_empty() { None } else { Some(sel) };
        state.sync_selected_profile_buffers();
    }

    changed
}

fn render_keybindings_tab(ui: &mut Ui<'_>, state: &mut SettingsState, tokens: &UiTokens) -> bool {
    let mut changed = false;

    ui.row()
        .w_fill()
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut state.keybinding_filter)
                .icon(IconName::Search)
                .placeholder("搜索快捷键")
                .w_fill()
                .small();
            if ui
                .button("重置默认")
                .icon(IconName::Refresh)
                .outline()
                .small()
                .clicked()
            {
                state.draft.keybindings.clear();
                state.editing_action = None;
                state.keybinding_error = None;
                changed = true;
            }
        });

    let keymap = state.draft.keybinding_map();
    let needle = state.keybinding_filter.trim().to_ascii_lowercase();

    for (action, chord_opt) in keymap.entries() {
        let label = action.label();
        let badge = chord_opt.map(|c| c.to_string()).unwrap_or_default();
        if !needle.is_empty()
            && !label.to_ascii_lowercase().contains(&needle)
            && !badge.to_ascii_lowercase().contains(&needle)
        {
            continue;
        }

        let is_editing = state.editing_action == Some(action);
        ui.key(action, |ui| {
            ui.row()
                .w_fill()
                .min_h(34)
                .px(8)
                .py(5)
                .gap(8)
                .items_center()
                .rounded(tokens.radius_md)
                .hover(|s| s.bg(tokens.hover_bg))
                .children(|ui| {
                    ui.text(label)
                        .text_size(13)
                        .text_color(tokens.fg_primary);
                    ui.spacer();

                    if is_editing {
                        let input = ui
                            .text_input(&mut state.editing_keys_buf)
                            .placeholder("Ctrl+Shift+P")
                            .w(150)
                            .small()
                            .mono()
                            .autofocus()
                            .response();
                        if let Some(ref err) = state.keybinding_error {
                            ui.text(err).text_size(11).text_color(tokens.error);
                        }
                        let save_clicked = ui
                            .button("保存")
                            .icon(IconName::Check)
                            .primary()
                            .small()
                            .clicked();
                        if save_clicked || input.submitted() {
                            let raw = state.editing_keys_buf.trim().to_string();
                            if raw.is_empty() {
                                upsert_keybinding(&mut state.draft.keybindings, action, String::new(), false);
                                state.editing_action = None;
                                state.keybinding_error = None;
                                changed = true;
                            } else if let Ok(parsed) = KeyChord::parse(&raw) {
                                upsert_keybinding(
                                    &mut state.draft.keybindings,
                                    action,
                                    parsed.to_string(),
                                    true,
                                );
                                state.editing_action = None;
                                state.keybinding_error = None;
                                changed = true;
                            } else {
                                state.keybinding_error = Some("格式无效".into());
                            }
                        }
                        if ui
                            .button("取消")
                            .icon(IconName::Close)
                            .ghost()
                            .small()
                            .clicked()
                        {
                            state.editing_action = None;
                            state.keybinding_error = None;
                        }
                    } else {
                        if !badge.is_empty() {
                            keycap_badge(ui, &badge, tokens);
                        } else {
                            ui.text("未绑定")
                                .text_size(11.5)
                                .text_color(tokens.fg_muted);
                        }
                        if ui
                            .button("")
                            .icon(IconName::Edit)
                            .icon_only()
                            .ghost()
                            .small()
                            .tooltip("编辑快捷键")
                            .aria_label("编辑快捷键")
                            .clicked()
                        {
                            state.editing_action = Some(action);
                            state.editing_keys_buf = badge;
                            state.keybinding_error = None;
                        }
                    }
                });
        });
    }

    changed
}

fn upsert_keybinding(
    entries: &mut Vec<KeybindingEntry>,
    action: KeyAction,
    keys: String,
    enabled: bool,
) {
    if let Some(existing) = entries.iter_mut().find(|e| e.action == action) {
        existing.keys = keys;
        existing.enabled = enabled;
    } else {
        entries.push(KeybindingEntry {
            action,
            keys,
            enabled,
        });
    }
}

fn render_ai_tab(ui: &mut Ui<'_>, state: &mut SettingsState, tokens: &UiTokens) -> bool {
    let mut changed = false;

    section_title(ui, "AI 助手", tokens);

    let provider_opts: Vec<(AiProvider, &str)> =
        AiProvider::ALL.iter().map(|&p| (p, p.label())).collect();
    if setting_row(ui, "服务商", tokens, |ui| {
        choice_chips(ui, &provider_opts, &mut state.draft.ai.provider, tokens)
    }) {
        state.ai_test_result = None;
        state.ai_test_loading = false;
        state.ai_models_error = None;
        state.ai_models_loading = false;
        state.ai_models.clear();
        state.ai_model_dropdown_open = false;
        changed = true;
    }

    let placeholder_url = state.draft.ai.effective_base_url();
    if setting_row(ui, "接口地址", tokens, |ui| {
        ui.text_input(&mut state.draft.ai.base_url)
            .placeholder(&placeholder_url)
            .w(280)
            .small()
            .mono()
            .aria_label("接口地址")
            .changed()
    }) {
        state.ai_test_result = None;
        changed = true;
    }

    // Compact live resolved endpoint preview (no explanatory subtitle)
    ui.row()
        .w_fill()
        .pb(4)
        .justify_end()
        .children(|ui| match resolve_chat_endpoint(&state.draft.ai) {
            Ok(resolved) => {
                ui.text(format!("→ {resolved}"))
                    .mono()
                    .text_size(11)
                    .text_color(tokens.fg_muted)
                    .truncate();
            }
            Err(err) => {
                ui.text(err.ui_message())
                    .text_size(11)
                    .text_color(tokens.error)
                    .truncate();
            }
        });

    if setting_row(ui, "API Key", tokens, |ui| {
        ui.row().gap(6).items_center().children(|ui| {
            let mut input = ui
                .text_input(&mut state.draft.ai.api_key)
                .placeholder("sk-...")
                .w(246)
                .small()
                .mono()
                .aria_label("API Key");
            if !state.show_api_key {
                input = input.password();
            }
            let key_changed = input.changed();
            let eye_label = if state.show_api_key {
                "隐藏密钥"
            } else {
                "显示密钥"
            };
            if ui
                .button("")
                .icon(if state.show_api_key {
                    IconName::EyeOff
                } else {
                    IconName::Eye
                })
                .icon_only()
                .ghost()
                .small()
                .tooltip(eye_label)
                .aria_label(eye_label)
                .clicked()
            {
                state.show_api_key = !state.show_api_key;
            }
            key_changed
        })
    }) {
        state.ai_test_result = None;
        changed = true;
    }

    let model_placeholder = match state.draft.ai.provider {
        AiProvider::OpenAiCompatible => "gpt-4o-mini",
        AiProvider::AnthropicCompatible => "claude-sonnet-4-20250514",
        AiProvider::Ollama => "qwen2.5-coder",
    };
    let has_models = !state.ai_models.is_empty();
    let mut fetch_clicked = false;
    let mut toggle_dropdown = false;

    if setting_row(ui, "模型", tokens, |ui| {
        ui.row().gap(4).items_center().children(|ui| {
            let input_w = if has_models { 164 } else { 194 };
            let model_changed = ui
                .text_input(&mut state.draft.ai.model)
                .placeholder(model_placeholder)
                .w(input_w)
                .small()
                .mono()
                .aria_label("模型")
                .changed();

            if has_models {
                let chev = if state.ai_model_dropdown_open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                };
                if icon_button(ui, chev, "选择模型", state.ai_model_dropdown_open, tokens)
                    .clicked()
                {
                    toggle_dropdown = true;
                }
            }

            if ui
                .button("获取模型")
                .icon(IconName::Refresh)
                .outline()
                .small()
                .loading(state.ai_models_loading)
                .disabled(state.ai_models_loading)
                .clicked()
            {
                fetch_clicked = true;
            }

            model_changed
        })
    }) {
        if has_models {
            state.ai_model_dropdown_open = true;
        }
        state.ai_test_result = None;
        changed = true;
    }

    if toggle_dropdown {
        state.ai_model_dropdown_open = !state.ai_model_dropdown_open;
    }
    if fetch_clicked {
        state.ai_models_loading = true;
        state.ai_models_error = None;
        state.pending_ai_cmd = Some(SettingsAiCommand::FetchModels(state.draft.ai.clone()));
    }

    if let Some(ref err) = state.ai_models_error
        && !err.trim().is_empty()
    {
        ui.row().w_fill().justify_end().children(|ui| {
            ui.text(err)
                .text_size(11)
                .text_color(tokens.error)
                .truncate();
        });
    }

    if state.ai_model_dropdown_open && has_models {
        let filtered = filter_ai_models(&state.ai_models, &state.draft.ai.model);
        let mut picked_model: Option<String> = None;

        ui.column()
            .w_fill()
            .mb(4)
            .p(6)
            .gap(2)
            .rounded(tokens.radius_md)
            .bg(tokens.panel_bg)
            .border(1, tokens.border_focus.alpha(0.65))
            .children(|ui| {
                ui.scroll()
                    .w_fill()
                    .max_h(164)
                    .scrollbar_gutter()
                    .gap(2)
                    .children(|ui| {
                        if filtered.is_empty() {
                            empty_state(ui, IconName::Search, "无匹配模型", None, tokens);
                            return;
                        }
                        for model_id in filtered {
                            let selected = state.draft.ai.model.eq_ignore_ascii_case(model_id);
                            let row_bg = if selected {
                                tokens.active_bg
                            } else {
                                tokens.panel_bg.alpha(0.0)
                            };
                            let (_, row_resp) = ui.key(model_id, |ui| {
                                ui.row()
                                    .w_fill()
                                    .h(26)
                                    .px(8)
                                    .gap(8)
                                    .items_center()
                                    .rounded(tokens.radius_sm)
                                    .bg(row_bg)
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .children_with_response(|ui| {
                                        ui.text(model_id)
                                            .mono()
                                            .text_size(12)
                                            .text_color(tokens.fg_primary)
                                            .when(selected, |t| t.font_medium())
                                            .truncate();
                                        ui.spacer();
                                        if selected {
                                            ui.icon(IconName::Check)
                                                .size(12)
                                                .text_color(tokens.accent);
                                        }
                                    })
                            });
                            if row_resp.clicked() {
                                picked_model = Some(model_id.to_string());
                            }
                        }
                    });
            });

        if let Some(model_id) = picked_model {
            if state.draft.ai.model != model_id {
                state.draft.ai.model = model_id;
                state.ai_test_result = None;
                changed = true;
            }
            state.ai_model_dropdown_open = false;
        }
    }

    if setting_row(ui, "温度", tokens, |ui| {
        ui.switch(&mut state.draft.ai.auto_temperature, "自动")
            .aria_label("自动温度")
            .changed()
    }) {
        changed = true;
    }

    if !state.draft.ai.auto_temperature {
        let temp_txt = format!("{:.2}", state.draft.ai.temperature);
        if slider_row(
            ui,
            "采样温度",
            &mut state.draft.ai.temperature,
            0.0..=2.0,
            0.05,
            &temp_txt,
            tokens,
        ) {
            changed = true;
        }
    }

    if toggle_row(
        ui,
        "附带终端上下文",
        &mut state.draft.ai.include_terminal_context,
        tokens,
    ) {
        changed = true;
    }

    hairline_divider(ui, tokens);

    ui.row()
        .w_fill()
        .pt(4)
        .gap(10)
        .items_center()
        .justify_between()
        .children(|ui| {
            if ui
                .button("测试连接")
                .icon(IconName::Plug)
                .outline()
                .small()
                .loading(state.ai_test_loading)
                .disabled(state.ai_test_loading)
                .clicked()
            {
                state.ai_test_loading = true;
                state.ai_test_result = None;
                state.pending_ai_cmd =
                    Some(SettingsAiCommand::TestConnection(state.draft.ai.clone()));
            }

            if let Some(ref res) = state.ai_test_result {
                let (fg, bg, icon) = if res.ok {
                    (tokens.success, tokens.success.alpha(0.14), IconName::Check)
                } else {
                    (tokens.error, tokens.error.alpha(0.14), IconName::Error)
                };
                ui.row()
                    .max_w(340)
                    .px(8)
                    .py(4)
                    .gap(5)
                    .items_center()
                    .rounded(tokens.radius_sm)
                    .bg(bg)
                    .border(1, fg.alpha(0.35))
                    .children(|ui| {
                        ui.icon(icon).size(12).text_color(fg);
                        ui.text(&res.message)
                            .text_size(11.5)
                            .text_color(fg)
                            .truncate();
                    });
            }
        });

    changed
}

fn render_desktop_tab(ui: &mut Ui<'_>, state: &mut SettingsState, tokens: &UiTokens) -> bool {
    let mut changed = false;

    section_title(ui, "全局唤出与托盘", tokens);

    if toggle_row(
        ui,
        "启用全局唤出",
        &mut state.draft.window.quake_enabled,
        tokens,
    ) {
        changed = true;
    }

    let quake_valid = lovely_win::parse_quake_hotkey(&state.draft.window.quake_hotkey).is_ok();
    if setting_row(ui, "唤出快捷键", tokens, |ui| {
        ui.row().gap(6).items_center().children(|ui| {
            if !quake_valid {
                ui.text("格式无效").text_size(11).text_color(tokens.error);
            }
            ui.text_input(&mut state.draft.window.quake_hotkey)
                .placeholder("Ctrl+`")
                .w(156)
                .small()
                .mono()
                .changed()
        })
    }) {
        changed = true;
    }

    if toggle_row(
        ui,
        "关闭时最小化到托盘",
        &mut state.draft.window.minimize_to_tray,
        tokens,
    ) {
        changed = true;
    }

    hairline_divider(ui, tokens);
    section_title(ui, "桌面通知", tokens);

    if toggle_row(
        ui,
        "长命令完成通知",
        &mut state.draft.notifications.enabled,
        tokens,
    ) {
        changed = true;
    }

    if toggle_row(
        ui,
        "仅后台未聚焦时通知",
        &mut state.draft.notifications.only_when_unfocused,
        tokens,
    ) {
        changed = true;
    }

    let thr_resp = setting_row(ui, "耗时阈值 (秒)", tokens, |ui| {
        ui.text_input(&mut state.notify_threshold_input)
            .w(96)
            .small()
            .mono()
            .aria_label("耗时阈值")
            .response()
    });
    if (thr_resp.changed() || thr_resp.submitted() || thr_resp.lost_focus())
        && let Ok(secs) = state.notify_threshold_input.trim().parse::<u64>()
        && secs != state.draft.notifications.long_command_threshold_secs
    {
        state.draft.notifications.long_command_threshold_secs = secs;
        changed = true;
    }

    hairline_divider(ui, tokens);
    section_title(ui, "更新", tokens);

    if toggle_row(
        ui,
        "启动时自动检查更新",
        &mut state.draft.window.check_updates_on_startup,
        tokens,
    ) {
        changed = true;
    }

    let ver_label = format!(
        "v{}",
        lovely_win::CURRENT_VERSION.trim_start_matches(['v', 'V'])
    );
    setting_row(ui, "当前版本", tokens, |ui| {
        ui.row().gap(10).items_center().children(|ui| {
            ui.text(&ver_label)
                .mono()
                .text_size(12.5)
                .text_color(tokens.fg_secondary);
            if ui
                .button("检查更新")
                .icon(IconName::Refresh)
                .outline()
                .small()
                .clicked()
            {
                state.check_updates_requested = true;
            }
        });
    });

    hairline_divider(ui, tokens);
    section_title(ui, "默认终端", tokens);

    let dt_busy = state.default_terminal.busy;
    let dt_registered = state.default_terminal.sparse_package_registered;
    let dt_default = state.default_terminal.is_active_default;
    let dt_ctx_menu = state.default_terminal.context_menu_registered;
    let dt_feedback = state.default_terminal.feedback.clone();
    let dt_feedback_err = state.default_terminal.feedback_is_error;

    setting_row(ui, "系统列表", tokens, |ui| {
        ui.row().gap(6).items_center().children(|ui| {
            ui.text(if dt_registered { "已注册" } else { "未注册" })
                .text_size(12)
                .text_color(if dt_registered {
                    tokens.success
                } else {
                    tokens.fg_muted
                });
            if dt_registered {
                if ui
                    .button("注销")
                    .icon(IconName::Trash)
                    .outline()
                    .small()
                    .disabled(dt_busy)
                    .clicked()
                    && !dt_busy
                {
                    state.pending_default_terminal_action =
                        Some(DefaultTerminalAction::UnregisterSparsePackage);
                }
            } else if ui
                .button("注册到列表")
                .icon(IconName::Plus)
                .outline()
                .small()
                .disabled(dt_busy)
                .clicked()
                && !dt_busy
            {
                state.pending_default_terminal_action =
                    Some(DefaultTerminalAction::RegisterSparsePackage);
            }
            if ui
                .button("系统设置")
                .icon(IconName::ExternalLink)
                .ghost()
                .small()
                .disabled(dt_busy)
                .clicked()
                && !dt_busy
            {
                state.pending_default_terminal_action =
                    Some(DefaultTerminalAction::OpenWindowsSettings);
            }
            if ui
                .button("执行别名")
                .icon(IconName::ExternalLink)
                .ghost()
                .small()
                .disabled(dt_busy)
                .clicked()
                && !dt_busy
            {
                state.pending_default_terminal_action =
                    Some(DefaultTerminalAction::OpenExecutionAliasesSettings);
            }
        });
    });

    setting_row(ui, "默认接管", tokens, |ui| {
        ui.row().gap(8).items_center().children(|ui| {
            ui.text(if dt_default { "已接管" } else { "系统默认" })
                .text_size(12)
                .text_color(if dt_default {
                    tokens.success
                } else {
                    tokens.fg_muted
                });
            if dt_default {
                if ui
                    .button("恢复默认")
                    .icon(IconName::Refresh)
                    .outline()
                    .small()
                    .disabled(dt_busy)
                    .clicked()
                    && !dt_busy
                {
                    state.pending_default_terminal_action =
                        Some(DefaultTerminalAction::RestoreDefault);
                }
            } else if ui
                .button("设为默认")
                .icon(IconName::Terminal)
                .primary()
                .small()
                .disabled(dt_busy)
                .clicked()
                && !dt_busy
            {
                state.pending_default_terminal_action =
                    Some(DefaultTerminalAction::SetAsDefault);
            }
        });
    });

    setting_row(ui, "右键菜单", tokens, |ui| {
        ui.row().gap(8).items_center().children(|ui| {
            ui.text(if dt_ctx_menu { "已添加" } else { "未添加" })
                .text_size(12)
                .text_color(if dt_ctx_menu {
                    tokens.success
                } else {
                    tokens.fg_muted
                });
            if dt_ctx_menu {
                if ui
                    .button("移除")
                    .icon(IconName::Trash)
                    .outline()
                    .small()
                    .disabled(dt_busy)
                    .clicked()
                    && !dt_busy
                {
                    state.pending_default_terminal_action =
                        Some(DefaultTerminalAction::UnregisterContextMenu);
                }
            } else if ui
                .button("添加到右键")
                .icon(IconName::Plus)
                .outline()
                .small()
                .disabled(dt_busy)
                .clicked()
                && !dt_busy
            {
                state.pending_default_terminal_action =
                    Some(DefaultTerminalAction::RegisterContextMenu);
            }
        });
    });

    if let Some(ref msg) = dt_feedback
        && !msg.trim().is_empty()
    {
        let (fg, bg, icon) = if dt_feedback_err {
            (tokens.error, tokens.error.alpha(0.12), IconName::Error)
        } else {
            (tokens.success, tokens.success.alpha(0.12), IconName::Check)
        };
        ui.row()
            .w_fill()
            .px(8)
            .py(5)
            .gap(6)
            .items_center()
            .rounded(tokens.radius_sm)
            .bg(bg)
            .border(1, fg.alpha(0.32))
            .children(|ui| {
                ui.icon(icon).size(12).text_color(fg);
                ui.text(msg.trim())
                    .text_size(11.5)
                    .text_color(fg)
                    .truncate();
            });
    }

    changed
}
