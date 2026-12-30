use std::time::Duration;

use chrono::Utc;
use cpui::{App, Key, Rect, Ui};
use cpui_test::{Harness, Role, Setup};
use lovely_ai::{ChatMessage, InlineAiMode};
use lovely_config::{AppConfig, HistoryEntry, ShellKind, SnippetEntry, SshHostEntry};
use lovely_term::{GitStatusInfo, GutterCommandMark, GutterCommandStatus, PaneId};
use lovely_ui::inline_overlays::{
    render_ai_inline_overlay, render_ai_inline_overlay_in_rect, render_gutter_menu,
    render_search_bar, render_toast, render_update_modal,
};
use lovely_ui::model::{
    GutterMenuState, InlineAiOverlayState, LastCommandStatus, OverlayAction, ProfileSummary,
    SearchOverlayState, SidebarAction, SidebarSection, SidebarTabSummary, SidebarUiState,
    SidebarView, StatusbarAction, StatusbarVersionBadge, StatusbarView, TabStatusDot,
    TitlebarAction, TitlebarView, ToastState, ToastTone, UpdateModalAction, UpdateModalPhase,
    UpdateModalState, WorkspaceSummary,
};
use lovely_ui::sidebar::{
    SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, render_sidebar_with_metrics,
};
use lovely_ui::statusbar::{render_statusbar, render_statusbar_with_version};
use lovely_ui::theme_bridge::UiTokens;
use lovely_ui::titlebar::{TitlebarUiState, render_titlebar};
use lovely_win::SystemMetrics;
use uuid::Uuid;

fn dark_tokens() -> UiTokens {
    let mut cfg = AppConfig::default();
    cfg.appearance.theme_id = "mist-dusk".into();
    UiTokens::from_config(&cfg)
}

fn light_tokens() -> UiTokens {
    let mut cfg = AppConfig::default();
    cfg.appearance.theme_id = "mist-frost".into();
    UiTokens::from_config(&cfg)
}

fn sample_profiles() -> Vec<ProfileSummary> {
    vec![
        ProfileSummary {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
        },
        ProfileSummary {
            id: "wsl-ubuntu".into(),
            name: "WSL · Ubuntu".into(),
            shell_kind: ShellKind::Wsl,
        },
        ProfileSummary {
            id: "cmd".into(),
            name: "命令提示符".into(),
            shell_kind: ShellKind::Cmd,
        },
    ]
}

// ---------------------------------------------------------------------------
// 1. Titlebar Tests
// ---------------------------------------------------------------------------

struct TitlebarTestApp {
    view: TitlebarView,
    state: TitlebarUiState,
    tokens: UiTokens,
    actions: Vec<TitlebarAction>,
}

impl App for TitlebarTestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                let emitted = render_titlebar(ui, &self.view, &mut self.state, &self.tokens);
                self.actions.extend(emitted);
                ui.column().fill().children(|_| {});
            });
    }
}

#[test]
fn cpui_test_titlebar_actions_dropdowns_and_themes() {
    let ws1 = Uuid::new_v4();
    let ws2 = Uuid::new_v4();
    let tokens = dark_tokens();
    let app = TitlebarTestApp {
        view: TitlebarView {
            sidebar_visible: true,
            workspaces: vec![
                WorkspaceSummary {
                    id: ws1,
                    name: "默认".into(),
                    tab_count: 2,
                    active: true,
                },
                WorkspaceSummary {
                    id: ws2,
                    name: "后端服务".into(),
                    tab_count: 1,
                    active: false,
                },
            ],
            active_workspace_name: "默认".into(),
            active_title: "PowerShell 7 · LovelyShell".into(),
            profiles: sample_profiles(),
            broadcast_active: true,
            zoom_active: true,
            window_maximized: false,
            show_window_controls: true,
        },
        state: TitlebarUiState::default(),
        tokens,
        actions: Vec::new(),
    };

    let mut h = Harness::with(
        Setup::new()
            .size(1100, 480)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();
    let assert_mascot_rendered = |snap: &cpui::Snapshot| {
        assert!(!snap.pixels.is_empty());
        let w = snap.width as usize;
        let mut distinct = std::collections::HashSet::new();
        for y in 6..28 {
            for x in 8..32 {
                distinct.insert(snap.pixels[y * w + x]);
            }
        }
        assert!(
            distinct.len() > 16,
            "top-left 22x22 mascot icon region must contain rich non-uniform mascot pixels, found only {}",
            distinct.len()
        );
    };
    assert_mascot_rendered(h.snapshot());
    assert!(h.find(Role::Image, "LovelyShell").is_some());

    // Toolbar icon buttons
    h.click(Role::Button, "侧边栏");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::ToggleSidebar));

    h.click(Role::Button, "命令面板");
    assert_eq!(
        h.app.actions.last(),
        Some(&TitlebarAction::OpenCommandPalette)
    );

    h.click(Role::Button, "AI 命令");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::OpenAiInline));

    h.click(Role::Button, "左右分屏");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::SplitHorizontal));

    h.click(Role::Button, "上下分屏");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::SplitVertical));

    h.click(Role::Button, "设置");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::OpenSettings));

    // Window control buttons (minimize, maximize_button, close)
    h.click(Role::Button, "最小化");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::MinimizeWindow));

    h.click(Role::Button, "最大化");
    assert_eq!(
        h.app.actions.last(),
        Some(&TitlebarAction::ToggleMaximizeWindow)
    );

    h.click(Role::Button, "关闭");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::CloseWindow));

    // Open workspace dropdown via pill label, then dismiss with Escape
    let ws_el = h.get(Role::Label, "默认");
    h.click_at(ws_el.center());
    assert!(h.app.state.workspace_menu_open);

    // Switch to ws2 inside dropdown
    let ws2_el = h.get(Role::Label, "后端服务");
    h.click_at(ws2_el.center());
    assert_eq!(
        h.app.actions.last(),
        Some(&TitlebarAction::SwitchWorkspace(ws2))
    );
    assert!(!h.app.state.workspace_menu_open);

    // Re-open workspace dropdown, create a new workspace inline, and verify action
    let ws_el = h.get(Role::Label, "默认");
    h.click_at(ws_el.center());
    assert!(h.app.state.workspace_menu_open);
    let add_ws = h.get(Role::Label, "新建工作区");
    h.click_at(add_ws.center());
    assert!(h.app.state.creating_workspace);
    h.app.state.new_workspace_name = "前端调试".into();
    h.frame();
    h.click(Role::Button, "创建");
    assert_eq!(
        h.app.actions.last(),
        Some(&TitlebarAction::CreateWorkspace("前端调试".into()))
    );
    assert!(!h.app.state.workspace_menu_open);

    // Re-open workspace dropdown and dismiss with Escape
    let ws_el = h.get(Role::Label, "默认");
    h.click_at(ws_el.center());
    assert!(h.app.state.workspace_menu_open);
    h.key(Key::Escape);
    assert!(!h.app.state.workspace_menu_open);

    // New tab `+` button
    h.click(Role::Button, "新建标签");
    assert_eq!(h.app.actions.last(), Some(&TitlebarAction::NewTab(None)));

    // Open profile picker dropdown and click a profile
    h.click(Role::Button, "选择终端");
    assert!(h.app.state.profile_menu_open);
    let pwsh_el = h.get(Role::Label, "PowerShell 7");
    h.click_at(pwsh_el.center());
    assert_eq!(
        h.app.actions.last(),
        Some(&TitlebarAction::NewTab(Some("pwsh".into())))
    );
    assert!(!h.app.state.profile_menu_open);

    // Re-open profile picker and verify clicking outside closes it
    h.click(Role::Button, "选择终端");
    assert!(h.app.state.profile_menu_open);
    h.click_at((600.0, 320.0));
    assert!(!h.app.state.profile_menu_open);

    // Switch to light theme (薄雾晨霜) and verify clean render including mascot icon
    h.app.tokens = light_tokens();
    h.app.view.window_maximized = true;
    h.frame();
    assert_mascot_rendered(h.snapshot());
}

// ---------------------------------------------------------------------------
// 2. Sidebar Tests (All 5 Sections + Dark/Light + Drag Resize)
// ---------------------------------------------------------------------------

struct SidebarTestApp {
    width: f32,
    workspaces: Vec<WorkspaceSummary>,
    active_ws: Uuid,
    tabs: Vec<SidebarTabSummary>,
    profiles: Vec<ProfileSummary>,
    snippets: Vec<SnippetEntry>,
    snippet_tags: Vec<String>,
    history: Vec<HistoryEntry>,
    ssh_hosts: Vec<SshHostEntry>,
    ai_messages: Vec<ChatMessage>,
    ai_streaming: bool,
    ai_include_context: bool,
    state: SidebarUiState,
    system_metrics: Option<SystemMetrics>,
    tokens: UiTokens,
    actions: Vec<SidebarAction>,
}

impl App for SidebarTestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        let view = SidebarView {
            width: self.width,
            workspaces: &self.workspaces,
            active_workspace_id: Some(self.active_ws),
            tabs: &self.tabs,
            profiles: &self.profiles,
            snippets: &self.snippets,
            snippet_tags: &self.snippet_tags,
            history: &self.history,
            ssh_hosts: &self.ssh_hosts,
            ai_messages: &self.ai_messages,
            ai_streaming: self.ai_streaming,
            ai_include_context: self.ai_include_context,
            ai_model_name: "gpt-4o-mini",
            ai_error: None,
        };
        ui.row()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                let emitted = render_sidebar_with_metrics(
                    ui,
                    &view,
                    &mut self.state,
                    &self.tokens,
                    self.system_metrics,
                );
                for act in emitted {
                    if let SidebarAction::ResizeWidth(w) = act {
                        self.width = w;
                    }
                    self.actions.push(act);
                }
                ui.column().fill().children(|_| {});
            });
    }
}

#[test]
fn cpui_test_sidebar_all_five_sections_and_resize() {
    let ws1 = Uuid::new_v4();
    let ws2 = Uuid::new_v4();
    let tab1 = Uuid::new_v4();
    let tab2 = Uuid::new_v4();
    let snip_id = Uuid::new_v4();
    let hist_id = Uuid::new_v4();

    let mut snip = SnippetEntry::new("清理构建", "cargo clean && cargo check");
    snip.id = snip_id;
    snip.tags = vec!["rust".into()];

    let app = SidebarTestApp {
        width: 232.0,
        workspaces: vec![
            WorkspaceSummary {
                id: ws1,
                name: "主项目".into(),
                tab_count: 2,
                active: true,
            },
            WorkspaceSummary {
                id: ws2,
                name: "运维".into(),
                tab_count: 0,
                active: false,
            },
        ],
        active_ws: ws1,
        tabs: vec![
            SidebarTabSummary {
                id: tab1,
                title: "PowerShell 7".into(),
                cwd_short: Some("E:\\LovelyShell".into()),
                shell_kind: ShellKind::Pwsh,
                active: true,
                pinned: true,
                pane_count: 2,
                status: TabStatusDot::Success,
                has_unread_bell: false,
            },
            SidebarTabSummary {
                id: tab2,
                title: "WSL · Ubuntu".into(),
                cwd_short: Some("~/workspace".into()),
                shell_kind: ShellKind::Wsl,
                active: false,
                pinned: false,
                pane_count: 1,
                status: TabStatusDot::Running,
                has_unread_bell: false,
            },
        ],
        profiles: sample_profiles(),
        snippets: vec![snip],
        snippet_tags: vec!["rust".into()],
        history: vec![HistoryEntry {
            id: hist_id,
            command: "cargo test --workspace".into(),
            cwd: Some("E:\\LovelyShell".into()),
            shell: "PowerShell 7".into(),
            exit_code: Some(0),
            duration_ms: Some(1240),
            timestamp: Utc::now(),
            run_count: 3,
        }],
        ssh_hosts: vec![
            SshHostEntry {
                id: "ssh-config-prod".into(),
                alias: "prod-api".into(),
                host_name: "10.0.0.12".into(),
                user: Some("deploy".into()),
                port: 2222,
                from_ssh_config: true,
                ..SshHostEntry::default()
            },
            SshHostEntry {
                id: "custom-dev".into(),
                alias: "dev-box".into(),
                host_name: "192.168.1.20".into(),
                user: Some("root".into()),
                port: 22,
                from_ssh_config: false,
                ..SshHostEntry::default()
            },
        ],
        ai_messages: vec![
            ChatMessage::user("列出大文件"),
            ChatMessage::assistant("使用以下命令按大小排序：\n```powershell\nGet-ChildItem | Sort-Object Length -Descending\n```"),
        ],
        ai_streaming: false,
        ai_include_context: true,
        state: SidebarUiState::default(),
        system_metrics: Some(SystemMetrics {
            cpu_percent: 24.0,
            mem_percent: 52.0,
            mem_used_gb: 16.6,
            mem_total_gb: 32.0,
        }),
        tokens: dark_tokens(),
        actions: Vec::new(),
    };

    let mut h = Harness::with(
        Setup::new()
            .size(960, 680)
            .theme(dark_tokens().to_cpui_theme())
            .motion(false),
        app,
    );

    // Render all 5 sections in both dark (薄雾暮色) and light (薄雾晨霜) themes
    for tokens in [dark_tokens(), light_tokens()] {
        h.app.tokens = tokens;
        for &section in SidebarSection::ALL {
            h.app.state.section = section;
            h.frame();
            assert!(!h.snapshot().pixels.is_empty());
            if section == SidebarSection::Workspaces {
                // Duplicate bottom 新建标签 button is removed; CPU / 内存 strip is rendered cleanly.
                assert!(h.find(Role::Button, "新建标签").is_none());
                assert!(h.find(Role::Label, "CPU").is_some());
                assert!(h.find(Role::Label, "内存").is_some());
                assert!(h.find(Role::Label, "24%").is_some());
                assert!(h.find(Role::Label, "52%").is_some());
            }
        }
    }

    // Back to dark Workspaces: verify high-threshold warning/error metrics also render cleanly.
    h.app.tokens = dark_tokens();
    h.app.state.section = SidebarSection::Workspaces;
    h.app.system_metrics = Some(SystemMetrics {
        cpu_percent: 93.0,
        mem_percent: 81.0,
        mem_used_gb: 25.9,
        mem_total_gb: 32.0,
    });
    h.frame();
    assert!(h.find(Role::Label, "93%").is_some());
    assert!(h.find(Role::Label, "81%").is_some());

    // Snippets section: run + inline create form
    h.app.state.section = SidebarSection::Snippets;
    h.frame();
    h.click(Role::Button, "执行");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::SnippetRun(cmd)) if cmd == "cargo clean && cargo check"
    ));
    h.click(Role::Button, "新建片段");
    assert!(h.app.state.snippet_draft.is_some());
    if let Some(ref mut draft) = h.app.state.snippet_draft {
        draft.name = "检查日志".into();
        draft.command = "Get-Content app.log -Tail 50".into();
        draft.tags_csv = "运维，日志, 运维".into();
    }
    h.frame();
    h.click(Role::Button, "保存");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::SnippetSave(entry))
            if entry.name == "检查日志" && entry.tags == vec!["运维", "日志"]
    ));
    assert!(h.app.state.snippet_draft.is_none());

    // History section: clear history
    h.app.state.section = SidebarSection::History;
    h.frame();
    h.click(Role::Button, "清空");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::HistoryClear)
    ));

    // SSH section: connect action + inline create custom host
    h.app.state.section = SidebarSection::Ssh;
    h.frame();
    let connect_btns = h.all(Role::Button);
    let play_btn = connect_btns
        .iter()
        .find(|el| el.name() == Some("连接"))
        .expect("SSH connect button");
    h.click_at(play_btn.center());
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::SshConnect(entry)) if entry.alias == "prod-api"
    ));
    h.click(Role::Button, "新建主机");
    if let Some(ref mut draft) = h.app.state.ssh_draft {
        draft.alias = "测试机".into();
        draft.host_name = "10.1.2.3".into();
        draft.user = "ubuntu".into();
        draft.port_str = "2202".into();
    }
    h.frame();
    h.click(Role::Button, "保存");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::SshSave(host))
            if host.alias == "测试机" && host.port == 2202 && !host.from_ssh_config
    ));

    // AI section: code block copy / execute + send prompt + streaming stop
    h.app.state.section = SidebarSection::Ai;
    h.frame();
    h.click(Role::Button, "复制");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::AiCodeCopy(code)) if code.contains("Get-ChildItem")
    ));
    h.click(Role::Button, "执行");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::AiCodeRun(code)) if code.contains("Get-ChildItem")
    ));

    h.app.state.ai_input = "查看端口占用".into();
    h.frame();
    h.click(Role::Button, "发送");
    assert!(matches!(
        h.app.actions.last(),
        Some(SidebarAction::AiSend(p)) if p == "查看端口占用"
    ));
    assert!(h.app.state.ai_input.is_empty());

    h.app.ai_streaming = true;
    h.frame();
    h.click(Role::Button, "停止");
    assert!(matches!(h.app.actions.last(), Some(SidebarAction::AiCancel)));

    // Sidebar drag resize handle clamped within 180..=360
    h.app.ai_streaming = false;
    h.app.width = 232.0;
    h.frame();
    h.drag_at((233.5, 240.0), (310.0, 240.0));
    assert!(h.app.width >= 300.0 && h.app.width <= SIDEBAR_MAX_WIDTH);

    h.drag_at((h.app.width + 1.5, 240.0), (80.0, 240.0));
    assert!((h.app.width - SIDEBAR_MIN_WIDTH).abs() < 1.0);
}

// ---------------------------------------------------------------------------
// 3. Statusbar Tests
// ---------------------------------------------------------------------------

struct StatusbarTestApp {
    view: StatusbarView,
    tokens: UiTokens,
    actions: Vec<StatusbarAction>,
}

impl App for StatusbarTestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.column().fill().children(|_| {});
                let emitted = render_statusbar(ui, &self.view, &self.tokens);
                self.actions.extend(emitted);
            });
    }
}

#[test]
fn cpui_test_statusbar_cwd_git_and_error_diagnose() {
    let tokens = dark_tokens();
    let cwd = r"E:\LovelyShell\项目文档\测试目录\非常长的路径名称用来验证安全截断";
    let app = StatusbarTestApp {
        view: StatusbarView {
            cwd: Some(cwd.into()),
            git: Some(GitStatusInfo {
                branch: "main".into(),
                dirty: true,
                staged: 1,
                unstaged: 2,
                untracked: 0,
                ahead: 1,
                behind: 0,
            }),
            profile_id: "pwsh".into(),
            profile_name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
            profiles: sample_profiles(),
            last_command: Some(LastCommandStatus {
                command_id: 42,
                command_text: "cargo build".into(),
                running: false,
                exit_code: Some(1),
                duration_ms: Some(2100),
            }),
            broadcast_active: true,
            zoom_active: true,
            log_highlight_active: true,
            cols: 120,
            rows: 36,
            encoding: "UTF-8".into(),
            toast_text: None,
        },
        tokens,
        actions: Vec::new(),
    };

    let mut h = Harness::with(
        Setup::new()
            .size(1024, 300)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();
    assert!(!h.snapshot().pixels.is_empty());

    // Left-click CWD -> CopyCwd; right-click CWD -> RevealCwdInExplorer
    let cwd_el = h
        .all(Role::Label)
        .into_iter()
        .find(|el| el.name().is_some_and(|n| n.contains("测试目录")))
        .expect("shortened CWD label");
    h.click_at(cwd_el.center());
    assert_eq!(
        h.app.actions.last(),
        Some(&StatusbarAction::CopyCwd(cwd.into()))
    );

    h.secondary_click_at(cwd_el.center());
    assert_eq!(
        h.app.actions.last(),
        Some(&StatusbarAction::RevealCwdInExplorer(cwd.into()))
    );

    // Click failed command pill -> DiagnoseLastError(42)
    let diag_el = h.get(Role::Label, "1 · 2.1s");
    h.click_at(diag_el.center());
    assert_eq!(
        h.app.actions.last(),
        Some(&StatusbarAction::DiagnoseLastError(42))
    );

    // Broadcast & zoom badges
    let bcast_el = h.get(Role::Label, "广播中");
    h.click_at(bcast_el.center());
    assert_eq!(
        h.app.actions.last(),
        Some(&StatusbarAction::ToggleBroadcast)
    );

    let zoom_el = h.get(Role::Label, "缩放中");
    h.click_at(zoom_el.center());
    assert_eq!(h.app.actions.last(), Some(&StatusbarAction::ToggleZoom));
}

// ---------------------------------------------------------------------------
// 4. Inline Overlays Tests (Search, Ctrl+K AI, Gutter Menu, Toast)
// ---------------------------------------------------------------------------

struct OverlaysTestApp {
    search: SearchOverlayState,
    ai_inline: InlineAiOverlayState,
    gutter: GutterMenuState,
    toast: Option<ToastState>,
    tokens: UiTokens,
    actions: Vec<OverlayAction>,
}

impl App for OverlaysTestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.text("终端内容区");
            });

        self.actions
            .extend(render_search_bar(ui, &mut self.search, &self.tokens));
        self.actions
            .extend(render_ai_inline_overlay(ui, &mut self.ai_inline, &self.tokens));
        let gutter_acts = render_gutter_menu(ui, &self.gutter, &self.tokens);
        if gutter_acts.contains(&OverlayAction::GutterClose) {
            self.gutter.close();
        }
        self.actions.extend(gutter_acts);
        if let Some(ref toast) = self.toast {
            render_toast(ui, toast, &self.tokens);
        }
    }
}

#[test]
fn cpui_test_inline_overlays_search_ai_gutter_and_toast() {
    let tokens = dark_tokens();
    let pane_id = PaneId::new();

    let mut search = SearchOverlayState::default();
    search.open();
    search.match_count = 14;
    search.current_match = 1;

    let app = OverlaysTestApp {
        search,
        ai_inline: InlineAiOverlayState::default(),
        gutter: GutterMenuState::default(),
        toast: Some(ToastState::show(
            "已复制到剪贴板",
            ToastTone::Success,
            Duration::from_secs(5),
        )),
        tokens,
        actions: Vec::new(),
    };

    let mut h = Harness::with(
        Setup::new()
            .size(1024, 640)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();
    assert!(!h.snapshot().pixels.is_empty());

    // 1) Search pill: toggle regex & case, next/prev, Escape close
    h.click(Role::Button, "正则表达式");
    assert!(h.app.search.regex_enabled);
    assert!(matches!(
        h.app.actions.last(),
        Some(OverlayAction::SearchQueryChanged {
            regex_enabled: true,
            ..
        })
    ));

    h.click(Role::Button, "区分大小写");
    assert!(h.app.search.case_sensitive);

    h.click(Role::Button, "下一个");
    assert_eq!(h.app.actions.last(), Some(&OverlayAction::SearchNext));
    h.click(Role::Button, "上一个");
    assert_eq!(h.app.actions.last(), Some(&OverlayAction::SearchPrev));

    h.key(Key::Escape);
    assert!(!h.app.search.open);
    assert_eq!(h.app.actions.last(), Some(&OverlayAction::SearchClose));

    // 2) Ctrl+K AI inline overlay: mode switch, submit, and command execute/insert/copy
    h.app.ai_inline.open(InlineAiMode::Generate);
    h.app.ai_inline.prompt = "查找 100MB 以上文件".into();
    h.frame();

    h.click(Role::Button, "发送");
    assert_eq!(
        h.app.actions.last(),
        Some(&OverlayAction::AiInlineSubmit {
            mode: InlineAiMode::Generate,
            prompt: "查找 100MB 以上文件".into(),
        })
    );

    h.app.ai_inline.response = "```powershell\nGet-ChildItem -Recurse | Where-Object Length -gt 100MB\n```".into();
    h.app.ai_inline.streaming = false;
    h.frame();

    h.click(Role::Button, "复制");
    assert!(matches!(
        h.app.actions.last(),
        Some(OverlayAction::AiInlineCopy(c)) if c.contains("100MB")
    ));

    h.click(Role::Button, "执行");
    assert!(h.app.actions.iter().any(|a| matches!(
        a,
        OverlayAction::AiInlineExecute(c) if c.contains("100MB")
    )));
    assert!(!h.app.ai_inline.open);

    // 3) OSC 133 Gutter Menu: failed command exposes AI 诊断
    h.app.gutter.open(
        pane_id,
        GutterCommandMark {
            command_id: 7,
            viewport_row: 3,
            status: GutterCommandStatus::Failed(1),
            duration_ms: Some(1500),
            exit_code: Some(1),
            command_text: "cargo check".into(),
        },
        (40.0, 120.0),
        "cargo check".into(),
        true,
    );
    h.frame();
    assert!(!h.snapshot().pixels.is_empty());

    let diag_row = h.get(Role::Label, "AI 诊断");
    h.click_at(diag_row.center());
    assert!(h.app.actions.contains(&OverlayAction::GutterAiDiagnose {
        pane_id,
        command_id: 7,
    }));
    assert!(!h.app.gutter.open);

    // Re-open gutter menu for a successful command: AI 诊断 must NOT be shown; clicking outside closes
    h.app.gutter.open(
        pane_id,
        GutterCommandMark {
            command_id: 8,
            viewport_row: 5,
            status: GutterCommandStatus::Success,
            duration_ms: Some(320),
            exit_code: Some(0),
            command_text: "git status".into(),
        },
        (40.0, 140.0),
        "git status".into(),
        true,
    );
    h.frame();
    assert!(h.find(Role::Label, "AI 诊断").is_none());

    h.click_at((800.0, 500.0));
    assert!(!h.app.gutter.open);
}

struct AiViewportOverlayApp {
    ai_inline: InlineAiOverlayState,
    viewport_rect: Option<Rect>,
    tokens: UiTokens,
    actions: Vec<OverlayAction>,
}

impl App for AiViewportOverlayApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.text("终端内容区");
            });
        self.actions.extend(render_ai_inline_overlay_in_rect(
            ui,
            &mut self.ai_inline,
            &self.tokens,
            self.viewport_rect,
        ));
    }
}

#[test]
fn cpui_test_ai_inline_overlay_viewport_centering_and_two_row_layout() {
    let vp = Rect::new(240.0, 34.0, 1000.0, 740.0);
    let expected_vp_center_x = vp.x + vp.w * 0.5; // 740.0 (window center is 620.0)

    for tokens in [dark_tokens(), light_tokens()] {
        let mut ai_inline = InlineAiOverlayState::default();
        ai_inline.open(InlineAiMode::Generate);
        ai_inline.prompt = "查看最近 5 次提交".into();
        ai_inline.response = "列出最近 5 条提交摘要：\n```bash\ngit log -n 5 --oneline\n```".into();

        let app = AiViewportOverlayApp {
            ai_inline,
            viewport_rect: Some(vp),
            tokens,
            actions: Vec::new(),
        };
        let mut h = Harness::with(
            Setup::new()
                .size(1240, 800)
                .theme(tokens.to_cpui_theme())
                .motion(false),
            app,
        );
        h.frame();
        assert!(!h.snapshot().pixels.is_empty());

        // Row 1 (生成 / 解释 / Esc / 关闭) sits above Row 2 (AI 命令输入 / 发送).
        let gen_label = h.get(Role::Label, "生成");
        let close_btn = h.get(Role::Button, "关闭");
        let prompt_input = h.get(Role::TextInput, "AI 命令输入");
        let send_btn = h.get(Role::Button, "发送");
        assert!(
            prompt_input.rect().y > gen_label.rect().y + 16.0,
            "prompt input must sit cleanly on row 2 below mode header ({:?} vs {:?})",
            prompt_input.rect(),
            gen_label.rect()
        );

        // Card horizontal span (from left mode chip to right close button) is centered inside `vp`.
        let card_left = gen_label.rect().x;
        let card_right = close_btn.rect().x + close_btn.rect().w;
        let approx_card_center_x = (card_left + card_right) * 0.5;
        assert!(
            (approx_card_center_x - expected_vp_center_x).abs() < 24.0,
            "AI card center x={approx_card_center_x:.1} must align with viewport center {expected_vp_center_x:.1} (not window center 620.0)"
        );
        assert!(
            send_btn.rect().x + send_btn.rect().w <= vp.x + vp.w - 12.0,
            "AI card must stay comfortably inside viewport bounds"
        );

        // Switch mode to 解释 via pill click.
        let explain_chip = h.get(Role::Label, "解释");
        h.click_at(explain_chip.center());
        assert_eq!(h.app.ai_inline.mode, InlineAiMode::Explain);
        assert!(
            h.app
                .actions
                .contains(&OverlayAction::AiInlineModeChanged(InlineAiMode::Explain))
        );

        // Streaming state swaps 发送 -> 停止 and emits AiInlineCancel on click.
        h.app.ai_inline.streaming = true;
        h.frame();
        h.click(Role::Button, "停止");
        assert!(h.app.actions.contains(&OverlayAction::AiInlineCancel));

        // Completed state exposes 取消 / 复制 / 插入 / 执行 cleanly.
        h.app.ai_inline.streaming = false;
        h.frame();
        assert!(h.find(Role::Button, "取消").is_some());
        assert!(h.find(Role::Button, "复制").is_some());
        assert!(h.find(Role::Button, "执行").is_some());
        h.click(Role::Button, "插入");
        assert!(h.app.actions.iter().any(|a| matches!(
            a,
            OverlayAction::AiInlineInsert(c) if c == "git log -n 5 --oneline"
        )));
        assert!(!h.app.ai_inline.open);
    }
}

// ---------------------------------------------------------------------------
// 5. Statusbar Version Badge & Software Update Modal Tests
// ---------------------------------------------------------------------------

struct StatusbarVersionTestApp {
    view: StatusbarView,
    version: Option<StatusbarVersionBadge>,
    tokens: UiTokens,
    version_clicks: usize,
}

impl App for StatusbarVersionTestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.column().fill().children(|_| {});
                let (_, clicked) = render_statusbar_with_version(
                    ui,
                    &self.view,
                    self.version.as_ref(),
                    &self.tokens,
                );
                if clicked {
                    self.version_clicks += 1;
                }
            });
    }
}

#[test]
fn cpui_test_statusbar_version_and_update_badge_clicks() {
    let tokens = dark_tokens();
    let app = StatusbarVersionTestApp {
        view: StatusbarView {
            cwd: Some(r"E:\LovelyShell".into()),
            git: None,
            profile_id: "pwsh".into(),
            profile_name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
            profiles: sample_profiles(),
            last_command: None,
            broadcast_active: false,
            zoom_active: false,
            log_highlight_active: false,
            cols: 120,
            rows: 34,
            encoding: "UTF-8".into(),
            toast_text: None,
        },
        version: Some(StatusbarVersionBadge {
            current_version: "0.1.0".into(),
            available_version: None,
            checking: false,
        }),
        tokens,
        version_clicks: 0,
    };

    let mut h = Harness::with(
        Setup::new()
            .size(1024, 240)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );
    h.frame();

    // 1. Quiet current version pill `v0.1.0` renders & opens update modal on click.
    let cur_el = h.get(Role::Label, "v0.1.0");
    h.click_at(cur_el.center());
    assert_eq!(h.app.version_clicks, 1);

    // 2. When a new release is available, accent pill `v0.2.0` replaces `v0.1.0` and is clickable.
    h.app.version = Some(StatusbarVersionBadge {
        current_version: "0.1.0".into(),
        available_version: Some("0.2.0".into()),
        checking: false,
    });
    h.frame();
    assert!(h.find(Role::Label, "v0.1.0").is_none());
    let avail_el = h.get(Role::Label, "v0.2.0");
    h.click_at(avail_el.center());
    assert_eq!(h.app.version_clicks, 2);
}

struct UpdateModalTestApp {
    state: UpdateModalState,
    tokens: UiTokens,
    actions: Vec<UpdateModalAction>,
}

impl App for UpdateModalTestApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        ui.column()
            .fill()
            .bg(self.tokens.surface_bg)
            .children(|ui| {
                ui.text("终端背景");
            });
        if let Some(act) = render_update_modal(ui, &mut self.state, &self.tokens) {
            self.actions.push(act);
        }
    }
}

#[test]
fn cpui_test_update_modal_all_phases_and_actions() {
    let tokens = dark_tokens();
    let mut state = UpdateModalState::new("0.1.0");
    state.open();

    let app = UpdateModalTestApp {
        state,
        tokens,
        actions: Vec::new(),
    };
    let mut h = Harness::with(
        Setup::new()
            .size(960, 640)
            .theme(tokens.to_cpui_theme())
            .motion(false),
        app,
    );

    // 1. Checking
    h.app.state.phase = UpdateModalPhase::Checking;
    h.frame();
    assert!(h.find(Role::Label, "软件更新").is_some());
    assert!(h.find(Role::Label, "正在检查更新").is_some());

    // 2. UpToDate -> CheckNow
    h.app.state.phase = UpdateModalPhase::UpToDate;
    h.frame();
    assert!(h.find(Role::Label, "已是最新版本").is_some());
    h.click(Role::Button, "检查更新");
    assert_eq!(h.app.actions.last(), Some(&UpdateModalAction::CheckNow));

    // 3. Available -> OpenReleasePage & Download
    let url = "https://github.com/Tokeii0/LovelyShell/releases/tag/v0.2.0".to_string();
    h.app.state.phase = UpdateModalPhase::Available {
        version: "0.2.0".into(),
        notes: "- 终端滚动提速\n- 自动更新支持".into(),
        html_url: url.clone(),
        size_bytes: 14_575_206,
    };
    h.frame();
    assert!(h.find(Role::Label, "v0.1.0 → v0.2.0").is_some());
    h.click(Role::Button, "查看发布页");
    assert_eq!(
        h.app.actions.last(),
        Some(&UpdateModalAction::OpenReleasePage(url))
    );
    h.click(Role::Button, "下载并更新");
    assert_eq!(h.app.actions.last(), Some(&UpdateModalAction::Download));

    // 4. Downloading -> CancelDownload
    h.app.state.phase = UpdateModalPhase::Downloading {
        version: "0.2.0".into(),
        downloaded: 5_242_880,
        total: Some(10_485_760),
    };
    h.frame();
    assert!(h.find(Role::Label, "正在下载 v0.2.0").is_some());
    h.click(Role::Button, "取消");
    assert_eq!(
        h.app.actions.last(),
        Some(&UpdateModalAction::CancelDownload)
    );

    // 5. Verifying -> cannot dismiss via Escape
    h.app.state.phase = UpdateModalPhase::Verifying {
        version: "0.2.0".into(),
    };
    h.frame();
    assert!(h.find(Role::Label, "正在校验文件").is_some());
    h.key(Key::Escape);
    assert!(
        h.app.state.open,
        "Verifying phase must not dismiss on Escape"
    );

    // 6. ReadyToInstall -> InstallAndRestart
    h.app.state.phase = UpdateModalPhase::ReadyToInstall {
        version: "0.2.0".into(),
    };
    h.frame();
    assert!(h.find(Role::Label, "更新已就绪").is_some());
    h.click(Role::Button, "立即重启更新");
    assert_eq!(
        h.app.actions.last(),
        Some(&UpdateModalAction::InstallAndRestart)
    );

    // 7. Error -> Retry & Light theme render & Escape close
    h.app.tokens = light_tokens();
    h.app.state.phase = UpdateModalPhase::Error("连接失败".into());
    h.frame();
    assert!(h.find(Role::Label, "连接失败").is_some());
    h.click(Role::Button, "重试");
    assert_eq!(h.app.actions.last(), Some(&UpdateModalAction::CheckNow));

    h.key(Key::Escape);
    assert!(!h.app.state.open);
    assert_eq!(h.app.actions.last(), Some(&UpdateModalAction::Close));
}
