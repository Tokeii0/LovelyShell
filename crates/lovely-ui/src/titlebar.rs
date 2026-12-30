//! Custom frameless Win11 34px top bar with workspace switcher, profile launcher,
//! native `.drag_window()` drag region, toolbar icons, and Win11 Snap Layout window controls.

use cpui::{Align, IconName, Key, Place, Rect, Side, Ui};
use lovely_config::ShellKind;

use crate::model::{TitlebarAction, TitlebarView};
use crate::theme_bridge::UiTokens;
use crate::widgets::{hairline_divider, icon_button, rect_contains};

/// Persistent UI state owned by the custom titlebar across frames.
#[derive(Debug, Clone, Default)]
pub struct TitlebarUiState {
    pub workspace_menu_open: bool,
    pub profile_menu_open: bool,
    pub creating_workspace: bool,
    pub new_workspace_name: String,
    just_opened_ws_input: bool,
    close_hovered: bool,
}

impl TitlebarUiState {
    /// Close all open titlebar dropdowns and clear inline workspace creation input.
    pub fn close_menus(&mut self) {
        self.workspace_menu_open = false;
        self.profile_menu_open = false;
        self.creating_workspace = false;
        self.new_workspace_name.clear();
        self.just_opened_ws_input = false;
    }

    /// Toggle the workspace dropdown, closing the profile dropdown if open.
    pub fn toggle_workspace_menu(&mut self) {
        let next = !self.workspace_menu_open;
        self.close_menus();
        self.workspace_menu_open = next;
    }

    /// Toggle the shell profile launcher dropdown, closing the workspace dropdown if open.
    pub fn toggle_profile_menu(&mut self) {
        let next = !self.profile_menu_open;
        self.close_menus();
        self.profile_menu_open = next;
    }
}

/// Render the slim 34px frameless Win11 titlebar and any open titlebar dropdowns.
pub fn render_titlebar(
    ui: &mut Ui<'_>,
    view: &TitlebarView,
    state: &mut TitlebarUiState,
    tokens: &UiTokens,
) -> Vec<TitlebarAction> {
    let mut actions = Vec::new();

    if (state.workspace_menu_open || state.profile_menu_open) && ui.take_key(Key::Escape) {
        state.close_menus();
    }

    let mut ws_trigger_rect = Rect::new(0.0, 0.0, 0.0, 0.0);
    let mut profile_trigger_rect = Rect::new(0.0, 0.0, 0.0, 0.0);
    let mut opened_ws_this_frame = false;
    let mut opened_profile_this_frame = false;

    ui.column()
        .w_fill()
        .bg(tokens.chrome_bg)
        .children(|ui| {
            ui.row()
                .w_fill()
                .h(tokens.titlebar_height)
                .pl(8)
                .pr(if view.show_window_controls { 0 } else { 8 })
                .gap(4)
                .items_center()
                .children(|ui| {
                    // --- Far top-left chibi mascot icon (22×22 crisp transparent RGBA) ---
                    let app_icon = lovely_win::app_icon_bitmap();
                    let (_, mascot_resp) = ui
                        .row()
                        .w(24)
                        .h(24)
                        .mr(2)
                        .items_center()
                        .justify_center()
                        .children_with_response(|ui| {
                            ui.image(&app_icon).size(22, 22).alt("LovelyShell");
                        });
                    if mascot_resp.secondary_clicked()
                        && let Some((px, py)) = ui.pointer()
                    {
                        ui.show_window_menu(px, py);
                    }

                    // --- Left cluster: sidebar toggle, workspace switcher, new tab + profile picker ---
                    let sidebar_icon = if view.sidebar_visible {
                        IconName::Sidebar
                    } else {
                        IconName::SidebarCollapsed
                    };
                    if icon_button(ui, sidebar_icon, "侧边栏", false, tokens).clicked() {
                        actions.push(TitlebarAction::ToggleSidebar);
                    }

                    // Workspace switcher pill
                    let ws_bg = if state.workspace_menu_open {
                        tokens.active_bg
                    } else {
                        tokens.panel_bg.alpha(0.0)
                    };
                    let (_, ws_resp) = ui
                        .row()
                        .h(24)
                        .max_w(168)
                        .px(8)
                        .gap(5)
                        .items_center()
                        .rounded(tokens.radius_md)
                        .bg(ws_bg)
                        .hover(|s| s.bg(tokens.hover_bg))
                        .children_with_response(|ui| {
                            ui.icon(IconName::Folder)
                                .size(13)
                                .text_color(tokens.accent);
                            ui.text(if view.active_workspace_name.trim().is_empty() {
                                "默认"
                            } else {
                                &view.active_workspace_name
                            })
                            .text_size(12)
                            .font_medium()
                            .text_color(tokens.fg_primary)
                            .truncate();
                            ui.icon(IconName::ChevronDown)
                                .size(11)
                                .text_color(tokens.fg_muted);
                        });
                    ui.tooltip(&ws_resp, "切换工作区");
                    ws_trigger_rect = ws_resp.rect();
                    if ws_resp.clicked() {
                        state.toggle_workspace_menu();
                        opened_ws_this_frame = state.workspace_menu_open;
                    }

                    // Split new-tab button + shell profile dropdown chevron
                    ui.row()
                        .h(26)
                        .items_center()
                        .rounded(tokens.radius_md)
                        .bg(tokens.panel_bg)
                        .border(1, tokens.border)
                        .children(|ui| {
                            let plus_resp = ui
                                .button("")
                                .icon(IconName::Plus)
                                .icon_only()
                                .ghost()
                                .small()
                                .tab_stop(false)
                                .aria_label("新建标签")
                                .tooltip("新建标签")
                                .response();
                            if plus_resp.clicked() {
                                state.close_menus();
                                actions.push(TitlebarAction::NewTab(None));
                            }

                            ui.row()
                                .w(1)
                                .h(14)
                                .bg(tokens.border)
                                .children(|_| {});

                            let prof_resp = ui
                                .button("")
                                .icon(IconName::ChevronDown)
                                .icon_only()
                                .ghost()
                                .small()
                                .tab_stop(false)
                                .aria_label("选择终端")
                                .tooltip("选择终端")
                                .response();
                            profile_trigger_rect = prof_resp.rect();
                            if prof_resp.clicked() {
                                state.toggle_profile_menu();
                                opened_profile_this_frame = state.profile_menu_open;
                            }
                        });

                    // --- Center draggable window region ---
                    ui.row()
                        .w_fill()
                        .h_fill()
                        .px(12)
                        .items_center()
                        .justify_center()
                        .drag_window()
                        .children(|ui| {
                            let title = if view.active_title.trim().is_empty() {
                                "LovelyShell"
                            } else {
                                &view.active_title
                            };
                            ui.text(title)
                                .text_size(12)
                                .text_color(tokens.fg_secondary)
                                .truncate();
                        });

                    // --- Right cluster: conditional mode badges, action icons, Win11 window controls ---
                    ui.row().gap(3).items_center().children(|ui| {
                        if view.broadcast_active {
                            let (_, resp) = ui
                                .row()
                                .h(22)
                                .px(7)
                                .gap(4)
                                .items_center()
                                .rounded(tokens.radius_sm)
                                .bg(tokens.warning.alpha(0.16))
                                .border(1, tokens.warning.alpha(0.45))
                                .hover(|s| s.bg(tokens.warning.alpha(0.24)))
                                .children_with_response(|ui| {
                                    ui.icon(IconName::Zap)
                                        .size(12)
                                        .text_color(tokens.warning);
                                    ui.text("广播中")
                                        .text_size(11)
                                        .font_medium()
                                        .text_color(tokens.warning);
                                });
                            ui.tooltip(&resp, "关闭广播");
                            if resp.clicked() {
                                actions.push(TitlebarAction::ToggleBroadcast);
                            }
                        }

                        if view.zoom_active {
                            let (_, resp) = ui
                                .row()
                                .h(22)
                                .px(7)
                                .gap(4)
                                .items_center()
                                .rounded(tokens.radius_sm)
                                .bg(tokens.accent_soft)
                                .border(1, tokens.border_focus)
                                .children_with_response(|ui| {
                                    ui.icon(IconName::Expand)
                                        .size(12)
                                        .text_color(tokens.accent);
                                    ui.text("缩放中")
                                        .text_size(11)
                                        .font_medium()
                                        .text_color(tokens.accent);
                                });
                            ui.tooltip(&resp, "退出缩放");
                            if resp.clicked() {
                                actions.push(TitlebarAction::ToggleZoom);
                            }
                        }

                        if icon_button(
                            ui,
                            IconName::Prompt,
                            "命令面板",
                            false,
                            tokens,
                        )
                        .clicked()
                        {
                            state.close_menus();
                            actions.push(TitlebarAction::OpenCommandPalette);
                        }

                        if icon_button(ui, IconName::Sparkle, "AI 命令", false, tokens).clicked() {
                            state.close_menus();
                            actions.push(TitlebarAction::OpenAiInline);
                        }

                        if icon_button(ui, IconName::SplitView, "左右分屏", false, tokens)
                            .clicked()
                        {
                            actions.push(TitlebarAction::SplitHorizontal);
                        }

                        if icon_button(ui, IconName::SingleColumn, "上下分屏", false, tokens)
                            .clicked()
                        {
                            actions.push(TitlebarAction::SplitVertical);
                        }

                        if icon_button(ui, IconName::Settings, "设置", false, tokens).clicked() {
                            state.close_menus();
                            actions.push(TitlebarAction::OpenSettings);
                        }

                        if view.show_window_controls {
                            ui.row()
                                .w(1)
                                .h(16)
                                .mx(4)
                                .bg(tokens.border)
                                .children(|_| {});

                            render_window_controls(
                                ui,
                                view.window_maximized,
                                &mut state.close_hovered,
                                &mut actions,
                            );
                        }
                    });
                });

            hairline_divider(ui, tokens);
        });

    // --- Workspace dropdown overlay ---
    if state.workspace_menu_open {
        ui.key("titlebar-workspace-dropdown", |ui| {
            render_workspace_dropdown(
                ui,
                view,
                state,
                ws_trigger_rect,
                opened_ws_this_frame,
                tokens,
                &mut actions,
            );
        });
    }

    // --- Shell profile picker dropdown overlay ---
    if state.profile_menu_open {
        ui.key("titlebar-profile-dropdown", |ui| {
            render_profile_dropdown(
                ui,
                view,
                state,
                profile_trigger_rect,
                opened_profile_this_frame,
                tokens,
                &mut actions,
            );
        });
    }

    actions
}

fn render_window_controls(
    ui: &mut Ui<'_>,
    window_maximized: bool,
    close_hovered: &mut bool,
    actions: &mut Vec<TitlebarAction>,
) {
    ui.row().h_fill().gap(2).pr(4).items_center().children(|ui| {
        let min_btn = ui
            .button("")
            .icon(IconName::Minus)
            .icon_only()
            .ghost()
            .small()
            .tab_stop(false)
            .w(34)
            .aria_label("最小化")
            .tooltip("最小化")
            .response();
        if min_btn.clicked() {
            actions.push(TitlebarAction::MinimizeWindow);
        }

        let max_icon = if window_maximized {
            IconName::WindowRestore
        } else {
            IconName::WindowMaximize
        };
        let max_label = if window_maximized { "还原" } else { "最大化" };
        let max_btn = ui
            .button("")
            .icon(max_icon)
            .icon_only()
            .ghost()
            .small()
            .tab_stop(false)
            .maximize_button()
            .w(34)
            .aria_label(max_label)
            .tooltip(max_label)
            .response();
        if max_btn.clicked() {
            actions.push(TitlebarAction::ToggleMaximizeWindow);
        }

        let mut close_el = ui
            .button("")
            .icon(IconName::Close)
            .icon_only()
            .small()
            .tab_stop(false)
            .w(34)
            .aria_label("关闭")
            .tooltip("关闭");
        close_el = if *close_hovered {
            close_el.danger()
        } else {
            close_el.ghost()
        };
        let close_btn = close_el.response();
        *close_hovered = close_btn.hovered() || close_btn.pressed();
        if close_btn.clicked() {
            actions.push(TitlebarAction::CloseWindow);
        }
    });
}

fn render_workspace_dropdown(
    ui: &mut Ui<'_>,
    view: &TitlebarView,
    state: &mut TitlebarUiState,
    trigger_rect: Rect,
    opened_this_frame: bool,
    tokens: &UiTokens,
    actions: &mut Vec<TitlebarAction>,
) {
    let place = if trigger_rect.w > 0.0 {
        Place::Anchored {
            anchor: trigger_rect,
            side: Side::Bottom,
            align: Align::Start,
        }
    } else {
        Place::At(70.0, tokens.titlebar_height + 4.0)
    };

    let mut close_after = false;

    let (_, card_resp) = ui
        .overlay(place)
        .w(248)
        .bg(tokens.elevated_bg)
        .border(1, tokens.border)
        .rounded(tokens.radius_md)
        .shadow_lg()
        .p(4)
        .gap(2)
        .children_with_response(|ui| {
            for ws in &view.workspaces {
                let row_bg = if ws.active {
                    tokens.active_bg
                } else {
                    tokens.elevated_bg.alpha(0.0)
                };
                let (_, row_resp) = ui.key(ws.id, |ui| {
                    ui.row()
                        .w_fill()
                        .h(28)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(tokens.radius_sm)
                        .bg(row_bg)
                        .hover(|s| s.bg(tokens.hover_bg))
                        .children_with_response(|ui| {
                            if ws.active {
                                ui.icon(IconName::Check)
                                    .size(12)
                                    .text_color(tokens.accent);
                            } else {
                                ui.row().w(12).h(12).children(|_| {});
                            }
                            ui.text(&ws.name)
                                .text_size(12.5)
                                .text_color(tokens.fg_primary)
                                .when(ws.active, |t| t.font_medium())
                                .truncate();
                            ui.spacer();
                            ui.text(ws.tab_count.to_string())
                                .mono()
                                .text_size(11)
                                .text_color(tokens.fg_muted);
                        })
                });
                if row_resp.clicked() {
                    actions.push(TitlebarAction::SwitchWorkspace(ws.id));
                    close_after = true;
                }
            }

            if !view.workspaces.is_empty() {
                ui.row().w_fill().py(2).children(|ui| {
                    hairline_divider(ui, tokens);
                });
            }

            if state.creating_workspace {
                ui.row()
                    .w_fill()
                    .px(4)
                    .py(3)
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        let input = ui
                            .text_input(&mut state.new_workspace_name)
                            .placeholder("工作区名称")
                            .small()
                            .w_fill()
                            .autofocus()
                            .aria_label("新工作区名称")
                            .response();
                        if state.just_opened_ws_input {
                            ui.focus(&input);
                            state.just_opened_ws_input = false;
                        }
                        let submit_clicked = ui
                            .button("创建")
                            .icon(IconName::Check)
                            .primary()
                            .small()
                            .clicked();
                        let cancel_clicked =
                            icon_button(ui, IconName::Close, "取消", false, tokens).clicked();
                        if cancel_clicked {
                            state.creating_workspace = false;
                            state.new_workspace_name.clear();
                        } else if input.submitted() || submit_clicked {
                            let name = state.new_workspace_name.trim().to_string();
                            if !name.is_empty() {
                                actions.push(TitlebarAction::CreateWorkspace(name));
                                close_after = true;
                            }
                        }
                    });
            } else {
                let (_, add_resp) = ui
                    .row()
                    .w_fill()
                    .h(28)
                    .px(8)
                    .gap(6)
                    .items_center()
                    .rounded(tokens.radius_sm)
                    .hover(|s| s.bg(tokens.hover_bg))
                    .children_with_response(|ui| {
                        ui.icon(IconName::Plus)
                            .size(13)
                            .text_color(tokens.accent);
                        ui.text("新建工作区")
                            .text_size(12.5)
                            .text_color(tokens.fg_primary);
                    });
                if add_resp.clicked() {
                    state.creating_workspace = true;
                    state.new_workspace_name.clear();
                    state.just_opened_ws_input = true;
                }
            }
        });

    if !opened_this_frame && clicked_outside_rects(ui, card_resp.rect(), trigger_rect) {
        close_after = true;
    }

    if close_after {
        state.close_menus();
    }
}

fn render_profile_dropdown(
    ui: &mut Ui<'_>,
    view: &TitlebarView,
    state: &mut TitlebarUiState,
    trigger_rect: Rect,
    opened_this_frame: bool,
    tokens: &UiTokens,
    actions: &mut Vec<TitlebarAction>,
) {
    let place = if trigger_rect.w > 0.0 {
        Place::Anchored {
            anchor: trigger_rect,
            side: Side::Bottom,
            align: Align::Start,
        }
    } else {
        Place::At(160.0, tokens.titlebar_height + 4.0)
    };

    let mut close_after = false;

    let (_, card_resp) = ui
        .overlay(place)
        .w(212)
        .bg(tokens.elevated_bg)
        .border(1, tokens.border)
        .rounded(tokens.radius_md)
        .shadow_lg()
        .p(4)
        .gap(2)
        .children_with_response(|ui| {
            if view.profiles.is_empty() {
                let (_, row_resp) = ui
                    .row()
                    .w_fill()
                    .h(28)
                    .px(8)
                    .gap(8)
                    .items_center()
                    .rounded(tokens.radius_sm)
                    .hover(|s| s.bg(tokens.hover_bg))
                    .children_with_response(|ui| {
                        ui.icon(IconName::Terminal)
                            .size(13)
                            .text_color(tokens.fg_secondary);
                        ui.text("默认终端")
                            .text_size(12.5)
                            .text_color(tokens.fg_primary);
                    });
                if row_resp.clicked() {
                    actions.push(TitlebarAction::NewTab(None));
                    close_after = true;
                }
            } else {
                for prof in &view.profiles {
                    let (_, row_resp) = ui.key(&prof.id, |ui| {
                        ui.row()
                            .w_fill()
                            .h(28)
                            .px(8)
                            .gap(8)
                            .items_center()
                            .rounded(tokens.radius_sm)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .children_with_response(|ui| {
                                ui.icon(shell_icon(prof.shell_kind))
                                    .size(13)
                                    .text_color(tokens.fg_secondary);
                                ui.text(&prof.name)
                                    .text_size(12.5)
                                    .text_color(tokens.fg_primary)
                                    .truncate();
                            })
                    });
                    if row_resp.clicked() {
                        actions.push(TitlebarAction::NewTab(Some(prof.id.clone())));
                        close_after = true;
                    }
                }
            }
        });

    if !opened_this_frame && clicked_outside_rects(ui, card_resp.rect(), trigger_rect) {
        close_after = true;
    }

    if close_after {
        state.close_menus();
    }
}

fn clicked_outside_rects(ui: &Ui<'_>, card_rect: Rect, trigger_rect: Rect) -> bool {
    if !ui.input().pressed || card_rect.w <= 0.0 {
        return false;
    }
    let Some((px, py)) = ui.pointer() else {
        return false;
    };
    !rect_contains(card_rect, px, py) && !rect_contains(trigger_rect, px, py)
}

fn shell_icon(kind: ShellKind) -> IconName {
    match kind {
        ShellKind::Pwsh | ShellKind::PowerShell5 | ShellKind::NuShell => IconName::Terminal,
        ShellKind::Cmd => IconName::Prompt,
        ShellKind::Wsl => IconName::Containers,
        ShellKind::GitBash => IconName::GitBranch,
        ShellKind::Custom => IconName::FileShell,
    }
}
