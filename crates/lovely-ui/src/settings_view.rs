//! Live 2-column Settings modal (`Ctrl+,`) with two-way TOML hot-reload synchronization.

use cpui::{IconName, Key, Rect, Sizing, Ui};
use lovely_config::{
    AiProvider, AppConfig, BackdropMode, ColorRgba, CursorStyle, KeyAction, KeyChord,
    KeybindingEntry, LogHighlightRule, ThemePalette, builtin_themes,
};
use uuid::Uuid;

use crate::theme_bridge::{BUILTIN_MONO_FAMILIES, UiTokens, rgb_to_cpui, rgba_to_cpui};
use crate::widgets::{
    choice_chips, empty_state, hairline_divider, keycap_badge, modal_backdrop, modal_card,
    pill_button, section_title, setting_row, slider_row, status_dot, toggle_row, vertical_hairline,
};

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
        };
        state.sync_selected_profile_buffers();
        state
    }

    /// Open the settings modal seeded with the latest active `AppConfig`.
    pub fn open_with(&mut self, config: &AppConfig) {
        self.sync_from_config(config);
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
        self.sync_selected_profile_buffers();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.editing_action = None;
        self.keybinding_error = None;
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

/// Render the 2-column Settings modal. Returns an optional [`SettingsAction`] when triggered.
pub fn render_settings_modal(
    ui: &mut Ui<'_>,
    state: &mut SettingsState,
    tokens: &UiTokens,
) -> Option<SettingsAction> {
    if !state.open {
        return None;
    }

    if ui.take_key(Key::Escape) {
        if state.editing_action.is_some() {
            state.editing_action = None;
            state.keybinding_error = None;
            return None;
        }
        state.close();
        return Some(SettingsAction::Close);
    }

    let (win_w, win_h) = ui.window_size();
    let modal_w = (win_w - 48.0).clamp(560.0, 780.0);
    let modal_h = (win_h - 48.0).clamp(400.0, 580.0);

    let mut action: Option<SettingsAction> = None;
    let mut dirty = false;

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
                            if resp.clicked() {
                                state.active_tab = tab;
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
                            if render_appearance_tab(ui, &mut state.draft, tokens) {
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
                    if ui.button("关闭").primary().small().clicked() {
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

fn render_appearance_tab(ui: &mut Ui<'_>, draft: &mut AppConfig, tokens: &UiTokens) -> bool {
    let mut changed = false;

    section_title(ui, "主题", tokens);
    let themes = builtin_themes();
    ui.grid_cols(3).w_fill().gap(8).children(|ui| {
        for theme in &themes {
            let selected = draft.appearance.theme_id.eq_ignore_ascii_case(&theme.id);
            let resp = ui.key(&theme.id, |ui| render_theme_swatch_card(ui, theme, selected, tokens));
            if resp.clicked() && !selected {
                draft.appearance.theme_id = theme.id.clone();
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
        choice_chips(ui, &backdrop_opts, &mut draft.appearance.backdrop, tokens)
    }) {
        changed = true;
    }

    let opacity_pct = format!("{}%", (draft.appearance.window_opacity * 100.0).round() as u32);
    if slider_row(
        ui,
        "不透明度",
        &mut draft.appearance.window_opacity,
        0.70..=1.0,
        0.01,
        &opacity_pct,
        tokens,
    ) {
        changed = true;
    }

    let dim_pct = format!("{}%", (draft.appearance.inactive_pane_dim * 100.0).round() as u32);
    if slider_row(
        ui,
        "非活动窗格变暗",
        &mut draft.appearance.inactive_pane_dim,
        0.0..=0.40,
        0.02,
        &dim_pct,
        tokens,
    ) {
        changed = true;
    }

    hairline_divider(ui, tokens);
    section_title(ui, "字体", tokens);

    let selected_font_idx = BUILTIN_MONO_FAMILIES
        .iter()
        .position(|&f| f.eq_ignore_ascii_case(&draft.appearance.font_family));
    if setting_row(ui, "等宽字体", tokens, |ui| {
        let mut picked = false;
        ui.flow().gap(6).children(|ui| {
            for (idx, &family) in BUILTIN_MONO_FAMILIES.iter().enumerate() {
                let active = selected_font_idx == Some(idx);
                let resp = ui.key(idx, |ui| pill_button(ui, family, None, active, tokens));
                if resp.clicked() && !active {
                    draft.appearance.font_family = family.to_string();
                    picked = true;
                }
            }
        });
        picked
    }) {
        changed = true;
    }

    let font_size_txt = format!("{:.1}", draft.appearance.font_size);
    if slider_row(
        ui,
        "字号",
        &mut draft.appearance.font_size,
        10.0..=24.0,
        0.5,
        &font_size_txt,
        tokens,
    ) {
        changed = true;
    }

    let lh_txt = format!("{:.2}", draft.appearance.line_height);
    if slider_row(
        ui,
        "行高",
        &mut draft.appearance.line_height,
        1.0..=1.8,
        0.02,
        &lh_txt,
        tokens,
    ) {
        changed = true;
    }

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
            // Miniature terminal preview swatch
            ui.canvas(Sizing::FILL, 36).paint(move |p| {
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
                        } else if ui.button("设为默认").ghost().small().clicked() {
                            new_default_id = Some(profile.id.clone());
                        }
                        if ui
                            .button(if is_selected { "收起" } else { "编辑" })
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
            if ui.button("重置默认").outline().small().clicked() {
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
                        let save_clicked = ui.button("保存").primary().small().clicked();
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
                        if ui.button("取消").ghost().small().clicked() {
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
        changed = true;
    }

    let placeholder_url = state.draft.ai.effective_base_url();
    if setting_row(ui, "接口地址", tokens, |ui| {
        ui.text_input(&mut state.draft.ai.base_url)
            .placeholder(&placeholder_url)
            .w(260)
            .small()
            .mono()
            .changed()
    }) {
        changed = true;
    }

    if setting_row(ui, "API Key", tokens, |ui| {
        ui.row().gap(6).items_center().children(|ui| {
            let mut input = ui
                .text_input(&mut state.draft.ai.api_key)
                .placeholder("sk-...")
                .w(226)
                .small()
                .mono();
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
        changed = true;
    }

    if setting_row(ui, "模型", tokens, |ui| {
        ui.text_input(&mut state.draft.ai.model)
            .placeholder("gpt-4o-mini")
            .w(260)
            .small()
            .mono()
            .changed()
    }) {
        changed = true;
    }

    let temp_txt = format!("{:.2}", state.draft.ai.temperature);
    if slider_row(
        ui,
        "温度",
        &mut state.draft.ai.temperature,
        0.0..=1.5,
        0.05,
        &temp_txt,
        tokens,
    ) {
        changed = true;
    }

    if toggle_row(
        ui,
        "附带终端上下文",
        &mut state.draft.ai.include_terminal_context,
        tokens,
    ) {
        changed = true;
    }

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

    changed
}
