use cpui::{App, Bitmap, ClipboardImage, FontKind, Key, Ui};
use cpui_test::{Harness, Role, Setup};
use lovely_ai::ConnectionTestResult;
use lovely_config::{
    AiProvider, AppConfig, BackdropMode, ColorRgb, KeyAction, PromptStyle, ShellKind, ShellProfile,
    WallpaperFit, WallpaperScope, builtin_themes, resolve_theme,
};
use lovely_ui::command_palette::*;
use lovely_ui::model::{DefaultTerminalAction, DefaultTerminalViewStatus};
use lovely_ui::settings_view::*;
use lovely_ui::theme_bridge::*;
use lovely_ui::wallpaper::*;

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
    assert!(!fonts.ui.is_empty());
    assert!(!fonts.mono.is_empty());
    assert_eq!(fonts.cjk_language.as_deref(), Some("zh-CN"));
    assert_eq!(mono_font_kind_for("Cascadia Mono"), FontKind::Mono);
    assert_eq!(mono_font_kind_for("Consolas"), FontKind::Mono);
    assert_eq!(mono_font_kind_for("UnknownFont"), FontKind::Mono);

    let f = mono_font_for("Consolas", 14.0);
    assert_eq!(f.kind, FontKind::Mono);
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

    // Exercise icon-equipped Shell profile actions (设为默认 / 编辑 / 收起).
    h.app.state.active_tab = SettingsTab::Shell;
    h.frame();
    h.click(Role::Button, "设为默认");
    assert_eq!(h.app.state.draft.default_profile_id.as_deref(), Some("cmd"));
    let first_edit = h
        .all(Role::Button)
        .into_iter()
        .find(|el| el.node.label() == Some("编辑"))
        .expect("编辑 button")
        .center();
    h.click_at(first_edit);
    assert!(h.app.state.selected_profile_id.is_some());
    h.click(Role::Button, "收起");
    assert!(h.app.state.selected_profile_id.is_none());

    // Exercise icon-equipped Keybindings actions (编辑快捷键 / 取消 / 重置默认).
    h.app.state.active_tab = SettingsTab::Keybindings;
    h.frame();
    let first_kb_edit = h
        .all(Role::Button)
        .into_iter()
        .find(|el| el.node.label() == Some("编辑快捷键"))
        .expect("编辑快捷键 button")
        .center();
    h.click_at(first_kb_edit);
    assert!(h.app.state.editing_action.is_some());
    assert!(h.find(Role::Button, "保存").is_some());
    h.click(Role::Button, "取消");
    assert!(h.app.state.editing_action.is_none());
    h.click(Role::Button, "重置默认");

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

#[test]
fn cpui_test_theme_swatch_preview_canvas_click_switches_theme() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.appearance.theme_id, "mist-dusk");
    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // Locate "薄雾晨霜" label at the bottom of its theme card, then click 24px ABOVE it,
    // which lands squarely in the center of the 36px preview `ui.canvas`!
    let frost_label = h.get(Role::Label, "薄雾晨霜");
    let preview_center = (frost_label.center().0, frost_label.rect().y - 22.0);
    h.click_at(preview_center);

    assert_eq!(h.app.state.draft.appearance.theme_id, "mist-frost");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.appearance.theme_id == "mist-frost"
    ));
    assert!(!h.app.tokens.is_dark);

    // Now click the 36px preview canvas of "Tokyo Night" to switch back to a dark theme.
    let tokyo_label = h.get(Role::Label, "Tokyo Night");
    let tokyo_preview = (tokyo_label.center().0, tokyo_label.rect().y - 22.0);
    h.click_at(tokyo_preview);

    assert_eq!(h.app.state.draft.appearance.theme_id, "tokyo-night");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.appearance.theme_id == "tokyo-night"
    ));
    assert!(h.app.tokens.is_dark);
}

#[test]
fn cpui_test_settings_three_slot_font_picker() {
    let cfg = AppConfig::default();
    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);
    state.set_system_fonts(vec![
        SystemFontEntry {
            name: "Cascadia Mono".into(),
            aliases: vec![],
            monospaced: true,
        },
        SystemFontEntry {
            name: "Sarasa Mono SC".into(),
            aliases: vec!["更纱黑体等宽".into()],
            monospaced: true,
        },
        SystemFontEntry {
            name: "Microsoft YaHei UI".into(),
            aliases: vec!["微软雅黑 UI".into()],
            monospaced: false,
        },
        SystemFontEntry {
            name: "SimSun".into(),
            aliases: vec!["宋体".into()],
            monospaced: false,
        },
    ]);

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // Scroll right settings pane down to bring the 字体 section into the visible viewport.
    h.scroll_at((680.0, 380.0), 0.0, 520.0);
    h.frame();

    // 1. Terminal font slot: defaults to mono_only = true, pick "Sarasa Mono SC" via Chinese alias search.
    h.click(Role::Button, "终端字体");
    assert_eq!(h.app.state.active_font_picker, Some(FontSlot::Terminal));
    assert!(h.app.state.mono_only);

    h.scroll_at((680.0, 380.0), 0.0, 240.0);
    h.app.state.font_search = "更纱".into();
    h.frame();
    let sarasa = h.get(Role::Label, "Sarasa Mono SC");
    h.click_at(sarasa.center());
    assert_eq!(h.app.state.draft.appearance.font_family, "Sarasa Mono SC");
    assert!(h.app.state.active_font_picker.is_none());
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.appearance.font_family == "Sarasa Mono SC"
    ));

    // 2. Toggle 仅等宽 off on Terminal slot to pick an arbitrary non-mono font ("SimSun" via "宋体").
    h.click(Role::Button, "终端字体");
    assert!(h.app.state.mono_only);
    h.scroll_at((680.0, 380.0), 0.0, 240.0);
    let mono_chip = h.get(Role::Label, "仅等宽");
    h.click_at(mono_chip.center());
    assert!(!h.app.state.mono_only);
    h.app.state.font_search = "宋体".into();
    h.frame();
    let simsun = h.get(Role::Label, "SimSun");
    h.click_at(simsun.center());
    assert_eq!(h.app.state.draft.appearance.font_family, "SimSun");

    // 3. CJK fallback slot defaults to mono_only = false; Escape closes only the picker AND keeps modal rendered!
    h.click(Role::Button, "中文回退");
    assert_eq!(h.app.state.active_font_picker, Some(FontSlot::Cjk));
    assert!(!h.app.state.mono_only);
    h.key(Key::Escape);
    assert!(h.app.state.active_font_picker.is_none());
    assert!(h.app.state.open);
    assert!(
        h.find(Role::Label, "设置").is_some(),
        "Settings modal must remain visibly rendered on the same frame Escape closes the font picker"
    );

    // 4. UI font slot: pick "SimSun".
    h.scroll_at((680.0, 380.0), 0.0, 240.0);
    h.click(Role::Button, "界面字体");
    assert_eq!(h.app.state.active_font_picker, Some(FontSlot::Ui));
    h.scroll_at((680.0, 380.0), 0.0, 240.0);
    let ui_simsun = h.get(Role::Label, "SimSun");
    h.click_at(ui_simsun.center());
    assert_eq!(h.app.state.draft.appearance.ui_font_family, "SimSun");

    // 5. Switching SettingsTab clears any open sub-editor so Escape closes Settings cleanly.
    h.click(Role::Button, "界面字体");
    assert_eq!(h.app.state.active_font_picker, Some(FontSlot::Ui));
    let terminal_tab = h.get(Role::Label, "终端");
    h.click_at(terminal_tab.center());
    assert_eq!(h.app.state.active_tab, SettingsTab::Terminal);
    assert!(h.app.state.active_font_picker.is_none());
    h.key(Key::Escape);
    assert!(!h.app.state.open);
}

struct SettingsWallpaperHarnessApp {
    state: SettingsState,
    cache: WallpaperCache,
    tokens: UiTokens,
    actions: Vec<SettingsAction>,
}

impl App for SettingsWallpaperHarnessApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.text("主界面");
            });
        let ctx = SettingsViewContext {
            wallpaper_thumb: self.cache.thumbnail(),
            wallpaper_error: self.cache.error(),
        };
        if let Some(act) = render_settings_modal_with_context(ui, &mut self.state, &self.tokens, ctx)
        {
            if let SettingsAction::Save(ref cfg) = act {
                self.tokens = UiTokens::from_config(cfg);
            }
            self.actions.push(act);
        }
    }
}

fn make_quadrant_wallpaper(w: u32, h: u32) -> WallpaperImage {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
            let (r, g, b) = match (x < w / 2, y < h / 2) {
                (true, true) => (220, 60, 60),
                (false, true) => (60, 200, 90),
                (true, false) => (60, 120, 230),
                (false, false) => (235, 195, 65),
            };
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 255;
        }
    }
    WallpaperImage::from_rgba(w, h, rgba).expect("valid quadrant RGBA")
}

#[test]
fn wallpaper_cache_decode_fit_modes_and_blur() {
    // 1. Real PNG roundtrip via CPUI PNG encoder + magic-byte sniffing.
    let img = make_quadrant_wallpaper(32, 16);
    let bmp = Bitmap::from_rgba(img.width, img.height, img.rgba.clone()).unwrap();
    let png_bytes = ClipboardImage::from_bitmap(&bmp).unwrap().into_png();
    let decoded_png = WallpaperImage::load_from_bytes(&png_bytes, None).expect("decode PNG");
    assert_eq!((decoded_png.width, decoded_png.height), (32, 16));

    // 2. Real lossless 1×1 WebP decode via magic-byte sniffing.
    const WEBP_1X1: &[u8] = &[
        0x52, 0x49, 0x46, 0x46, 0x1c, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50, 0x38,
        0x4c, 0x0f, 0x00, 0x00, 0x00, 0x2f, 0x00, 0x00, 0x00, 0x00, 0x07, 0x10, 0xfd, 0x8f, 0xfe,
        0x07, 0x22, 0xa2, 0xff, 0x01, 0x00,
    ];
    let decoded_webp = WallpaperImage::load_from_bytes(WEBP_1X1, None).expect("decode WebP");
    assert_eq!((decoded_webp.width, decoded_webp.height), (1, 1));

    // 3. Invalid bytes and missing paths report concise Chinese errors.
    assert!(WallpaperImage::load_from_bytes(b"garbage", None).is_err());
    let mut cache = WallpaperCache::new();
    cache.ensure_loaded(Some("Z:\\nonexistent_lovelyshell_wp_12345.png"));
    assert!(!cache.has_image());
    assert!(cache.error().is_some());

    // 4. Direct injection builds 120×68 thumbnail and renders all 4 WallpaperFit modes + blur.
    cache.set_image_direct("demo.png", decoded_png);
    assert!(cache.has_image());
    assert_eq!(
        cache.thumbnail().map(Bitmap::size),
        Some((WALLPAPER_THUMB_W, WALLPAPER_THUMB_H))
    );
    assert_eq!(cache.file_name(), Some("demo.png"));

    let base_bg = ColorRgb::new(15, 20, 30);

    // Cover: cache hit returns identical revision.
    let rev1 = cache
        .render_for_viewport(128, 128, WallpaperFit::Cover, 0.0, base_bg)
        .unwrap()
        .revision;
    let rev1_cached = cache
        .render_for_viewport(128, 128, WallpaperFit::Cover, 0.0, base_bg)
        .unwrap()
        .revision;
    assert_eq!(rev1, rev1_cached);

    // Contain: 32×16 (2:1) into 128×128 leaves top/bottom letterbox filled with base_bg.
    let contain = cache
        .render_for_viewport(128, 128, WallpaperFit::Contain, 0.0, base_bg)
        .unwrap();
    assert_eq!(contain.rgba[0], base_bg.r);
    assert_eq!(contain.rgba[1], base_bg.g);
    assert_eq!(contain.rgba[2], base_bg.b);
    assert_eq!(contain.rgba[3], 255);
    assert_ne!(contain.revision, rev1);

    // Stretch & Tile produce full opaque RGBA surfaces.
    let stretch = cache
        .render_for_viewport(128, 128, WallpaperFit::Stretch, 0.0, base_bg)
        .unwrap();
    assert_eq!(stretch.rgba.len(), 128 * 128 * 4);
    let tile = cache
        .render_for_viewport(96, 64, WallpaperFit::Tile, 0.0, base_bg)
        .unwrap();
    assert_eq!(tile.rgba.len(), 96 * 64 * 4);
    // Tile repeats at x=32 matching x=0.
    assert_eq!(tile.rgba[0..4], tile.rgba[32 * 4..32 * 4 + 4]);

    // Blur smooths the center boundary between left-red and right-green quadrants.
    let sharp = cache
        .render_for_viewport(128, 128, WallpaperFit::Stretch, 0.0, base_bg)
        .unwrap()
        .rgba
        .clone();
    let blurred = cache
        .render_for_viewport(128, 128, WallpaperFit::Stretch, 10.0, base_bg)
        .unwrap()
        .rgba
        .clone();
    assert_ne!(sharp, blurred);
    // Check seam pixel near (63, 16) got green blended in from the right quadrant.
    let seam_idx = (16 * 128 + 63) * 4;
    assert!(blurred[seam_idx + 1] > sharp[seam_idx + 1]);

    // Clear resets everything cleanly.
    cache.ensure_loaded(None);
    assert!(!cache.has_image());
    assert!(cache.thumbnail().is_none());
}

#[test]
fn cpui_test_settings_wallpaper_controls() {
    let mut cfg = AppConfig::default();
    cfg.appearance.wallpaper.path = Some(r"C:\Wallpapers\mist.png".into());
    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);

    let mut cache = WallpaperCache::new();
    cache.set_image_direct("mist.png", make_quadrant_wallpaper(64, 36));

    let app = SettingsWallpaperHarnessApp {
        state,
        cache,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();
    assert!(!h.snapshot().pixels.is_empty());

    // Scroll right settings pane down so the 壁纸 section is fully inside the scroll viewport.
    h.scroll_at((680.0, 380.0), 0.0, 360.0);
    h.frame();

    // Switch scope 整窗 -> 仅终端
    let term_scope = h.get(Role::Label, "仅终端");
    h.click_at(term_scope.center());
    assert_eq!(
        h.app.state.draft.appearance.wallpaper.scope,
        WallpaperScope::Terminal
    );
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved))
            if saved.appearance.wallpaper.scope == WallpaperScope::Terminal
    ));

    // Switch fit 填充 -> 适应
    let contain_fit = h.get(Role::Label, "适应");
    h.click_at(contain_fit.center());
    assert_eq!(
        h.app.state.draft.appearance.wallpaper.fit,
        WallpaperFit::Contain
    );

    // Click 清除 to remove wallpaper path cleanly
    h.click(Role::Button, "清除");
    assert!(h.app.state.draft.appearance.wallpaper.path.is_none());
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.appearance.wallpaper.path.is_none()
    ));

    // Verify paint_wallpaper_rect blits cleanly onto a CPUI Frame without panics.
    struct PaintWallpaperApp {
        rendered: RenderedWallpaper,
    }
    impl App for PaintWallpaperApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.custom_area(99, cpui::Sizing::FILL, cpui::Sizing::FILL)
                .opaque()
                .revision(self.rendered.revision);
        }
        fn paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: cpui::Rect) {
            if tag == 99 {
                paint_wallpaper_rect(
                    frame,
                    rect,
                    &self.rendered,
                    (0.0, 0.0),
                    frame.scale(),
                    cpui::Color::hex(0x14171E).alpha(0.45),
                );
            }
        }
    }
    let mut paint_cache = WallpaperCache::new();
    paint_cache.set_image_direct("grad.png", make_quadrant_wallpaper(64, 32));
    let rendered = paint_cache
        .render_for_viewport(160, 100, WallpaperFit::Cover, 4.0, ColorRgb::new(20, 23, 30))
        .unwrap()
        .clone();
    let mut ph = Harness::with(
        Setup::new().size(160, 100).motion(false),
        PaintWallpaperApp { rendered },
    );
    ph.frame();
    let pixels = &ph.snapshot().pixels;
    assert!(!pixels.is_empty());
    let first = pixels[0];
    assert!(
        pixels.iter().any(|&p| p != first),
        "blitted quadrant wallpaper must produce non-uniform pixels"
    );
}

#[test]
fn cpui_test_settings_terminal_prompt_controls() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.terminal.prompt.style, PromptStyle::Powerline);
    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);
    state.active_tab = SettingsTab::Terminal;

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // Prompt section, prefix controls & sub-toggles are visible under 终端 tab when style != Off.
    assert!(h.find(Role::Label, "命令行提示符").is_some());
    assert!(h.find(Role::Label, "路径前缀").is_some());
    assert!(h.find(Role::TextInput, "路径前缀").is_some());
    assert!(h.find(Role::Switch, "显示 Git 分支").is_some());
    assert!(h.find(Role::Switch, "显示执行耗时").is_some());
    assert!(h.find(Role::Switch, "显示退出码").is_some());
    assert!(h.find(Role::Switch, "Nerd Font 图标").is_some());

    // Quick-pick prefix presets: ✦ -> 文件夹 (\u{F07C}) -> 无 ("")
    let star_chip = h.get(Role::Label, "✦");
    h.click_at(star_chip.center());
    assert_eq!(h.app.state.draft.terminal.prompt.prefix, "✦");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.terminal.prompt.prefix == "✦"
    ));

    let folder_chip = h.get(Role::Label, "文件夹");
    h.click_at(folder_chip.center());
    assert_eq!(h.app.state.draft.terminal.prompt.prefix, "\u{F07C}");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.terminal.prompt.prefix == "\u{F07C}"
    ));
    // Text input must NOT display raw PUA U+F07C (no tofu □ in UI font).
    let prefix_input = h.get(Role::TextInput, "路径前缀");
    assert_ne!(
        prefix_input.node.value().unwrap_or_default(),
        "\u{F07C}",
        "folder preset must not show raw PUA glyph inside UI text_input"
    );

    // Typing custom text directly while folder preset is active cleanly replaces it.
    h.click(Role::TextInput, "路径前缀");
    h.type_text("小爱");
    assert_eq!(h.app.state.draft.terminal.prompt.prefix, "小爱");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.terminal.prompt.prefix == "小爱"
    ));

    let none_chip = h.get(Role::Label, "无");
    h.click_at(none_chip.center());
    assert_eq!(h.app.state.draft.terminal.prompt.prefix, "");
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.terminal.prompt.prefix.is_empty()
    ));

    // Switch style 彩块 -> 简约
    let starship_chip = h.get(Role::Label, "简约");
    h.click_at(starship_chip.center());
    assert_eq!(h.app.state.draft.terminal.prompt.style, PromptStyle::Starship);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved))
            if saved.terminal.prompt.style == PromptStyle::Starship
    ));

    // Scroll slightly to bring Nerd Font 图标 comfortably into the scroll viewport, then toggle on.
    h.scroll_at((680.0, 380.0), 0.0, 160.0);
    h.frame();
    h.click(Role::Switch, "Nerd Font 图标");
    assert!(h.app.state.draft.terminal.prompt.nerd_icons);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.terminal.prompt.nerd_icons
    ));

    // Scroll back up and switch style to 原生 (Off) -> prefix controls & sub-toggles hide cleanly.
    h.scroll_at((680.0, 380.0), 0.0, -160.0);
    h.frame();
    let off_chip = h.get(Role::Label, "原生");
    h.click_at(off_chip.center());
    assert_eq!(h.app.state.draft.terminal.prompt.style, PromptStyle::Off);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.terminal.prompt.style == PromptStyle::Off
    ));
    assert!(h.find(Role::TextInput, "路径前缀").is_none());
    assert!(h.find(Role::Switch, "显示 Git 分支").is_none());
    assert!(h.find(Role::Switch, "Nerd Font 图标").is_none());

    // Scroll down to `交互与集成` and verify the two TUI switches exist & persist cleanly.
    h.scroll_at((680.0, 380.0), 0.0, 260.0);
    h.frame();
    assert!(h.app.state.draft.terminal.tui_passthrough_shortcuts);
    assert!(h.app.state.draft.terminal.tui_enhance_contrast);
    h.click(Role::Switch, "全屏 TUI 穿透单 Ctrl 快捷键");
    assert!(!h.app.state.draft.terminal.tui_passthrough_shortcuts);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if !saved.terminal.tui_passthrough_shortcuts
    ));
    h.click(Role::Switch, "全屏 TUI 自动增强壁纸对比度");
    assert!(!h.app.state.draft.terminal.tui_enhance_contrast);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if !saved.terminal.tui_enhance_contrast
    ));
}

#[test]
fn cpui_test_settings_backdrop_consecutive_multi_clicks() {
    for theme_id in ["mist-dusk", "mist-frost"] {
        let mut cfg = AppConfig::default();
        cfg.appearance.theme_id = theme_id.into();
        cfg.appearance.backdrop = BackdropMode::Mica;
        let tokens = UiTokens::from_config(&cfg);
        let mut state = SettingsState::new(&cfg);
        state.open_with(&cfg);
        state.active_tab = SettingsTab::Appearance;

        let app = SettingsHarnessApp {
            state,
            tokens,
            actions: Vec::new(),
        };
        let mut h = Harness::with(
            Setup::new()
                .size(1120, 760)
                .theme(tokens.to_cpui_theme())
                .motion(false),
            app,
        );
        h.frame();

        let sequence = [
            (BackdropMode::MicaAlt, "Mica Alt"),
            (BackdropMode::Acrylic, "亚克力"),
            (BackdropMode::None, "纯色"),
            (BackdropMode::Mica, "Mica"),
        ];

        let mut prev_chrome = h.app.tokens.chrome_bg;
        for (idx, &(expected, label)) in sequence.iter().enumerate() {
            let chip = h.get(Role::Label, label);
            h.click_at(chip.center());

            assert_eq!(
                h.app.state.draft.appearance.backdrop, expected,
                "{theme_id} click #{idx} ({label}) must update draft.appearance.backdrop"
            );
            assert!(
                matches!(
                    h.app.actions.last(),
                    Some(SettingsAction::Save(saved)) if saved.appearance.backdrop == expected
                ),
                "{theme_id} click #{idx} ({label}) must emit SettingsAction::Save({expected:?})"
            );
            assert_ne!(
                h.app.tokens.chrome_bg, prev_chrome,
                "{theme_id} click #{idx} ({label}) must visibly change chrome_bg token"
            );
            prev_chrome = h.app.tokens.chrome_bg;
        }
    }
}

#[test]
fn cpui_test_settings_ai_providers_autocomplete_and_connection_test() {
    let mut cfg = AppConfig::default();
    cfg.ai.provider = AiProvider::OpenAiCompatible;
    cfg.ai.base_url = "https://api.kimi.com/coding/v1".into();
    cfg.ai.model = "k3.2-flash".into();
    assert!(cfg.ai.auto_temperature);

    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);
    state.active_tab = SettingsTab::Ai;

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // 1. Live resolved endpoint preview for Kimi coding endpoint + `#` verbatim mode.
    assert!(
        h.find(
            Role::Label,
            "→ https://api.kimi.com/coding/v1/chat/completions"
        )
        .is_some()
    );
    h.app.state.draft.ai.base_url = "https://proxy.example.com/custom#".into();
    h.frame();
    assert!(
        h.find(Role::Label, "→ https://proxy.example.com/custom")
            .is_some()
    );

    // 2. Switch provider to Anthropic 兼容 -> resolved endpoint updates to /v1/messages.
    h.app.state.draft.ai.base_url = "https://api.kimi.com/coding".into();
    let anthropic_chip = h.get(Role::Label, "Anthropic 兼容");
    h.click_at(anthropic_chip.center());
    assert_eq!(
        h.app.state.draft.ai.provider,
        AiProvider::AnthropicCompatible
    );
    assert!(
        h.find(Role::Label, "→ https://api.kimi.com/coding/v1/messages")
            .is_some()
    );

    // 3. Switch provider to Ollama -> /api/chat.
    h.app.state.draft.ai.base_url.clear();
    let ollama_chip = h.get(Role::Label, "Ollama");
    h.click_at(ollama_chip.center());
    assert_eq!(h.app.state.draft.ai.provider, AiProvider::Ollama);
    assert!(
        h.find(Role::Label, "→ http://127.0.0.1:11434/api/chat")
            .is_some()
    );

    // 4. Fetch models button queues FetchModels command; delivering result opens autocomplete dropdown.
    h.click(Role::Button, "获取模型");
    assert!(h.app.state.ai_models_loading);
    assert!(matches!(
        h.app.state.take_pending_ai_command(),
        Some(SettingsAiCommand::FetchModels(_))
    ));
    h.app.state.set_ai_models_result(Ok(vec![
        "k3.2-flash".into(),
        "kimi-for-coding".into(),
        "qwen2.5-coder".into(),
    ]));
    h.frame();
    assert!(h.app.state.ai_model_dropdown_open);

    // Escape closes model dropdown WITHOUT closing Settings modal or hiding its UI!
    h.key(Key::Escape);
    assert!(!h.app.state.ai_model_dropdown_open);
    assert!(h.app.state.open);
    assert!(h.find(Role::Label, "设置").is_some());

    // Re-open dropdown via chevron, filter by partial query, and select "kimi-for-coding".
    h.click(Role::Button, "选择模型");
    assert!(h.app.state.ai_model_dropdown_open);
    h.app.state.draft.ai.model = "coding".into();
    h.frame();
    let model_row = h.get(Role::Label, "kimi-for-coding");
    h.click_at(model_row.center());
    assert_eq!(h.app.state.draft.ai.model, "kimi-for-coding");
    assert!(!h.app.state.ai_model_dropdown_open);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if saved.ai.model == "kimi-for-coding"
    ));

    // 5. Auto-temperature toggle hides slider by default, reveals 0.00..=2.00 slider when turned off.
    assert!(h.app.state.draft.ai.auto_temperature);
    assert!(h.find(Role::Slider, "采样温度").is_none());
    h.click(Role::Switch, "自动温度");
    assert!(!h.app.state.draft.ai.auto_temperature);
    assert!(h.find(Role::Slider, "采样温度").is_some());

    // 6. Test connection queues TestConnection command and displays concise result badge.
    h.click(Role::Button, "测试连接");
    assert!(h.app.state.ai_test_loading);
    assert!(matches!(
        h.app.state.take_pending_ai_command(),
        Some(SettingsAiCommand::TestConnection(_))
    ));
    h.app.state.set_ai_test_result(ConnectionTestResult {
        ok: true,
        latency_ms: 142,
        message: "连接正常 · 142ms".into(),
        model_count: Some(3),
    });
    h.frame();
    assert!(h.find(Role::Label, "连接正常 · 142ms").is_some());
}

#[test]
fn cpui_test_settings_desktop_auto_update_controls() {
    let cfg = AppConfig::default();
    assert!(cfg.window.check_updates_on_startup);
    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);
    state.active_tab = SettingsTab::Desktop;

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // Scroll right settings pane slightly so the `更新` section is comfortably in view.
    h.scroll_at((680.0, 380.0), 0.0, 180.0);
    h.frame();

    assert!(h.find(Role::Label, "更新").is_some());
    let expected_ver = format!(
        "v{}",
        lovely_win::CURRENT_VERSION.trim_start_matches(['v', 'V'])
    );
    assert!(h.find(Role::Label, &expected_ver).is_some());

    // Toggle startup auto-update check off -> emits Save with updated flag.
    h.click(Role::Switch, "启动时自动检查更新");
    assert!(!h.app.state.draft.window.check_updates_on_startup);
    assert!(matches!(
        h.app.actions.last(),
        Some(SettingsAction::Save(saved)) if !saved.window.check_updates_on_startup
    ));

    // Clicking `检查更新` sets one-shot request flag.
    assert!(!h.app.state.take_check_updates_requested());
    h.click(Role::Button, "检查更新");
    assert!(h.app.state.take_check_updates_requested());
    assert!(!h.app.state.take_check_updates_requested());
}

#[test]
fn cpui_test_settings_desktop_default_terminal_controls() {
    let cfg = AppConfig::default();
    let tokens = UiTokens::from_config(&cfg);
    let mut state = SettingsState::new(&cfg);
    state.open_with(&cfg);
    state.active_tab = SettingsTab::Desktop;

    let app = SettingsHarnessApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(1120, 760)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // Scroll right settings pane down so the `默认终端` section is fully in view.
    h.scroll_at((680.0, 380.0), 0.0, 420.0);
    h.frame();

    assert!(h.find(Role::Label, "默认终端").is_some());
    assert!(h.find(Role::Label, "未注册").is_some());
    assert!(h.find(Role::Label, "系统默认").is_some());
    assert!(h.find(Role::Label, "右键菜单").is_some());
    assert!(h.find(Role::Label, "未添加").is_some());

    // 1. Unregistered / system default / no context menu -> exact action dispatch.
    h.click(Role::Button, "注册到列表");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::RegisterSparsePackage)
    );
    assert_eq!(h.app.state.take_default_terminal_action(), None);

    h.click(Role::Button, "系统设置");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::OpenWindowsSettings)
    );

    h.click(Role::Button, "执行别名");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::OpenExecutionAliasesSettings)
    );

    h.click(Role::Button, "设为默认");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::SetAsDefault)
    );

    h.click(Role::Button, "添加到右键");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::RegisterContextMenu)
    );

    // 2. Registered, active default, & context menu added -> labels flip to `已注册` / `已接管` / `已添加`.
    h.app
        .state
        .set_default_terminal_status(DefaultTerminalViewStatus {
            developer_mode_enabled: true,
            console_host_available: true,
            sparse_package_registered: true,
            com_registry_registered: true,
            is_active_default: true,
            context_menu_registered: true,
            busy: false,
            feedback: Some("已添加资源管理器右键菜单".into()),
            feedback_is_error: false,
        });
    h.frame();
    h.scroll_at((680.0, 380.0), 0.0, 140.0);
    h.frame();

    assert!(h.find(Role::Label, "已注册").is_some());
    assert!(h.find(Role::Label, "已接管").is_some());
    assert!(h.find(Role::Label, "已添加").is_some());
    assert!(h.find(Role::Label, "已添加资源管理器右键菜单").is_some());

    h.click(Role::Button, "注销");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::UnregisterSparsePackage)
    );

    h.click(Role::Button, "恢复默认");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::RestoreDefault)
    );

    h.click(Role::Button, "移除");
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        Some(DefaultTerminalAction::UnregisterContextMenu)
    );

    // 3. Busy state disables all buttons and blocks duplicate actions.
    h.app
        .state
        .set_default_terminal_status(DefaultTerminalViewStatus {
            developer_mode_enabled: false,
            console_host_available: true,
            sparse_package_registered: false,
            com_registry_registered: false,
            is_active_default: false,
            context_menu_registered: false,
            busy: true,
            feedback: Some("需开启开发者模式".into()),
            feedback_is_error: true,
        });
    h.frame();

    assert!(h.find(Role::Label, "需开启开发者模式").is_some());
    let reg_btn = h.get(Role::Button, "注册到列表");
    h.click_at(reg_btn.center());
    let alias_btn = h.get(Role::Button, "执行别名");
    h.click_at(alias_btn.center());
    let set_btn = h.get(Role::Button, "设为默认");
    h.click_at(set_btn.center());
    let ctx_btn = h.get(Role::Button, "添加到右键");
    h.click_at(ctx_btn.center());
    assert_eq!(
        h.app.state.take_default_terminal_action(),
        None,
        "busy state must disable default terminal & context menu action buttons"
    );
}
