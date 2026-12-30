use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use lovely_config::*;
use regex::Regex;
use uuid::Uuid;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("lovelyshell-test-{prefix}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn paths(&self) -> AppPaths {
        AppPaths::from_root(&self.path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn paths_layout_and_ensure_dirs() {
    let dir = TempDirGuard::new("paths");
    let paths = dir.paths();
    paths.ensure_dirs().expect("ensure_dirs");
    assert!(paths.root().exists());
    assert!(paths.logs_dir().exists());
    assert_eq!(paths.config_file(), paths.root().join("config.toml"));
    assert_eq!(paths.session_file(), paths.root().join("session.json"));
    assert_eq!(paths.history_file(), paths.root().join("history.json"));
    assert_eq!(paths.snippets_file(), paths.root().join("snippets.json"));
    assert_eq!(paths.ssh_hosts_file(), paths.root().join("ssh_hosts.json"));
}

#[test]
fn default_config_toml_roundtrip_and_partial_defaults() {
    let mut cfg = AppConfig::default();
    assert_eq!(cfg.appearance.theme_id, "mist-dusk");
    assert_eq!(cfg.appearance.font_family, "Cascadia Mono");
    assert_eq!(cfg.appearance.cjk_font_family, "Microsoft YaHei UI");
    assert_eq!(cfg.appearance.ui_font_family, "Microsoft YaHei UI");
    assert!((cfg.appearance.font_size - 13.5).abs() < f32::EPSILON);
    assert!((cfg.appearance.line_height - 1.28).abs() < f32::EPSILON);
    assert_eq!(cfg.appearance.backdrop, BackdropMode::Mica);
    assert!(cfg.window.check_updates_on_startup);
    assert!(cfg.terminal.tui_passthrough_shortcuts);
    assert!(cfg.terminal.tui_enhance_contrast);
    let partial_tui: AppConfig = toml::from_str("[terminal]\nscrollback_lines = 5000\n").unwrap();
    assert!(partial_tui.terminal.tui_passthrough_shortcuts);
    assert!(partial_tui.terminal.tui_enhance_contrast);
    let disabled_tui: AppConfig = toml::from_str(
        "[terminal]\ntui_passthrough_shortcuts = false\ntui_enhance_contrast = false\n",
    )
    .unwrap();
    assert!(!disabled_tui.terminal.tui_passthrough_shortcuts);
    assert!(!disabled_tui.terminal.tui_enhance_contrast);
    assert!((cfg.appearance.window_opacity - 0.94).abs() < f32::EPSILON);
    assert_eq!(cfg.appearance.wallpaper.path, None);
    assert_eq!(cfg.appearance.wallpaper.scope, WallpaperScope::Window);
    assert_eq!(cfg.appearance.wallpaper.fit, WallpaperFit::Cover);
    assert!((cfg.appearance.wallpaper.opacity - 0.34).abs() < f32::EPSILON);
    assert!((cfg.appearance.wallpaper.blur - 0.0).abs() < f32::EPSILON);
    assert!(!cfg.appearance.wallpaper.is_active());
    assert_eq!(WallpaperScope::Window.label(), "整窗");
    assert_eq!(WallpaperScope::Terminal.label(), "仅终端");
    assert_eq!(WallpaperFit::Cover.label(), "填充");
    assert_eq!(WallpaperFit::Contain.label(), "适应");
    assert_eq!(WallpaperFit::Stretch.label(), "拉伸");
    assert_eq!(WallpaperFit::Tile.label(), "平铺");
    assert_eq!(cfg.terminal.prompt.style, PromptStyle::Powerline);
    assert!(cfg.terminal.prompt.show_git);
    assert!(cfg.terminal.prompt.show_duration);
    assert!(cfg.terminal.prompt.show_exit_code);
    assert!(!cfg.terminal.prompt.nerd_icons);
    assert_eq!(cfg.terminal.prompt.duration_threshold_ms, 500);
    assert_eq!(cfg.terminal.prompt.prefix, "");
    assert_eq!(PromptStyle::ALL.len(), 4);
    assert_eq!(PromptStyle::Powerline.label(), "彩块");
    assert_eq!(PromptStyle::Starship.label(), "简约");
    assert_eq!(PromptStyle::Minimal.label(), "极简");
    assert_eq!(PromptStyle::Off.label(), "原生");
    assert_eq!(AiProvider::ALL.len(), 3);
    assert_eq!(AiProvider::OpenAiCompatible.label(), "OpenAI 兼容");
    assert_eq!(AiProvider::AnthropicCompatible.label(), "Anthropic 兼容");
    assert_eq!(AiProvider::Ollama.label(), "Ollama");
    assert!(cfg.ai.auto_temperature);
    assert_eq!(
        AiConfig {
            provider: AiProvider::AnthropicCompatible,
            ..AiConfig::default()
        }
        .effective_base_url(),
        "https://api.anthropic.com"
    );

    // Every built-in log highlight pattern must compile cleanly.
    assert!(cfg.log_highlights.len() >= 7);
    for rule in &cfg.log_highlights {
        assert!(rule.is_valid(), "invalid built-in rule {}", rule.id);
        Regex::new(&rule.pattern).unwrap_or_else(|e| panic!("invalid regex {}: {e}", rule.id));
    }
    let broken_rule = LogHighlightRule {
        pattern: "[unclosed".into(),
        ..LogHighlightRule::default()
    };
    assert!(!broken_rule.is_valid());

    let serialized = toml::to_string_pretty(&cfg).expect("serialize default config");
    let roundtripped: AppConfig = toml::from_str(&serialized).expect("deserialize config");
    assert_eq!(cfg, roundtripped);

    // Partial TOML should fill all omitted fields from defaults.
    let partial = r#"
[appearance]
theme_id = "tokyo-night"
ui_font_family = "Sarasa UI SC"
window_opacity = 0.25
font_size = nan

[appearance.wallpaper]
path = "   "
scope = "terminal"
fit = "tile"
opacity = nan
blur = 99.0

[terminal.prompt]
style = "starship"
show_git = false
nerd_icons = true
duration_threshold_ms = 5

[window]
check_updates_on_startup = false

[ai]
provider = "ollama"
model = "qwen2.5-coder:7b"
"#;
    let mut parsed: AppConfig = toml::from_str(partial).expect("parse partial config");
    assert_eq!(parsed.appearance.theme_id, "tokyo-night");
    assert_eq!(parsed.appearance.font_family, "Cascadia Mono");
    assert_eq!(parsed.appearance.ui_font_family, "Sarasa UI SC");
    assert_eq!(parsed.appearance.wallpaper.scope, WallpaperScope::Terminal);
    assert_eq!(parsed.appearance.wallpaper.fit, WallpaperFit::Tile);
    assert!(!parsed.appearance.wallpaper.is_active());
    assert_eq!(parsed.ai.provider, AiProvider::Ollama);
    assert_eq!(parsed.ai.model, "qwen2.5-coder:7b");
    assert!(parsed.ai.auto_temperature);
    assert_eq!(parsed.ai.effective_base_url(), "http://127.0.0.1:11434");
    assert_eq!(cfg.ai.effective_base_url(), "https://api.openai.com/v1");

    // Anthropic provider + explicit auto_temperature = false + verbatim `#` base_url roundtrip.
    let anthropic_toml = r#"
[ai]
provider = "anthropic_compatible"
base_url = "https://api.kimi.com/coding/v1/messages#"
auto_temperature = false
temperature = 0.7
"#;
    let parsed_anth: AppConfig = toml::from_str(anthropic_toml).expect("parse anthropic config");
    assert_eq!(parsed_anth.ai.provider, AiProvider::AnthropicCompatible);
    assert!(!parsed_anth.ai.auto_temperature);
    assert_eq!(
        parsed_anth.ai.effective_base_url(),
        "https://api.kimi.com/coding/v1/messages#"
    );
    assert_eq!(parsed.terminal.scrollback_lines, 10_000);
    assert_eq!(parsed.terminal.prompt.style, PromptStyle::Starship);
    assert!(!parsed.terminal.prompt.show_git);
    assert!(parsed.terminal.prompt.show_duration);
    assert!(parsed.terminal.prompt.show_exit_code);
    assert!(parsed.terminal.prompt.nerd_icons);
    assert_eq!(parsed.terminal.prompt.duration_threshold_ms, 5);
    assert!(!parsed.window.check_updates_on_startup);
    assert_eq!(parsed.log_highlights.len(), default_log_highlight_rules().len());

    // HTTP error highlight rule matches explicit HTTP/status errors without false positives on plain numbers.
    let http_rule = cfg
        .log_highlights
        .iter()
        .find(|r| r.id == "log-http-err")
        .expect("http err rule")
        .compile()
        .expect("compile http err");
    assert!(http_rule.is_match("HTTP/1.1 404 Not Found"));
    assert!(http_rule.is_match("HTTP/2 503"));
    assert!(http_rule.is_match("status=500"));
    assert!(http_rule.is_match("status: 429"));
    assert!(!http_rule.is_match("src/main.rs:420:10"));
    assert!(!http_rule.is_match("elapsed 500 ms on port 443 (512 KB)"));

    // Sanitize should clamp out-of-range opacity, recover NaN floats, and normalize blank wallpaper path.
    parsed.sanitize();
    assert!((parsed.appearance.window_opacity - 0.70).abs() < f32::EPSILON);
    assert!((parsed.appearance.font_size - 13.5).abs() < f32::EPSILON);
    assert_eq!(parsed.appearance.wallpaper.path, None);
    assert!((parsed.appearance.wallpaper.opacity - 0.34).abs() < f32::EPSILON);
    assert!((parsed.appearance.wallpaper.blur - 24.0).abs() < f32::EPSILON);
    assert_eq!(parsed.terminal.prompt.duration_threshold_ms, 100);

    parsed.terminal.prompt.duration_threshold_ms = 999_999;
    parsed.sanitize();
    assert_eq!(parsed.terminal.prompt.duration_threshold_ms, 60_000);

    // Custom prompt prefix TOML roundtrip (`✦`, `小爱`, Nerd Font `\u{F07C}`) & sanitization.
    for sample in ["✦", "小爱", "\u{F07C}"] {
        let mut p_cfg = AppConfig::default();
        p_cfg.terminal.prompt.prefix = sample.into();
        let toml_str = toml::to_string_pretty(&p_cfg).expect("serialize prefix");
        let rt: AppConfig = toml::from_str(&toml_str).expect("deserialize prefix");
        assert_eq!(rt.terminal.prompt.prefix, sample);
    }

    let mut dirty_prefix_cfg = AppConfig::default();
    dirty_prefix_cfg.terminal.prompt.prefix = " \r\n\0\x1b✦\x1f小爱\x7f  ".into();
    dirty_prefix_cfg.sanitize();
    assert_eq!(dirty_prefix_cfg.terminal.prompt.prefix, "✦小爱");

    dirty_prefix_cfg.terminal.prompt.prefix = "🌸一二三四五六七八九十甲乙丙丁戊己庚辛".into();
    dirty_prefix_cfg.sanitize();
    assert_eq!(
        dirty_prefix_cfg.terminal.prompt.prefix.chars().count(),
        PromptConfig::MAX_PREFIX_CHARS
    );
    assert_eq!(
        dirty_prefix_cfg.terminal.prompt.prefix,
        "🌸一二三四五六七八九十甲乙丙丁戊"
    );

    parsed.appearance.wallpaper.path = Some("  C:\\Wallpapers\\mist.png  ".into());
    parsed.sanitize();
    assert_eq!(
        parsed.appearance.wallpaper.path.as_deref(),
        Some("C:\\Wallpapers\\mist.png")
    );
    assert!(parsed.appearance.wallpaper.is_active());

    // Profile merge & default selection priority (pwsh > powershell5 > cmd).
    cfg.merge_discovered_profiles(vec![
        ShellProfile {
            id: "cmd".into(),
            name: "命令提示符".into(),
            shell_kind: ShellKind::Cmd,
            program: "cmd.exe".into(),
            ..ShellProfile::default()
        },
        ShellProfile {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
            program: "pwsh.exe".into(),
            ..ShellProfile::default()
        },
    ]);
    assert_eq!(cfg.default_profile_id.as_deref(), Some("pwsh"));
    assert!(!cfg.profiles.iter().find(|p| p.id == "cmd").unwrap().shell_integration);
    assert!(cfg.profiles.iter().find(|p| p.id == "pwsh").unwrap().shell_integration);
}

#[test]
fn themes_and_color_helpers() {
    let themes = builtin_themes();
    assert_eq!(themes.len(), 7);

    let dusk = resolve_theme("mist-dusk");
    assert_eq!(dusk.name, "薄雾暮色");
    assert!(dusk.is_dark);

    let frost = resolve_theme("薄雾晨霜");
    assert_eq!(frost.id, "mist-frost");
    assert!(!frost.is_dark);

    // Unknown theme falls back to default dark mist-dusk.
    assert_eq!(resolve_theme("non-existent").id, DEFAULT_THEME_ID);
    assert_eq!(resolve_theme("TOKYO-NIGHT").id, "tokyo-night");
    assert!(!resolve_theme("catppuccin-latte").is_dark);

    // Hex parsing & formatting (including non-ASCII UTF-8 safety).
    let c3 = ColorRgb::from_hex("#abc").expect("3-digit hex");
    assert_eq!(c3, ColorRgb::new(0xAA, 0xBB, 0xCC));
    assert_eq!(c3.to_hex(), "#AABBCC");

    let c8 = ColorRgba::from_hex("#6EA8FE80").expect("8-digit hex");
    assert_eq!(c8, ColorRgba::new(0x6E, 0xA8, 0xFE, 0x80));
    assert_eq!(c8.to_hex(), "#6EA8FE80");
    assert!(ColorRgba::from_hex("#12345").is_err());
    assert!(ColorRgb::from_hex("红色").is_err());
    assert!(ColorRgba::from_hex("a红色b").is_err());

    // Blend & xterm 256 resolution.
    let mid = ColorRgb::new(0, 0, 0).blend(ColorRgb::new(100, 200, 50), 0.5);
    assert_eq!(mid, ColorRgb::new(50, 100, 25));
    assert_eq!(dusk.ansi.resolve_256(1), dusk.ansi.red);
    assert_eq!(dusk.ansi.resolve_256(196), ColorRgb::new(0xFF, 0x00, 0x00));
    assert_eq!(dusk.ansi.resolve_256(232), ColorRgb::new(8, 8, 8));
}

#[test]
fn keybindings_parse_match_and_override() {
    let cases = [
        ("Ctrl+Shift+P", Modifiers::CTRL_SHIFT, KeyCode::Letter('P')),
        ("Ctrl+`", Modifiers::CTRL, KeyCode::Backtick),
        ("Alt+Shift+Plus", Modifiers::ALT_SHIFT, KeyCode::Plus),
        ("Alt+Shift++", Modifiers::ALT_SHIFT, KeyCode::Plus),
        ("Alt+Shift+Minus", Modifiers::ALT_SHIFT, KeyCode::Minus),
        ("Ctrl+,", Modifiers::CTRL, KeyCode::Comma),
        ("Ctrl+Tab", Modifiers::CTRL, KeyCode::Tab),
        ("Ctrl+Shift+Tab", Modifiers::CTRL_SHIFT, KeyCode::Tab),
        ("Ctrl+1", Modifiers::CTRL, KeyCode::Digit(1)),
        ("Ctrl+9", Modifiers::CTRL, KeyCode::Digit(9)),
        ("Ctrl+Up", Modifiers::CTRL, KeyCode::Up),
        ("F12", Modifiers::NONE, KeyCode::F(12)),
    ];
    for (raw, expected_mods, expected_key) in cases {
        let parsed = KeyChord::parse(raw).unwrap_or_else(|e| panic!("failed {raw}: {e}"));
        assert_eq!(parsed.modifiers, expected_mods, "mods for {raw}");
        assert_eq!(parsed.key, expected_key, "key for {raw}");
        let formatted = parsed.to_string();
        let reparsed = KeyChord::parse(&formatted).expect("round-trip parse");
        assert_eq!(parsed, reparsed);
    }

    assert!(KeyChord::parse("").is_err());
    assert!(KeyChord::parse("Ctrl+UnknownKey").is_err());

    // Defaults match §6 shortcuts & ergonomic alias.
    let defaults = KeybindingMap::defaults();
    assert_eq!(
        defaults.match_chord(&KeyChord::parse("Ctrl+Shift+P").unwrap()),
        Some(KeyAction::OpenCommandPalette)
    );
    assert_eq!(
        defaults.match_chord(&KeyChord::parse("Ctrl+`").unwrap()),
        Some(KeyAction::ToggleQuake)
    );
    assert_eq!(
        defaults.match_chord(&KeyChord::parse("Alt+Shift+=").unwrap()),
        Some(KeyAction::SplitHorizontal)
    );
    assert_eq!(KeyAction::SwitchTab3.tab_index(), Some(2));
    assert_eq!(KeyAction::switch_tab(9), Some(KeyAction::SwitchTab9));

    for &action in KeyAction::ALL {
        assert!(!action.label().is_empty());
    }

    // User overrides: rebind OpenSearch to Ctrl+F, disable ToggleBroadcast.
    let custom = KeybindingMap::from_overrides(&[
        KeybindingEntry::new(KeyAction::OpenSearch, "Ctrl+F"),
        KeybindingEntry {
            action: KeyAction::ToggleBroadcast,
            keys: String::new(),
            enabled: false,
        },
    ]);
    assert_eq!(
        custom.match_chord(&KeyChord::parse("Ctrl+F").unwrap()),
        Some(KeyAction::OpenSearch)
    );
    assert_eq!(custom.match_chord(&KeyChord::parse("Ctrl+Shift+F").unwrap()), None);
    assert_eq!(custom.shortcut_for(KeyAction::ToggleBroadcast), None);
}

#[test]
fn config_manager_atomic_save_and_hot_reload_watcher() {
    let dir = TempDirGuard::new("watcher");
    let paths = dir.paths();

    let mut mgr = ConfigManager::load_or_init(paths.clone()).expect("init config manager");
    assert!(paths.config_file().exists());

    let wakeups = Arc::new(AtomicUsize::new(0));
    let wakeups_clone = Arc::clone(&wakeups);
    let rx = mgr
        .start_watching(Some(Arc::new(move || {
            wakeups_clone.fetch_add(1, Ordering::SeqCst);
        })))
        .expect("start watcher");

    // Self-write should be persisted atomically and suppressed by the watcher.
    mgr.update_and_save(|cfg| {
        cfg.appearance.theme_id = "nord".into();
        cfg.appearance.font_size = 15.0;
    })
    .expect("update_and_save");
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());

    // Wait past the timestamp suppression window, re-write identical saved bytes (simulating a
    // late NTFS notification), and confirm content-based suppression drops the spurious echo.
    std::thread::sleep(Duration::from_millis(520));
    let same_content = std::fs::read_to_string(paths.config_file()).expect("read saved config");
    write_atomic(&paths.config_file(), same_content.as_bytes()).expect("rewrite identical");
    assert!(rx.recv_timeout(Duration::from_millis(350)).is_err());

    // Writing genuinely different TOML externally must reload immediately.
    let external_toml = r#"
[appearance]
theme_id = "rose-pine"
font_size = 16.0
window_opacity = 0.88
"#;
    write_atomic(&paths.config_file(), external_toml.as_bytes()).expect("external atomic write");

    let evt = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("expected hot-reload event");
    match evt {
        ConfigEvent::Reloaded(cfg) => {
            assert_eq!(cfg.appearance.theme_id, "rose-pine");
            assert!((cfg.appearance.font_size - 16.0).abs() < f32::EPSILON);
            assert!((cfg.appearance.window_opacity - 0.88).abs() < f32::EPSILON);
            mgr.apply_reloaded(cfg);
        }
        ConfigEvent::Error(err) => panic!("unexpected reload error: {err}"),
    }
    let wakeup_deadline = std::time::Instant::now() + Duration::from_secs(1);
    while wakeups.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < wakeup_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(wakeups.load(Ordering::SeqCst) >= 1);
    assert_eq!(mgr.config().appearance.theme_id, "rose-pine");

    // Writing broken TOML externally should emit ConfigEvent::Error without panicking.
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(paths.config_file(), "not valid toml = [").expect("write broken toml");
    let err_evt = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("expected error event");
    assert!(matches!(err_evt, ConfigEvent::Error(_)));
}

#[test]
fn session_history_snippets_and_ssh_stores() {
    let dir = TempDirGuard::new("stores");
    let paths = dir.paths();
    paths.ensure_dirs().expect("ensure dirs");

    // SessionStore round-trip with recursive split tree.
    let p1 = Uuid::new_v4();
    let p2 = Uuid::new_v4();
    let tab_id = Uuid::new_v4();
    let ws_id = Uuid::new_v4();
    let session = SessionState {
        version: 1,
        workspaces: vec![WorkspaceState {
            id: ws_id,
            name: "默认工作区".into(),
            tabs: vec![TabState {
                id: tab_id,
                title: "PowerShell 7".into(),
                custom_title: None,
                pinned: true,
                split_root: SplitNodeState::Split {
                    axis: SplitAxisState::Horizontal,
                    ratio: 0.55,
                    first: Box::new(SplitNodeState::Leaf {
                        pane_id: p1,
                        profile_id: "pwsh".into(),
                        cwd: Some("E:\\LovelyShell".into()),
                        title: Some("cargo".into()),
                    }),
                    second: Box::new(SplitNodeState::Leaf {
                        pane_id: p2,
                        profile_id: "wsl-ubuntu".into(),
                        cwd: Some("/home/dev".into()),
                        title: None,
                    }),
                },
                active_pane_id: p1,
            }],
            active_tab_id: Some(tab_id),
        }],
        active_workspace_id: Some(ws_id),
        sidebar_visible: true,
        sidebar_width: 240.0,
        saved_at: chrono::Utc::now(),
    };
    SessionStore::save(&paths, &session).expect("save session");
    let loaded = SessionStore::load(&paths).expect("load session").expect("some session");
    assert_eq!(loaded.workspaces.len(), 1);
    assert_eq!(loaded.workspaces[0].tabs[0].active_pane_id, p1);
    SessionStore::clear(&paths).expect("clear session");
    assert!(SessionStore::load(&paths).expect("reload cleared").is_none());

    // HistoryStore: dedup, cap, fuzzy search, persistence.
    let mut history = HistoryStore::load_with_cap(&paths, 10).expect("load history");
    for i in 0..12 {
        history.record(format!("cmd-{i}"), Some("E:\\Work".into()), "pwsh", Some(0), Some(42));
    }
    assert_eq!(history.entries().len(), 10);
    history.record("cargo check --workspace", Some("E:\\LovelyShell".into()), "pwsh", Some(0), Some(1200));
    history.record("cargo check --workspace", Some("E:\\LovelyShell".into()), "pwsh", Some(0), Some(800));
    assert_eq!(history.entries()[0].command, "cargo check --workspace");
    assert_eq!(history.entries()[0].run_count, 2);
    assert_eq!(history.entries()[0].duration_ms, Some(800));

    let hits = history.search("ccw", 5);
    assert!(!hits.is_empty());
    assert_eq!(hits[0].command, "cargo check --workspace");
    history.save().expect("save history");
    let reloaded_history = HistoryStore::load(&paths).expect("reload history");
    assert_eq!(reloaded_history.entries()[0].command, "cargo check --workspace");

    // SnippetStore: CRUD, tags, search, persistence.
    let mut snippets = SnippetStore::load(&paths).expect("load snippets");
    let mut s1 = SnippetEntry::new("清理构建", "cargo clean");
    s1.tags = vec!["rust".into(), "build".into()];
    let s1_id = s1.id;
    snippets.add(s1);
    let mut s2 = SnippetEntry::new("查看端口", "netstat -ano");
    s2.tags = vec!["network".into()];
    snippets.add(s2);
    assert_eq!(snippets.all_tags(), vec!["build", "network", "rust"]);
    assert_eq!(snippets.search("clean", Some("rust")).len(), 1);
    assert_eq!(snippets.search("clean", Some("network")).len(), 0);
    snippets.save().expect("save snippets");
    let mut reloaded_snippets = SnippetStore::load(&paths).expect("reload snippets");
    assert_eq!(reloaded_snippets.entries().len(), 2);
    assert!(reloaded_snippets.remove(s1_id));
    assert_eq!(reloaded_snippets.entries().len(), 1);

    // SshStore: CRUD, args builder, merge with discovered ~/.ssh/config entries.
    let mut ssh = SshStore::load(&paths).expect("load ssh");
    ssh.upsert(SshHostEntry {
        id: "prod-1".into(),
        alias: "prod-api".into(),
        host_name: "10.0.0.10".into(),
        user: Some("deploy".into()),
        port: 2222,
        identity_file: Some("C:\\Users\\me\\.ssh\\id_ed25519".into()),
        favorite: true,
        ..SshHostEntry::default()
    });
    assert_eq!(
        ssh.custom_hosts()[0].build_ssh_args(),
        vec!["-p", "2222", "-i", "C:\\Users\\me\\.ssh\\id_ed25519", "deploy@10.0.0.10"]
    );
    ssh.save().expect("save ssh");
    let reloaded_ssh = SshStore::load(&paths).expect("reload ssh");
    let merged = reloaded_ssh.merged_with_discovered(&[
        SshHostEntry {
            id: "cfg-prod".into(),
            alias: "PROD-API".into(), // duplicate alias -> overridden by custom
            host_name: "10.0.0.99".into(),
            from_ssh_config: true,
            ..SshHostEntry::default()
        },
        SshHostEntry {
            id: "cfg-dev".into(),
            alias: "alpha-dev".into(),
            host_name: "10.0.0.20".into(),
            from_ssh_config: true,
            ..SshHostEntry::default()
        },
    ]);
    assert_eq!(merged.len(), 2);
    // Favorite custom host comes first and keeps custom host_name.
    assert_eq!(merged[0].alias, "prod-api");
    assert_eq!(merged[0].host_name, "10.0.0.10");
    assert_eq!(merged[1].alias, "alpha-dev");
    assert_eq!(merged[1].build_ssh_args(), vec!["alpha-dev"]);
}
