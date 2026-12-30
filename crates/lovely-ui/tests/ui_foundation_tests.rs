use cpui::{App, FontKind, Key, Ui};
use cpui_test::{Harness, Role, Setup};
use lovely_config::{AppConfig, KeyAction, ShellKind, ShellProfile, builtin_themes, resolve_theme};
use lovely_ui::command_palette::*;
use lovely_ui::settings_view::*;
use lovely_ui::theme_bridge::*;

#[test]
fn theme_bridge_tokens_and_font_stacks() {
    let dusk = resolve_theme("mist-dusk");
    let dusk_tokens = UiTokens::from_palette(&dusk);
    assert!(dusk_tokens.is_dark);
    assert!(dusk_tokens.to_cpui_theme().is_dark());

    let frost = resolve_theme("mist-frost");
    let frost_tokens = UiTokens::from_palette(&frost);
    assert!(!frost_tokens.is_dark);
    assert!(!frost_tokens.to_cpui_theme().is_dark());

    let fonts = build_font_set();
    assert_eq!(fonts.stacks.len(), BUILTIN_MONO_FAMILIES.len());
    assert_eq!(fonts.cjk_language.as_deref(), Some("zh-CN"));
    assert_eq!(mono_font_kind_for("Cascadia Mono"), FontKind::Custom(0));
    assert_eq!(mono_font_kind_for("cascadia code"), FontKind::Custom(1));
    assert_eq!(mono_font_kind_for("JetBrains Mono"), FontKind::Custom(2));
    assert_eq!(mono_font_kind_for("Consolas"), FontKind::Custom(3));
    assert_eq!(mono_font_kind_for("UnknownFont"), FontKind::Mono);

    let f = mono_font_for("Consolas", 14.0);
    assert_eq!(f.kind, FontKind::Custom(3));
    assert!((f.size - 14.0).abs() < f32::EPSILON);
}

#[test]
fn command_palette_fuzzy_filtering_and_navigation() {
    let mut items = vec![
        PaletteItem::for_action(KeyAction::NewTab, Some("Ctrl+Shift+T".into())),
        PaletteItem::for_action(KeyAction::SplitHorizontal, Some("Alt+Shift+Plus".into())),
        PaletteItem::for_action(KeyAction::SplitVertical, Some("Alt+Shift+Minus".into())),
        PaletteItem::for_action(KeyAction::OpenAiInline, Some("Ctrl+K".into())),
        PaletteItem::for_theme("mist-frost", "薄雾晨霜"),
        PaletteItem::for_ssh("prod-1", "prod-api", "10.0.0.10"),
    ];
    items.push(PaletteItem::for_snippet("s1", "清理构建", "cargo clean"));

    // Empty query preserves order.
    assert_eq!(filter_palette_items(&items, "").len(), items.len());

    // Simplified Chinese match.
    let splits = filter_palette_items(&items, "分屏");
    assert_eq!(splits.len(), 2);

    // Pinyin / ASCII alias match.
    let fp = filter_palette_items(&items, "fenping");
    assert_eq!(fp.len(), 2);

    // Multi-token Chinese match (category + title).
    let theme_hits = filter_palette_items(&items, "主题 晨霜");
    assert_eq!(theme_hits.len(), 1);
    assert_eq!(theme_hits[0].id, "theme:mist-frost");

    // Shortcut match.
    let ai_hits = filter_palette_items(&items, "ctrl+k");
    assert_eq!(ai_hits.len(), 1);
    assert_eq!(ai_hits[0].action, Some(KeyAction::OpenAiInline));

    // SSH hostname keyword match.
    let ssh_hits = filter_palette_items(&items, "10.0.0.10");
    assert_eq!(ssh_hits.len(), 1);
    assert_eq!(ssh_hits[0].category, PaletteCategory::Ssh);

    // Wrap-around selection navigation.
    let mut st = CommandPaletteState::default();
    st.open();
    assert_eq!(st.selected_idx, 0);
    st.move_selection(-1, 3);
    assert_eq!(st.selected_idx, 2);
    st.move_selection(1, 3);
    assert_eq!(st.selected_idx, 0);
}

struct PaletteHarnessApp {
    state: CommandPaletteState,
    items: Vec<PaletteItem>,
    tokens: UiTokens,
    last_selection: Option<PaletteSelection>,
}

impl App for PaletteHarnessApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.text("终端视口");
            });
        if let Some(sel) = render_command_palette(ui, &mut self.state, &self.items, &self.tokens) {
            self.last_selection = Some(sel);
        }
    }
}

#[test]
fn cpui_test_command_palette_render_and_keyboard_select() {
    let cfg = AppConfig::default();
    let tokens = UiTokens::from_config(&cfg);
    let mut state = CommandPaletteState::default();
    state.open();

    let items = vec![
        PaletteItem::for_action(KeyAction::NewTab, Some("Ctrl+Shift+T".into())),
        PaletteItem::for_action(KeyAction::SplitHorizontal, Some("Alt+Shift+Plus".into())),
        PaletteItem::for_action(KeyAction::OpenSettings, Some("Ctrl+,".into())),
    ];

    let app = PaletteHarnessApp {
        state,
        items,
        tokens,
        last_selection: None,
    };

    let setup = Setup::new()
        .size(960, 640)
        .theme(tokens.to_cpui_theme())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();

    assert!(h.app.state.open);
    assert!(!h.snapshot().pixels.is_empty());

    // Stationary pointer hovering over row 0 must NOT steal keyboard arrow navigation.
    h.move_to((480.0, 152.0));
    h.frame();
    h.key(Key::Down);
    assert_eq!(h.app.state.selected_idx, 1);
    h.key(Key::Enter);

    assert!(!h.app.state.open);
    assert_eq!(
        h.app.last_selection.as_ref().and_then(|s| s.action),
        Some(KeyAction::SplitHorizontal)
    );

    // Re-open, clicking inside the card keeps it open, clicking outside dismisses it.
    h.app.state.open();
    h.frame();
    assert!(h.app.state.open);
    h.click_at((480.0, 96.0)); // inside top search header area
    assert!(h.app.state.open);
    h.click_at((12.0, 12.0)); // outside modal card on backdrop scrim
    assert!(!h.app.state.open);

    // Re-open and dismiss with Escape.
    h.app.state.open();
    h.frame();
    assert!(h.app.state.open);
    h.key(Key::Escape);
    assert!(!h.app.state.open);
}

struct SettingsHarnessApp {
    state: SettingsState,
    tokens: UiTokens,
    actions: Vec<SettingsAction>,
}

impl App for SettingsHarnessApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.text("主界面");
            });
        if let Some(act) = render_settings_modal(ui, &mut self.state, &self.tokens) {
            if let SettingsAction::Save(ref cfg) = act {
                self.tokens = UiTokens::from_config(cfg);
            }
            self.actions.push(act);
        }
    }
}

#[test]
fn cpui_test_settings_modal_all_tabs_and_footer_actions() {
    let mut cfg = AppConfig::default();
    cfg.merge_discovered_profiles(vec![
        ShellProfile {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
            program: "pwsh.exe".into(),
            ..ShellProfile::default()
        },
        ShellProfile {
            id: "cmd".into(),
            name: "命令提示符".into(),
            shell_kind: ShellKind::Cmd,
            program: "cmd.exe".into(),
            ..ShellProfile::default()
        },
    ]);

    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let setup = Setup::new()
        .size(1120, 760)
        .theme(tokens.to_cpui_theme())
        .motion(false);
    let mut h = Harness::with(setup, app);

    // Render every settings tab in dark mode (薄雾暮色) and light mode (薄雾晨霜).
    for theme_id in ["mist-dusk", "mist-frost"] {
        h.app.state.draft.appearance.theme_id = theme_id.into();
        h.app.tokens = UiTokens::from_config(&h.app.state.draft);
        for &tab in SettingsTab::ALL {
            h.app.state.active_tab = tab;
            h.frame();
            assert!(!h.snapshot().pixels.is_empty());
        }
    }

    // Verify all 7 built-in themes exist.
    assert_eq!(builtin_themes().len(), 7);

    // Footer actions: 打开 TOML, 重载, 关闭.
    h.app.state.active_tab = SettingsTab::Appearance;
    h.frame();
    h.click(Role::Button, "打开 TOML");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::OpenConfigFile)
    ));

    h.click(Role::Button, "重载");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::ReloadConfig)
    ));

    h.click(Role::Button, "关闭");
    assert!(matches!(h.app.actions.last(), Some(SettingsAction::Close)));
    assert!(!h.app.state.open);

    // Re-open settings modal: click inside keeps open, click outside backdrop dismisses.
    h.app.state.open_with(&cfg);
    h.frame();
    assert!(h.app.state.open);
    h.click_at((560.0, 380.0)); // center inside modal card
    assert!(h.app.state.open);
    h.click_at((8.0, 8.0)); // top-left scrim outside modal card
    assert!(!h.app.state.open);
}
