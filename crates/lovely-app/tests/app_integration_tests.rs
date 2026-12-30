use std::path::Path;

use cpui::{Bitmap, ClipboardImage, FontSet, Key, KeyCode, Mods, Shortcut, Snapshot};
use cpui_test::{Harness, Role, Setup};
use lovely_ai::InlineAiMode;
use lovely_config::AppConfig;
use lovely_ui::app::LovelyApp;
use lovely_ui::{SettingsTab, SidebarSection, UiTokens, build_font_set};

fn save_snapshot_png(snap: &Snapshot, path: impl AsRef<Path>) -> std::io::Result<()> {
    let rgba: Vec<u8> = snap
        .pixels
        .iter()
        .flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, 0xff])
        .collect();
    let bitmap =
        Bitmap::from_rgba(snap.width, snap.height, rgba).expect("valid snapshot dimensions");
    let png_bytes = ClipboardImage::from_bitmap(&bitmap)
        .expect("non-empty snapshot")
        .into_png();
    if let Some(parent) = path.as_ref().parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png_bytes)
}

fn make_demo_harness(theme_id: &str) -> Harness<LovelyApp> {
    let mut cfg = AppConfig::default();
    cfg.appearance.theme_id = theme_id.to_string();
    let tokens = UiTokens::from_config(&cfg);
    let app = LovelyApp::new_demo_headless(cfg);
    let setup = Setup::new()
        .size(1240, 800)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h
}

fn distinct_color_count(snap: &Snapshot) -> usize {
    let mut set = std::collections::HashSet::new();
    for &px in snap.pixels.iter().step_by(37) {
        set.insert(px);
    }
    set.len()
}

#[test]
fn full_app_renders_dark_and_light_themes_cleanly() {
    let mut h = make_demo_harness("mist-dusk");
    let dark_snap = h.snapshot().pixels.clone();
    assert_eq!(h.snapshot().width, 1240);
    assert_eq!(h.snapshot().height, 800);
    assert!(distinct_color_count(h.snapshot()) > 15);
    assert_eq!(h.app.tab_count(), 3);
    assert_eq!(h.app.pane_count(), 2);

    h.app.set_theme("mist-frost");
    h.frame();
    assert!(distinct_color_count(h.snapshot()) > 15);
    assert_ne!(dark_snap, h.snapshot().pixels);
}

#[test]
fn sidebar_sections_and_toggle_work_end_to_end() {
    let mut h = make_demo_harness("mist-dusk");
    for section in SidebarSection::ALL {
        h.app.set_sidebar_section(*section);
        h.frame();
        assert!(distinct_color_count(h.snapshot()) > 12);
    }

    // Toggle sidebar hidden and back visible via Ctrl+B.
    assert!(h.app.config().appearance.sidebar_visible);
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(!h.app.config().appearance.sidebar_visible);

    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(h.app.config().appearance.sidebar_visible);
}

#[test]
fn split_zoom_broadcast_and_tab_shortcuts_work() {
    let mut h = make_demo_harness("mist-dusk");
    assert_eq!(h.app.pane_count(), 2);

    // Split horizontally -> 3 panes.
    h.shortcut(Shortcut {
        mods: Mods {
            alt: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('+'),
    });
    assert_eq!(h.app.pane_count(), 3);

    // Toggle zoom & broadcast via shortcuts.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('z'),
    });
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    h.frame();

    // New tab via Ctrl+Shift+T -> 4 tabs.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('t'),
    });
    assert_eq!(h.app.tab_count(), 4);

    // Close active single-pane tab via Ctrl+Shift+W -> back to 3 tabs.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('w'),
    });
    assert_eq!(h.app.tab_count(), 3);
}

#[test]
fn overlays_palette_search_ai_gutter_and_settings_flow() {
    let mut h = make_demo_harness("mist-dusk");

    // 1. Command Palette (`Ctrl+Shift+P`): filter "晨霜" and activate -> switches theme to mist-frost.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('p'),
    });
    assert!(h.app.is_palette_open());
    h.type_text("晨霜");
    h.key(Key::Enter);
    assert!(!h.app.is_palette_open());
    assert_eq!(h.app.config().appearance.theme_id, "mist-frost");

    // 2. Live regex search (`Ctrl+Shift+F`) & mutual exclusion with AI inline (`Ctrl+K`).
    h.app.open_search("ERROR");
    h.frame();
    assert!(h.app.is_search_open());
    assert!(!h.app.is_ai_inline_open());

    // Opening AI inline automatically closes Search (no overlap).
    h.app.open_ai_inline(InlineAiMode::Generate);
    h.frame();
    assert!(h.app.is_ai_inline_open());
    assert!(!h.app.is_search_open());

    // Re-opening Search automatically closes AI inline.
    h.app.open_search("ERROR");
    h.frame();
    assert!(h.app.is_search_open());
    assert!(!h.app.is_ai_inline_open());
    h.key(Key::Escape);
    assert!(!h.app.is_search_open());

    // 4. OSC 133 Gutter menu on active pane.
    h.app.open_gutter_menu_for_active();
    h.frame();
    assert!(h.app.is_gutter_menu_open());
    h.key(Key::Escape);
    assert!(!h.app.is_gutter_menu_open());

    // 5. Settings modal (`Ctrl+,`) across all 7 tabs and close via footer "关闭" button.
    h.app.open_settings(SettingsTab::Appearance);
    for &tab in SettingsTab::ALL {
        h.app.open_settings(tab);
        h.frame();
        assert!(h.app.is_settings_open());
    }
    let close_btn = h
        .all(Role::Button)
        .into_iter()
        .filter(|el| el.name() == Some("关闭"))
        .max_by(|a, b| a.rect().y.total_cmp(&b.rect().y))
        .expect("settings footer close button");
    h.click_at(close_btn.center());
    assert!(!h.app.is_settings_open());
}

#[test]
fn export_visual_screenshots_when_requested() {
    let Ok(dir) = std::env::var("LOVELYSHELL_SCREENSHOT_DIR") else {
        return;
    };
    let out = Path::new(&dir);
    let _ = FontSet::default();

    let mut h = make_demo_harness("mist-dusk");
    save_snapshot_png(h.snapshot(), out.join("01_main_dark.png")).expect("save 01");

    h.app.set_theme("mist-frost");
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("02_main_light.png")).expect("save 02");

    h.app.set_theme("mist-dusk");
    h.app.set_sidebar_section(SidebarSection::Ai);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("03_sidebar_ai.png")).expect("save 03");

    h.app.set_sidebar_section(SidebarSection::Workspaces);
    h.app.open_command_palette();
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("04_command_palette.png")).expect("save 04");
    h.key(Key::Escape);

    h.app.open_settings(SettingsTab::Appearance);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("05_settings_appearance.png")).expect("save 05");
    h.key(Key::Escape);

    h.app.open_ai_inline(InlineAiMode::Generate);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("06_ai_inline.png")).expect("save 06");
    h.key(Key::Escape);

    h.app.open_search("ERROR");
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("07_search_bar.png")).expect("save 07");
    h.key(Key::Escape);

    h.app.open_gutter_menu_for_active();
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("08_gutter_menu.png")).expect("save 08");
}
