//! Collapsible Arc/Zed vertical sidebar with 5 compact sections (`工作区`, `片段`, `历史`, `SSH`, `AI`)
//! and a right-edge 4px drag-resize handle (`180..=360` px).

use chrono::Utc;
use cpui::{Align, Color, CursorIcon, IconName, Key, Rect, Sizing, Ui};
use lovely_ai::{ChatRole, MarkdownSegment, split_markdown_segments};
use lovely_config::{ShellKind, SnippetEntry, SshHostEntry};
use lovely_win::SystemMetrics;
use uuid::Uuid;

use crate::model::{
    LastCommandStatus, SidebarAction, SidebarSection, SidebarTabSummary, SidebarUiState,
    SidebarView, SnippetDraft, SshHostDraft, TabStatusDot,
};
use crate::theme_bridge::UiTokens;
use crate::widgets::{empty_state, hairline_divider, icon_button, pill_button, status_dot};

/// Minimum collapsible sidebar width in logical pixels.
pub const SIDEBAR_MIN_WIDTH: f32 = 180.0;

/// Maximum collapsible sidebar width in logical pixels.
pub const SIDEBAR_MAX_WIDTH: f32 = 360.0;

/// Map a [`ShellKind`] to a consistent `cpui-icons` vector icon.
pub const fn shell_kind_icon(kind: ShellKind) -> IconName {
    match kind {
        ShellKind::Pwsh | ShellKind::PowerShell5 | ShellKind::NuShell => IconName::Terminal,
        ShellKind::Cmd => IconName::Prompt,
        ShellKind::Wsl => IconName::Containers,
        ShellKind::GitBash => IconName::GitBranch,
        ShellKind::Custom => IconName::FileShell,
    }
}

/// Render the collapsible left sidebar without system resource metrics.
pub fn render_sidebar(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
) -> Vec<SidebarAction> {
    render_sidebar_with_metrics(ui, view, state, tokens, None)
}

/// Render the collapsible left sidebar (including its right-edge 4px resize splitter and
/// optional bottom CPU/Memory resource monitor strip in the `工作区` section).
pub fn render_sidebar_with_metrics(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    system_metrics: Option<SystemMetrics>,
) -> Vec<SidebarAction> {
    let mut actions = Vec::new();
    let clamped_w = view.width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);

    ui.row().h_fill().gap(0).children(|ui| {
        // Main sidebar body
        let (_, body_resp) = ui
            .column()
            .w(clamped_w)
            .h_fill()
            .bg(tokens.chrome_bg)
            .overflow_hidden()
            .children_with_response(|ui| {
                render_section_nav(ui, state, tokens, &mut actions);
                hairline_divider(ui, tokens);

                match state.section {
                    SidebarSection::Workspaces => {
                        render_workspaces_section(
                            ui,
                            view,
                            state,
                            tokens,
                            system_metrics,
                            &mut actions,
                        );
                    }
                    SidebarSection::Snippets => {
                        render_snippets_section(ui, view, state, tokens, &mut actions);
                    }
                    SidebarSection::History => {
                        render_history_section(ui, view, state, tokens, &mut actions);
                    }
                    SidebarSection::Ssh => {
                        render_ssh_section(ui, view, state, tokens, &mut actions);
                    }
                    SidebarSection::Ai => {
                        render_ai_section(ui, view, state, tokens, &mut actions);
                    }
                }
            });

        // Right-edge 4px resize handle
        render_resize_handle(ui, body_resp.rect(), clamped_w, tokens, &mut actions);
    });

    actions
}

fn render_resize_handle(
    ui: &mut Ui<'_>,
    sidebar_rect: Rect,
    current_width: f32,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    let surface_bg = tokens.surface_bg;
    let border_idle = tokens.border;

    let handle_resp = ui
        .canvas(4, Sizing::FILL)
        .track_pointer()
        .aria_label("调整侧边栏宽度")
        .paint(move |p| {
            let (w, h) = p.size();
            p.rect(Rect::new(0.0, 0.0, w, h), surface_bg);
            p.rect(Rect::new(0.0, 0.0, 1.0, h), border_idle);
        });

    if handle_resp.hovered() || handle_resp.pressed() {
        ui.set_cursor(CursorIcon::ResizeHorizontal);
        ui.grab(&handle_resp);
    }

    if handle_resp.pressed()
        && let Some((px, _)) = ui.pointer()
    {
        let origin_x = sidebar_rect.x;
        let next_w = (px - origin_x).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
        if (next_w - current_width).abs() >= 0.5 {
            actions.push(SidebarAction::ResizeWidth(next_w));
        }
    }
}

fn render_section_nav(
    ui: &mut Ui<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    ui.row()
        .w_fill()
        .px(8)
        .py(6)
        .gap(4)
        .items_center()
        .children(|ui| {
            for &section in SidebarSection::ALL {
                let active = state.section == section;
                let bg = if active {
                    tokens.accent_soft
                } else {
                    tokens.chrome_bg.alpha(0.0)
                };
                let border = if active {
                    tokens.border_focus
                } else {
                    tokens.chrome_bg.alpha(0.0)
                };
                let fg = if active {
                    tokens.accent
                } else {
                    tokens.fg_muted
                };

                let (_, resp) = ui.key(section, |ui| {
                    ui.row()
                        .w_fill()
                        .h(28)
                        .items_center()
                        .justify_center()
                        .rounded(tokens.radius_md)
                        .bg(bg)
                        .border(1, border)
                        .hover(|s| {
                            if active {
                                s.bg(tokens.accent_soft)
                            } else {
                                s.bg(tokens.hover_bg)
                            }
                        })
                        .children_with_response(|ui| {
                            ui.icon(section.icon()).size(15).text_color(fg);
                        })
                });
                ui.tooltip(&resp, section.label());

                if resp.clicked() && !active {
                    state.section = section;
                    actions.push(SidebarAction::SwitchSection(section));
                }
            }
        });
}

// ---------------------------------------------------------------------------
// 1. Workspaces & Vertical Tabs
// ---------------------------------------------------------------------------

fn render_workspaces_section(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    system_metrics: Option<SystemMetrics>,
    actions: &mut Vec<SidebarAction>,
) {
    // Workspace header & switcher chips
    let active_ws_name = view
        .workspaces
        .iter()
        .find(|w| Some(w.id) == view.active_workspace_id || w.active)
        .map(|w| w.name.as_str())
        .unwrap_or("默认");

    ui.row()
        .w_fill()
        .px(10)
        .pt(8)
        .pb(4)
        .gap(4)
        .items_center()
        .justify_between()
        .children(|ui| {
            if let Some(ren_id) = state.renaming_workspace_id
                && Some(ren_id) == view.active_workspace_id
            {
                let input = ui
                    .text_input(&mut state.workspace_name_buf)
                    .placeholder("工作区名称")
                    .small()
                    .w_fill()
                    .autofocus()
                    .aria_label("重命名工作区")
                    .response();
                if ui.take_key(Key::Escape) {
                    state.renaming_workspace_id = None;
                    state.workspace_name_buf.clear();
                } else if input.submitted() {
                    let trimmed = state.workspace_name_buf.trim().to_string();
                    if !trimmed.is_empty() {
                        actions.push(SidebarAction::RenameWorkspace {
                            id: ren_id,
                            name: trimmed,
                        });
                    }
                    state.renaming_workspace_id = None;
                    state.workspace_name_buf.clear();
                }
            } else {
                ui.text(active_ws_name)
                    .text_size(12.5)
                    .font_semibold()
                    .text_color(tokens.fg_primary)
                    .truncate();
                if icon_button(ui, IconName::FolderPlus, "新建工作区", false, tokens).clicked() {
                    state.creating_workspace = !state.creating_workspace;
                    state.workspace_name_buf.clear();
                }
            }
        });

    if state.creating_workspace {
        ui.row()
            .w_fill()
            .px(8)
            .pb(6)
            .gap(4)
            .items_center()
            .children(|ui| {
                let input = ui
                    .text_input(&mut state.workspace_name_buf)
                    .placeholder("工作区名称")
                    .small()
                    .w_fill()
                    .autofocus()
                    .aria_label("新建工作区名称")
                    .response();
                let submit_clicked = ui
                    .button("创建")
                    .icon(IconName::Check)
                    .primary()
                    .small()
                    .clicked();
                let cancel_clicked =
                    icon_button(ui, IconName::Close, "取消", false, tokens).clicked();
                if ui.take_key(Key::Escape) || cancel_clicked {
                    state.creating_workspace = false;
                    state.workspace_name_buf.clear();
                } else if input.submitted() || submit_clicked {
                    let trimmed = state.workspace_name_buf.trim().to_string();
                    if !trimmed.is_empty() {
                        actions.push(SidebarAction::CreateWorkspace(trimmed));
                    }
                    state.creating_workspace = false;
                    state.workspace_name_buf.clear();
                }
            });
    }

    if view.workspaces.len() > 1 {
        ui.flow()
            .w_fill()
            .px(8)
            .pb(6)
            .gap(4)
            .children(|ui| {
                for ws in view.workspaces {
                    let active = ws.active || Some(ws.id) == view.active_workspace_id;
                    let resp = ui.key(ws.id, |ui| {
                        pill_button(ui, &ws.name, None, active, tokens)
                    });
                    if resp.clicked() && !active {
                        actions.push(SidebarAction::SwitchWorkspace(ws.id));
                    }
                    ui.context_menu(&resp).children(|ui| {
                        if ui.menu_item("重命名").icon(IconName::Edit).clicked() {
                            state.renaming_workspace_id = Some(ws.id);
                            state.workspace_name_buf = ws.name.clone();
                        }
                        if view.workspaces.len() > 1
                            && ui
                                .menu_item("删除工作区")
                                .icon(IconName::Trash)
                                .danger()
                                .clicked()
                        {
                            actions.push(SidebarAction::DeleteWorkspace(ws.id));
                        }
                    });
                }
            });
    }

    // Scrollable vertical tab list
    let pinned: Vec<&SidebarTabSummary> = view.tabs.iter().filter(|t| t.pinned).collect();
    let regular: Vec<&SidebarTabSummary> = view.tabs.iter().filter(|t| !t.pinned).collect();

    ui.scroll()
        .fill()
        .scrollbar_gutter()
        .px(8)
        .py(4)
        .gap(3)
        .children(|ui| {
            if view.tabs.is_empty() {
                if empty_state(ui, IconName::Terminal, "暂无标签", Some("新建标签"), tokens) {
                    actions.push(SidebarAction::NewTab(None));
                }
                return;
            }

            if !pinned.is_empty() {
                sidebar_group_label(ui, "固定", tokens);
                for tab in &pinned {
                    render_tab_row(ui, tab, view.tabs.len(), state, tokens, actions);
                }
            }

            if !regular.is_empty() {
                if !pinned.is_empty() {
                    ui.row().h(4).children(|_| {});
                }
                sidebar_group_label(ui, "标签", tokens);
                for tab in &regular {
                    render_tab_row(ui, tab, view.tabs.len(), state, tokens, actions);
                }
            }
        });

    // Minimalist bottom native CPU / Memory resource monitor strip
    if let Some(metrics) = system_metrics {
        render_system_metrics_strip(ui, metrics, tokens);
    }
}

fn metric_bar_color(percent: f32, tokens: &UiTokens) -> Color {
    if percent >= 90.0 {
        tokens.error
    } else if percent >= 75.0 {
        tokens.warning
    } else {
        tokens.accent
    }
}

fn render_system_metrics_strip(ui: &mut Ui<'_>, metrics: SystemMetrics, tokens: &UiTokens) {
    hairline_divider(ui, tokens);
    ui.column().w_fill().px(8).py(7).children(|ui| {
        ui.column()
            .w_fill()
            .px(8)
            .py(6)
            .gap(5)
            .rounded(tokens.radius_md)
            .bg(tokens.panel_bg)
            .border(1, tokens.border)
            .children(|ui| {
                render_metric_bar_row(
                    ui,
                    "CPU",
                    metrics.cpu_percent,
                    &metrics.cpu_label(),
                    None,
                    tokens,
                );
                let mem_tip = metrics.mem_detail_tooltip();
                render_metric_bar_row(
                    ui,
                    "内存",
                    metrics.mem_percent,
                    &metrics.mem_label(),
                    Some(&mem_tip),
                    tokens,
                );
            });
    });
}

fn render_metric_bar_row(
    ui: &mut Ui<'_>,
    label: &str,
    percent: f32,
    value_label: &str,
    tooltip: Option<&str>,
    tokens: &UiTokens,
) {
    let frac = if percent.is_finite() {
        (percent / 100.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let track_color = tokens.border;
    let fill_color = metric_bar_color(if percent.is_finite() { percent } else { 0.0 }, tokens);

    let (_, row_resp) = ui
        .row()
        .w_fill()
        .gap(6)
        .items_center()
        .children_with_response(|ui| {
            ui.text(label)
                .text_size(11)
                .text_color(tokens.fg_muted)
                .w(28);
            ui.canvas(Sizing::FILL, 4)
                .pointer_events_none()
                .paint(move |p| {
                    let (w, h) = p.size();
                    let r = h * 0.5;
                    p.rounded(Rect::new(0.0, 0.0, w, h), r, track_color);
                    let fill_w = (w * frac).clamp(0.0, w);
                    if fill_w > 0.5 {
                        p.rounded(Rect::new(0.0, 0.0, fill_w.max(h), h), r, fill_color);
                    }
                });
            ui.text(value_label)
                .mono()
                .text_size(11)
                .text_color(tokens.fg_secondary)
                .text_align(Align::End)
                .w(34);
        });

    if let Some(tip) = tooltip {
        ui.tooltip(&row_resp, tip);
    }
}

fn sidebar_group_label(ui: &mut Ui<'_>, text: &str, tokens: &UiTokens) {
    ui.row().w_fill().px(4).py(2).children(|ui| {
        ui.text(text)
            .text_size(11)
            .font_medium()
            .text_color(tokens.fg_muted);
    });
}

fn render_tab_row(
    ui: &mut Ui<'_>,
    tab: &SidebarTabSummary,
    total_tabs: usize,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    if state.renaming_tab_id == Some(tab.id) {
        ui.key(tab.id, |ui| {
            ui.row()
                .w_fill()
                .px(6)
                .py(4)
                .rounded(tokens.radius_md)
                .bg(tokens.active_bg)
                .border(1, tokens.border_focus)
                .children(|ui| {
                    let input = ui
                        .text_input(&mut state.rename_buf)
                        .placeholder("标签名称")
                        .small()
                        .w_fill()
                        .autofocus()
                        .aria_label("重命名标签")
                        .response();
                    if ui.take_key(Key::Escape) {
                        state.renaming_tab_id = None;
                        state.rename_buf.clear();
                    } else if input.submitted() || input.lost_focus() {
                        let trimmed = state.rename_buf.trim().to_string();
                        actions.push(SidebarAction::RenameTab {
                            id: tab.id,
                            title: (!trimmed.is_empty()).then_some(trimmed),
                        });
                        state.renaming_tab_id = None;
                        state.rename_buf.clear();
                    }
                });
        });
        return;
    }

    let row_bg = if tab.active {
        tokens.active_bg
    } else {
        tokens.chrome_bg.alpha(0.0)
    };
    let row_border = if tab.active {
        tokens.border_focus.alpha(0.55)
    } else {
        tokens.chrome_bg.alpha(0.0)
    };

    let mut close_clicked = false;

    let (_, row_resp) = ui.key(tab.id, |ui| {
        ui.column()
            .w_fill()
            .px(8)
            .py(6)
            .gap(2)
            .rounded(tokens.radius_md)
            .bg(row_bg)
            .border(1, row_border)
            .hover(|s| {
                if tab.active {
                    s.bg(tokens.active_bg)
                } else {
                    s.bg(tokens.hover_bg)
                }
            })
            .children_with_response(|ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.icon(shell_kind_icon(tab.shell_kind))
                        .size(13)
                        .text_color(if tab.active {
                            tokens.accent
                        } else {
                            tokens.fg_muted
                        });

                    ui.text(&tab.title)
                        .text_size(12.5)
                        .text_color(if tab.active {
                            tokens.fg_primary
                        } else {
                            tokens.fg_secondary
                        })
                        .when(tab.active, |t| t.font_medium())
                        .w_fill()
                        .truncate();

                    // Status dot (OSC 133 or bell)
                    match tab.status {
                        TabStatusDot::Running => status_dot(ui, tokens.gutter_running, 6.0),
                        TabStatusDot::Success => status_dot(ui, tokens.gutter_success, 6.0),
                        TabStatusDot::Error => status_dot(ui, tokens.gutter_error, 6.0),
                        TabStatusDot::Idle if tab.has_unread_bell => {
                            status_dot(ui, tokens.warning, 6.0);
                        }
                        TabStatusDot::Idle => {}
                    }

                    if tab.pane_count > 1 {
                        ui.row()
                            .px(4)
                            .py(1)
                            .rounded(tokens.radius_sm)
                            .bg(tokens.panel_bg)
                            .children(|ui| {
                                ui.text(tab.pane_count.to_string())
                                    .mono()
                                    .text_size(10)
                                    .text_color(tokens.fg_muted);
                            });
                    }

                    if tab.pinned {
                        ui.icon(IconName::Pin)
                            .size(11)
                            .text_color(tokens.fg_muted);
                    }

                    let x_resp = ui
                        .button("")
                        .icon(IconName::Close)
                        .icon_only()
                        .ghost()
                        .small()
                        .tab_stop(false)
                        .aria_label("关闭标签")
                        .tooltip("关闭")
                        .response();
                    if x_resp.clicked() {
                        close_clicked = true;
                    }
                });

                if let Some(ref cwd) = tab.cwd_short
                    && !cwd.trim().is_empty()
                {
                    ui.row().w_fill().pl(19).children(|ui| {
                        ui.text(cwd)
                            .text_size(11)
                            .text_color(tokens.fg_muted)
                            .truncate();
                    });
                }
            })
    });

    if close_clicked || row_resp.middle_clicked() {
        actions.push(SidebarAction::CloseTab(tab.id));
    } else if row_resp.double_clicked() {
        state.renaming_tab_id = Some(tab.id);
        state.rename_buf = tab.title.clone();
    } else if row_resp.clicked() {
        actions.push(SidebarAction::SelectTab(tab.id));
    }

    ui.context_menu(&row_resp).children(|ui| {
        let pin_label = if tab.pinned { "取消固定" } else { "固定" };
        let pin_icon = if tab.pinned {
            IconName::PinOff
        } else {
            IconName::Pin
        };
        if ui.menu_item(pin_label).icon(pin_icon).clicked() {
            actions.push(SidebarAction::PinTab {
                id: tab.id,
                pinned: !tab.pinned,
            });
        }
        if ui.menu_item("重命名").icon(IconName::Edit).clicked() {
            state.renaming_tab_id = Some(tab.id);
            state.rename_buf = tab.title.clone();
        }
        if ui.menu_item("复制").icon(IconName::Copy).clicked() {
            actions.push(SidebarAction::DuplicateTab(tab.id));
        }
        ui.menu_separator();
        if ui.menu_item("关闭").icon(IconName::Close).clicked() {
            actions.push(SidebarAction::CloseTab(tab.id));
        }
        if total_tabs > 1
            && ui
                .menu_item("关闭其他")
                .icon(IconName::ClearResults)
                .clicked()
        {
            actions.push(SidebarAction::CloseOtherTabs(tab.id));
        }
    });
}

// ---------------------------------------------------------------------------
// 2. Command Snippets
// ---------------------------------------------------------------------------

fn render_snippets_section(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    ui.row()
        .w_fill()
        .px(8)
        .pt(8)
        .pb(6)
        .gap(6)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut state.snippet_query)
                .placeholder("搜索片段")
                .icon(IconName::Search)
                .small()
                .w_fill()
                .clearable()
                .aria_label("搜索片段");
            if icon_button(
                ui,
                IconName::Plus,
                "新建片段",
                state.snippet_draft.is_some(),
                tokens,
            )
            .clicked()
            {
                if state.snippet_draft.is_some() {
                    state.snippet_draft = None;
                } else {
                    state.snippet_draft = Some(SnippetDraft::default());
                }
            }
        });

    if !view.snippet_tags.is_empty() {
        ui.flow()
            .w_fill()
            .px(8)
            .pb(6)
            .gap(4)
            .children(|ui| {
                let all_active = state.snippet_tag.is_none();
                if pill_button(ui, "全部", None, all_active, tokens).clicked() {
                    state.snippet_tag = None;
                }
                for tag in view.snippet_tags {
                    let active = state.snippet_tag.as_deref() == Some(tag.as_str());
                    let resp = ui.key(tag, |ui| pill_button(ui, tag, None, active, tokens));
                    if resp.clicked() {
                        state.snippet_tag = if active { None } else { Some(tag.clone()) };
                    }
                }
            });
    }

    if state.snippet_draft.is_some() {
        render_snippet_editor(ui, state, tokens, actions);
    }

    let query = state.snippet_query.trim().to_ascii_lowercase();
    let filtered: Vec<&SnippetEntry> = view
        .snippets
        .iter()
        .filter(|s| {
            if let Some(ref req_tag) = state.snippet_tag
                && !s.tags.iter().any(|t| t == req_tag)
            {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            s.name.to_ascii_lowercase().contains(&query)
                || s.command.to_ascii_lowercase().contains(&query)
                || s.tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(&query))
        })
        .collect();

    ui.scroll()
        .fill()
        .scrollbar_gutter()
        .px(8)
        .py(4)
        .gap(6)
        .children(|ui| {
            if view.snippets.is_empty() {
                if empty_state(ui, IconName::Code, "暂无片段", Some("新建"), tokens) {
                    state.snippet_draft = Some(SnippetDraft::default());
                }
                return;
            }
            if filtered.is_empty() {
                empty_state(ui, IconName::Search, "无匹配片段", None, tokens);
                return;
            }

            for snip in filtered {
                ui.key(snip.id, |ui| {
                    ui.column()
                        .w_fill()
                        .p(8)
                        .gap(4)
                        .rounded(tokens.radius_md)
                        .bg(tokens.panel_bg)
                        .border(1, tokens.border)
                        .hover(|s| s.bg(tokens.hover_bg))
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .gap(4)
                                .items_center()
                                .justify_between()
                                .children(|ui| {
                                    ui.text(&snip.name)
                                        .text_size(12.5)
                                        .font_medium()
                                        .text_color(tokens.fg_primary)
                                        .w_fill()
                                        .truncate();
                                    ui.row().gap(2).items_center().children(|ui| {
                                        if icon_button(
                                            ui,
                                            IconName::ReturnKey,
                                            "插入",
                                            false,
                                            tokens,
                                        )
                                        .clicked()
                                        {
                                            actions
                                                .push(SidebarAction::SnippetInsert(snip.command.clone()));
                                        }
                                        if icon_button(ui, IconName::Play, "执行", false, tokens)
                                            .clicked()
                                        {
                                            actions
                                                .push(SidebarAction::SnippetRun(snip.command.clone()));
                                        }
                                        if icon_button(ui, IconName::Edit, "编辑", false, tokens)
                                            .clicked()
                                        {
                                            state.snippet_draft = Some(SnippetDraft {
                                                editing_id: Some(snip.id),
                                                name: snip.name.clone(),
                                                command: snip.command.clone(),
                                                tags_csv: snip.tags.join(", "),
                                                auto_run: snip.auto_run,
                                            });
                                        }
                                        if icon_button(ui, IconName::Trash, "删除", false, tokens)
                                            .clicked()
                                        {
                                            actions.push(SidebarAction::SnippetDelete(snip.id));
                                        }
                                    });
                                });

                            ui.text(single_line_preview(&snip.command))
                                .mono()
                                .text_size(11.5)
                                .text_color(tokens.fg_secondary)
                                .truncate();

                            if !snip.tags.is_empty() {
                                ui.flow().gap(4).children(|ui| {
                                    for (tag_idx, tag) in snip.tags.iter().enumerate() {
                                        ui.key(tag_idx, |ui| {
                                            ui.row()
                                                .px(5)
                                                .py(1)
                                                .rounded(tokens.radius_sm)
                                                .bg(tokens.surface_bg)
                                                .children(|ui| {
                                                    ui.text(tag)
                                                        .text_size(10.5)
                                                        .text_color(tokens.fg_muted);
                                                });
                                        });
                                    }
                                });
                            }
                        });
                });
            }
        });
}

fn render_snippet_editor(
    ui: &mut Ui<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    let mut close_draft = false;
    let mut save_entry: Option<SnippetEntry> = None;

    if let Some(ref mut draft) = state.snippet_draft {
        ui.column()
            .w_fill()
            .mx(8)
            .mb(6)
            .p(8)
            .gap(6)
            .rounded(tokens.radius_md)
            .bg(tokens.elevated_bg)
            .border(1, tokens.border_focus.alpha(0.65))
            .children(|ui| {
                ui.text_input(&mut draft.name)
                    .placeholder("名称")
                    .small()
                    .w_fill()
                    .aria_label("片段名称");
                ui.textarea(&mut draft.command)
                    .multiline(2)
                    .max_rows(4)
                    .mono()
                    .placeholder("命令")
                    .w_fill()
                    .aria_label("片段命令");
                ui.text_input(&mut draft.tags_csv)
                    .placeholder("标签（逗号分隔）")
                    .small()
                    .w_fill()
                    .aria_label("片段标签");

                let can_save =
                    !draft.name.trim().is_empty() && !draft.command.trim().is_empty();
                ui.row()
                    .w_fill()
                    .gap(6)
                    .items_center()
                    .justify_end()
                    .children(|ui| {
                        if ui
                            .button("取消")
                            .icon(IconName::Close)
                            .ghost()
                            .small()
                            .clicked()
                        {
                            close_draft = true;
                        }
                        if ui
                            .button("保存")
                            .icon(IconName::Check)
                            .primary()
                            .small()
                            .disabled(!can_save)
                            .clicked()
                        {
                            let now = Utc::now();
                            let mut tags = Vec::new();
                            for raw in draft.tags_csv.split([',', '，']) {
                                let t = raw.trim();
                                if !t.is_empty() && !tags.iter().any(|existing| existing == t) {
                                    tags.push(t.to_string());
                                }
                            }
                            save_entry = Some(SnippetEntry {
                                id: draft.editing_id.unwrap_or_else(Uuid::new_v4),
                                name: draft.name.trim().to_string(),
                                command: draft.command.trim().to_string(),
                                tags,
                                folder: None,
                                auto_run: draft.auto_run,
                                created_at: now,
                                updated_at: now,
                            });
                            close_draft = true;
                        }
                    });
            });
    }

    if let Some(entry) = save_entry {
        actions.push(SidebarAction::SnippetSave(entry));
    }
    if close_draft {
        state.snippet_draft = None;
    }
}

// ---------------------------------------------------------------------------
// 3. Smart Command History
// ---------------------------------------------------------------------------

fn render_history_section(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    ui.row()
        .w_fill()
        .px(8)
        .pt(8)
        .pb(6)
        .gap(6)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut state.history_query)
                .placeholder("搜索历史")
                .icon(IconName::Search)
                .small()
                .w_fill()
                .clearable()
                .aria_label("搜索历史");
            if ui
                .button("清空")
                .icon(IconName::Trash)
                .ghost()
                .small()
                .disabled(view.history.is_empty())
                .clicked()
            {
                actions.push(SidebarAction::HistoryClear);
            }
        });

    let query = state.history_query.trim().to_ascii_lowercase();
    let filtered: Vec<_> = view
        .history
        .iter()
        .filter(|h| {
            if query.is_empty() {
                return true;
            }
            h.command.to_ascii_lowercase().contains(&query)
                || h.cwd
                    .as_deref()
                    .is_some_and(|c| c.to_ascii_lowercase().contains(&query))
        })
        .collect();

    ui.scroll()
        .fill()
        .scrollbar_gutter()
        .px(8)
        .py(4)
        .gap(4)
        .children(|ui| {
            if view.history.is_empty() {
                empty_state(ui, IconName::History, "暂无历史", None, tokens);
                return;
            }
            if filtered.is_empty() {
                empty_state(ui, IconName::Search, "无匹配历史", None, tokens);
                return;
            }

            for item in filtered {
                let mut run_clicked = false;
                let dot_color = match item.exit_code {
                    Some(0) => tokens.success,
                    Some(_) => tokens.error,
                    None => tokens.fg_muted,
                };

                let (_, row_resp) = ui.key(item.id, |ui| {
                    ui.column()
                        .w_fill()
                        .px(8)
                        .py(6)
                        .gap(3)
                        .rounded(tokens.radius_md)
                        .bg(tokens.panel_bg)
                        .border(1, tokens.border)
                        .hover(|s| s.bg(tokens.hover_bg))
                        .children_with_response(|ui| {
                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                status_dot(ui, dot_color, 6.0);
                                ui.text(single_line_preview(&item.command))
                                    .mono()
                                    .text_size(12)
                                    .text_color(tokens.fg_primary)
                                    .w_fill()
                                    .truncate();
                                if icon_button(ui, IconName::Play, "执行", false, tokens).clicked() {
                                    run_clicked = true;
                                }
                            });

                            let has_meta = item.duration_ms.is_some()
                                || item.cwd.as_deref().is_some_and(|c| !c.trim().is_empty());
                            if has_meta {
                                ui.row().w_fill().pl(12).gap(8).items_center().children(|ui| {
                                    if let Some(ms) = item.duration_ms {
                                        ui.text(LastCommandStatus::format_duration(ms))
                                            .mono()
                                            .text_size(10.5)
                                            .text_color(tokens.fg_muted);
                                    }
                                    if let Some(ref cwd) = item.cwd
                                        && !cwd.trim().is_empty()
                                    {
                                        ui.text(short_dir_tail(cwd))
                                            .text_size(10.5)
                                            .text_color(tokens.fg_muted)
                                            .truncate();
                                    }
                                });
                            }
                        })
                });

                if run_clicked {
                    actions.push(SidebarAction::HistoryRun(item.command.clone()));
                } else if row_resp.clicked() {
                    actions.push(SidebarAction::HistoryInsert(item.command.clone()));
                }

                ui.context_menu(&row_resp).children(|ui| {
                    if ui.menu_item("插入").icon(IconName::ReturnKey).clicked() {
                        actions.push(SidebarAction::HistoryInsert(item.command.clone()));
                    }
                    if ui.menu_item("执行").icon(IconName::Play).clicked() {
                        actions.push(SidebarAction::HistoryRun(item.command.clone()));
                    }
                    ui.menu_separator();
                    if ui
                        .menu_item("删除")
                        .icon(IconName::Trash)
                        .danger()
                        .clicked()
                    {
                        actions.push(SidebarAction::HistoryDelete(item.id));
                    }
                });
            }
        });
}

// ---------------------------------------------------------------------------
// 4. SSH Host Manager
// ---------------------------------------------------------------------------

fn render_ssh_section(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    ui.row()
        .w_fill()
        .px(8)
        .pt(8)
        .pb(6)
        .gap(6)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut state.ssh_query)
                .placeholder("搜索主机")
                .icon(IconName::Search)
                .small()
                .w_fill()
                .clearable()
                .aria_label("搜索 SSH 主机");
            if icon_button(
                ui,
                IconName::Plus,
                "新建主机",
                state.ssh_draft.is_some(),
                tokens,
            )
            .clicked()
            {
                if state.ssh_draft.is_some() {
                    state.ssh_draft = None;
                } else {
                    state.ssh_draft = Some(SshHostDraft::default());
                }
            }
        });

    if state.ssh_draft.is_some() {
        render_ssh_editor(ui, state, tokens, actions);
    }

    let query = state.ssh_query.trim().to_ascii_lowercase();
    let mut filtered: Vec<&SshHostEntry> = view
        .ssh_hosts
        .iter()
        .filter(|h| {
            if query.is_empty() {
                return true;
            }
            h.alias.to_ascii_lowercase().contains(&query)
                || h.host_name.to_ascii_lowercase().contains(&query)
                || h.user
                    .as_deref()
                    .is_some_and(|u| u.to_ascii_lowercase().contains(&query))
        })
        .collect();
    filtered.sort_by_key(|h| !h.favorite);

    ui.scroll()
        .fill()
        .scrollbar_gutter()
        .px(8)
        .py(4)
        .gap(5)
        .children(|ui| {
            if view.ssh_hosts.is_empty() {
                if empty_state(ui, IconName::Server, "暂无主机", Some("新建"), tokens) {
                    state.ssh_draft = Some(SshHostDraft::default());
                }
                return;
            }
            if filtered.is_empty() {
                empty_state(ui, IconName::Search, "无匹配主机", None, tokens);
                return;
            }

            for host in filtered {
                let mut action_consumed = false;
                let title = if !host.alias.trim().is_empty() {
                    host.alias.as_str()
                } else {
                    host.host_name.as_str()
                };
                let target_line = format_ssh_target(host);

                let (_, card_resp) = ui.key(&host.id, |ui| {
                    ui.column()
                        .w_fill()
                        .px(8)
                        .py(7)
                        .gap(3)
                        .rounded(tokens.radius_md)
                        .bg(tokens.panel_bg)
                        .border(1, tokens.border)
                        .hover(|s| s.bg(tokens.hover_bg))
                        .children_with_response(|ui| {
                            ui.row()
                                .w_fill()
                                .gap(5)
                                .items_center()
                                .justify_between()
                                .children(|ui| {
                                    ui.icon(IconName::Server)
                                        .size(13)
                                        .text_color(if host.favorite {
                                            tokens.accent
                                        } else {
                                            tokens.fg_muted
                                        });
                                    ui.text(title)
                                        .text_size(12.5)
                                        .font_medium()
                                        .text_color(tokens.fg_primary)
                                        .w_fill()
                                        .truncate();
                                    if host.from_ssh_config {
                                        ui.row()
                                            .px(4)
                                            .py(1)
                                            .rounded(tokens.radius_sm)
                                            .bg(tokens.surface_bg)
                                            .children(|ui| {
                                                ui.text("导入")
                                                    .text_size(10)
                                                    .text_color(tokens.fg_muted);
                                            });
                                    }

                                    ui.row().gap(2).items_center().children(|ui| {
                                        if icon_button(ui, IconName::Plug, "连接", false, tokens)
                                            .clicked()
                                        {
                                            actions.push(SidebarAction::SshConnect(host.clone()));
                                            action_consumed = true;
                                        }
                                        if !host.from_ssh_config {
                                            if icon_button(
                                                ui,
                                                IconName::Edit,
                                                "编辑",
                                                false,
                                                tokens,
                                            )
                                            .clicked()
                                            {
                                                state.ssh_draft = Some(SshHostDraft {
                                                    editing_id: Some(host.id.clone()),
                                                    alias: host.alias.clone(),
                                                    host_name: host.host_name.clone(),
                                                    user: host.user.clone().unwrap_or_default(),
                                                    port_str: host.port.to_string(),
                                                    identity_file: host
                                                        .identity_file
                                                        .clone()
                                                        .unwrap_or_default(),
                                                    favorite: host.favorite,
                                                });
                                                action_consumed = true;
                                            }
                                            if icon_button(
                                                ui,
                                                IconName::Trash,
                                                "删除",
                                                false,
                                                tokens,
                                            )
                                            .clicked()
                                            {
                                                actions.push(SidebarAction::SshDelete(
                                                    host.id.clone(),
                                                ));
                                                action_consumed = true;
                                            }
                                        }
                                    });
                                });

                            ui.row().w_fill().pl(18).children(|ui| {
                                ui.text(&target_line)
                                    .mono()
                                    .text_size(11)
                                    .text_color(tokens.fg_muted)
                                    .truncate();
                            });
                        })
                });

                if !action_consumed && card_resp.clicked() {
                    actions.push(SidebarAction::SshConnect(host.clone()));
                }
            }
        });
}

fn render_ssh_editor(
    ui: &mut Ui<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    let mut close_draft = false;
    let mut save_host: Option<SshHostEntry> = None;

    if let Some(ref mut draft) = state.ssh_draft {
        ui.column()
            .w_fill()
            .mx(8)
            .mb(6)
            .p(8)
            .gap(6)
            .rounded(tokens.radius_md)
            .bg(tokens.elevated_bg)
            .border(1, tokens.border_focus.alpha(0.65))
            .children(|ui| {
                ui.text_input(&mut draft.alias)
                    .placeholder("名称")
                    .small()
                    .w_fill()
                    .aria_label("主机名称");
                ui.text_input(&mut draft.host_name)
                    .placeholder("主机地址")
                    .mono()
                    .small()
                    .w_fill()
                    .aria_label("主机地址");
                ui.row().w_fill().gap(6).children(|ui| {
                    ui.text_input(&mut draft.user)
                        .placeholder("用户")
                        .small()
                        .w_fill()
                        .aria_label("SSH 用户");
                    ui.text_input(&mut draft.port_str)
                        .placeholder("22")
                        .mono()
                        .small()
                        .w(64)
                        .aria_label("SSH 端口");
                });

                let can_save =
                    !draft.host_name.trim().is_empty() || !draft.alias.trim().is_empty();
                ui.row()
                    .w_fill()
                    .gap(6)
                    .items_center()
                    .justify_end()
                    .children(|ui| {
                        if ui
                            .button("取消")
                            .icon(IconName::Close)
                            .ghost()
                            .small()
                            .clicked()
                        {
                            close_draft = true;
                        }
                        if ui
                            .button("保存")
                            .icon(IconName::Check)
                            .primary()
                            .small()
                            .disabled(!can_save)
                            .clicked()
                        {
                            let alias_trim = draft.alias.trim();
                            let host_trim = draft.host_name.trim();
                            let alias = if !alias_trim.is_empty() {
                                alias_trim.to_string()
                            } else {
                                host_trim.to_string()
                            };
                            let host_name = if !host_trim.is_empty() {
                                host_trim.to_string()
                            } else {
                                alias.clone()
                            };
                            let port = draft
                                .port_str
                                .trim()
                                .parse::<u16>()
                                .ok()
                                .filter(|&p| p > 0)
                                .unwrap_or(22);
                            let user = (!draft.user.trim().is_empty())
                                .then(|| draft.user.trim().to_string());
                            let identity_file = (!draft.identity_file.trim().is_empty())
                                .then(|| draft.identity_file.trim().to_string());

                            save_host = Some(SshHostEntry {
                                id: draft
                                    .editing_id
                                    .clone()
                                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                                alias,
                                host_name,
                                user,
                                port,
                                identity_file,
                                extra_args: Vec::new(),
                                group: None,
                                favorite: draft.favorite,
                                from_ssh_config: false,
                            });
                            close_draft = true;
                        }
                    });
            });
    }

    if let Some(host) = save_host {
        actions.push(SidebarAction::SshSave(host));
    }
    if close_draft {
        state.ssh_draft = None;
    }
}

fn format_ssh_target(host: &SshHostEntry) -> String {
    let target = if !host.host_name.trim().is_empty() {
        host.host_name.trim()
    } else {
        host.alias.trim()
    };
    let mut s = String::new();
    if let Some(ref user) = host.user
        && !user.trim().is_empty()
    {
        s.push_str(user.trim());
        s.push('@');
    }
    s.push_str(target);
    if host.port != 22 && host.port != 0 {
        s.push(':');
        s.push_str(&host.port.to_string());
    }
    s
}

// ---------------------------------------------------------------------------
// 5. AI Sidebar Chat
// ---------------------------------------------------------------------------

fn render_ai_section(
    ui: &mut Ui<'_>,
    view: &SidebarView<'_>,
    state: &mut SidebarUiState,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    // Top compact control bar: 上下文 toggle + model label + 清空
    ui.row()
        .w_fill()
        .px(8)
        .py(6)
        .gap(6)
        .items_center()
        .justify_between()
        .children(|ui| {
            if pill_button(
                ui,
                "上下文",
                Some(IconName::Terminal),
                view.ai_include_context,
                tokens,
            )
            .clicked()
            {
                actions.push(SidebarAction::AiToggleContext(!view.ai_include_context));
            }

            if !view.ai_model_name.trim().is_empty() {
                ui.text(view.ai_model_name)
                    .mono()
                    .text_size(10.5)
                    .text_color(tokens.fg_muted)
                    .truncate();
            }

            if ui
                .button("清空")
                .icon(IconName::Trash)
                .ghost()
                .small()
                .disabled(view.ai_messages.is_empty())
                .clicked()
            {
                actions.push(SidebarAction::AiClearChat);
            }
        });

    if let Some(err) = view.ai_error
        && !err.trim().is_empty()
    {
        ui.row()
            .w_fill()
            .mx(8)
            .mb(4)
            .px(8)
            .py(5)
            .gap(6)
            .items_center()
            .rounded(tokens.radius_sm)
            .bg(tokens.error.alpha(0.14))
            .border(1, tokens.error.alpha(0.35))
            .children(|ui| {
                ui.icon(IconName::Error).size(13).text_color(tokens.error);
                ui.text(err).text_size(11.5).text_color(tokens.error);
            });
    }

    // Chat message scroll area
    ui.scroll()
        .fill()
        .scrollbar_gutter()
        .stick_to_end()
        .px(8)
        .py(6)
        .gap(8)
        .children(|ui| {
            let visible_count = view
                .ai_messages
                .iter()
                .filter(|m| m.role != ChatRole::System)
                .count();
            if visible_count == 0 {
                empty_state(ui, IconName::Sparkle, "暂无对话", None, tokens);
                return;
            }

            for msg in view.ai_messages {
                if msg.role == ChatRole::System {
                    continue;
                }
                ui.key(msg.id, |ui| match msg.role {
                    ChatRole::User => {
                        ui.column()
                            .w_fill()
                            .pl(16)
                            .items_end()
                            .children(|ui| {
                                ui.column()
                                    .px(9)
                                    .py(7)
                                    .rounded(tokens.radius_md)
                                    .bg(tokens.accent_soft)
                                    .border(1, tokens.border_focus.alpha(0.35))
                                    .children(|ui| {
                                        ui.text(&msg.content)
                                            .text_size(12.5)
                                            .text_color(tokens.fg_primary);
                                    });
                            });
                    }
                    ChatRole::Assistant => {
                        ui.column()
                            .w_fill()
                            .p(8)
                            .gap(6)
                            .rounded(tokens.radius_md)
                            .bg(tokens.panel_bg)
                            .border(1, tokens.border)
                            .children(|ui| {
                                let segments = split_markdown_segments(&msg.content);
                                for (seg_idx, seg) in segments.into_iter().enumerate() {
                                    ui.key(seg_idx, |ui| match seg {
                                        MarkdownSegment::Text(text) => {
                                            ui.text(&text)
                                                .text_size(12.5)
                                                .text_color(tokens.fg_primary);
                                        }
                                        MarkdownSegment::Code(block) => {
                                            render_ai_code_block(
                                                ui,
                                                block.language.as_deref(),
                                                &block.code,
                                                tokens,
                                                actions,
                                            );
                                        }
                                    });
                                }

                                if msg.streaming {
                                    ui.row().gap(6).items_center().children(|ui| {
                                        status_dot(ui, tokens.accent, 6.0);
                                        ui.text("生成中")
                                            .text_size(11)
                                            .text_color(tokens.fg_muted);
                                    });
                                }
                            });
                    }
                    ChatRole::System => {}
                });
            }
        });

    // Bottom composer bar
    hairline_divider(ui, tokens);
    ui.row()
        .w_fill()
        .p(8)
        .gap(6)
        .items_center()
        .children(|ui| {
            let input = ui
                .text_input(&mut state.ai_input)
                .placeholder("输入问题或命令")
                .small()
                .w_fill()
                .aria_label("AI 对话输入")
                .response();

            if view.ai_streaming {
                if ui
                    .button("停止")
                    .icon(IconName::Stop)
                    .danger()
                    .small()
                    .clicked()
                {
                    actions.push(SidebarAction::AiCancel);
                }
            } else {
                let can_send = !state.ai_input.trim().is_empty();
                let clicked = ui
                    .button("")
                    .icon(IconName::Send)
                    .icon_only()
                    .primary()
                    .small()
                    .disabled(!can_send)
                    .aria_label("发送")
                    .tooltip("发送")
                    .clicked();
                if can_send && (clicked || input.submitted()) {
                    let prompt = state.ai_input.trim().to_string();
                    state.ai_input.clear();
                    actions.push(SidebarAction::AiSend(prompt));
                }
            }
        });
}

fn render_ai_code_block(
    ui: &mut Ui<'_>,
    language: Option<&str>,
    code: &str,
    tokens: &UiTokens,
    actions: &mut Vec<SidebarAction>,
) {
    ui.column()
        .w_fill()
        .p(7)
        .gap(5)
        .rounded(tokens.radius_sm)
        .bg(tokens.surface_bg)
        .border(1, tokens.border)
        .children(|ui| {
            ui.row()
                .w_fill()
                .gap(4)
                .items_center()
                .justify_between()
                .children(|ui| {
                    ui.text(language.unwrap_or("命令"))
                        .mono()
                        .text_size(10.5)
                        .text_color(tokens.fg_muted);
                    ui.row().gap(2).items_center().children(|ui| {
                        if icon_button(ui, IconName::Copy, "复制", false, tokens).clicked() {
                            actions.push(SidebarAction::AiCodeCopy(code.to_string()));
                        }
                        if icon_button(ui, IconName::ReturnKey, "插入", false, tokens).clicked() {
                            actions.push(SidebarAction::AiCodeInsert(code.to_string()));
                        }
                        if icon_button(ui, IconName::Play, "执行", true, tokens).clicked() {
                            actions.push(SidebarAction::AiCodeRun(code.to_string()));
                        }
                    });
                });

            ui.text(code)
                .mono()
                .text_size(11.5)
                .text_color(tokens.fg_primary);
        });
}

fn single_line_preview(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short_dir_tail(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return path.trim().to_string();
    }
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}
