//! Crisp 26px bottom status bar displaying CWD, Git status, active Shell profile,
//! last OSC 133 command status / AI diagnosis shortcut, active mode pills, dimensions, and encoding.

use cpui::{Align, CursorIcon, IconName, Side, Ui};

use crate::model::{LastCommandStatus, StatusbarAction, StatusbarVersionBadge, StatusbarView};
use crate::sidebar::shell_kind_icon;
use crate::theme_bridge::UiTokens;
use crate::widgets::{hairline_divider, status_dot};

/// Render the 26px bottom status bar (without version badge).
pub fn render_statusbar(
    ui: &mut Ui<'_>,
    view: &StatusbarView,
    tokens: &UiTokens,
) -> Vec<StatusbarAction> {
    render_statusbar_with_version(ui, view, None, tokens).0
}

/// Render the 26px bottom status bar with an optional far-right version / update availability pill.
///
/// Returns `(actions, open_update_clicked)`.
pub fn render_statusbar_with_version(
    ui: &mut Ui<'_>,
    view: &StatusbarView,
    version: Option<&StatusbarVersionBadge>,
    tokens: &UiTokens,
) -> (Vec<StatusbarAction>, bool) {
    let mut actions = Vec::new();
    let mut open_update_clicked = false;

    ui.column()
        .w_fill()
        .bg(tokens.chrome_bg)
        .children(|ui| {
            hairline_divider(ui, tokens);

            ui.row()
                .w_fill()
                .h(tokens.statusbar_height)
                .px(10)
                .gap(8)
                .items_center()
                .children(|ui| {
                    // --- Left cluster: CWD, Git badge, Shell profile badge ---
                    if let Some(ref cwd) = view.cwd
                        && !cwd.trim().is_empty()
                    {
                        let display = shorten_path(cwd, 42);
                        let (_, cwd_resp) = ui
                            .row()
                            .h(20)
                            .px(6)
                            .gap(5)
                            .items_center()
                            .rounded(tokens.radius_sm)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .children_with_response(|ui| {
                                ui.icon(IconName::Folder)
                                    .size(12)
                                    .text_color(tokens.fg_muted);
                                ui.text(&display)
                                    .mono()
                                    .text_size(11.5)
                                    .text_color(tokens.fg_secondary)
                                    .truncate();
                            });
                        ui.tooltip(&cwd_resp, cwd);
                        if cwd_resp.secondary_clicked() {
                            actions.push(StatusbarAction::RevealCwdInExplorer(cwd.clone()));
                        } else if cwd_resp.clicked() {
                            actions.push(StatusbarAction::CopyCwd(cwd.clone()));
                        }
                    }

                    if let Some(ref git) = view.git
                        && !git.branch.trim().is_empty()
                    {
                        let git_color = if git.dirty {
                            tokens.warning
                        } else {
                            tokens.accent
                        };
                        ui.row()
                            .h(20)
                            .px(6)
                            .gap(4)
                            .items_center()
                            .rounded(tokens.radius_sm)
                            .bg(tokens.panel_bg)
                            .children(|ui| {
                                ui.icon(IconName::GitBranch)
                                    .size(11.5)
                                    .text_color(git_color);
                                ui.text(git.badge())
                                    .mono()
                                    .text_size(11.5)
                                    .text_color(tokens.fg_secondary);
                            });
                    }

                    if !view.profile_name.trim().is_empty() {
                        let (_, prof_resp) = ui
                            .row()
                            .h(20)
                            .px(6)
                            .gap(4)
                            .items_center()
                            .rounded(tokens.radius_sm)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .children_with_response(|ui| {
                                ui.icon(shell_kind_icon(view.shell_kind))
                                    .size(11.5)
                                    .text_color(tokens.fg_muted);
                                ui.text(&view.profile_name)
                                    .text_size(11.5)
                                    .text_color(tokens.fg_secondary);
                            });

                        if view.profiles.len() > 1 {
                            ui.dropdown_menu(&prof_resp)
                                .side(Side::Top)
                                .align(Align::Start)
                                .children(|ui| {
                                    for prof in &view.profiles {
                                        let checked = prof.id == view.profile_id;
                                        if ui
                                            .menu_item(&prof.name)
                                            .icon(shell_kind_icon(prof.shell_kind))
                                            .checked(checked)
                                            .clicked()
                                            && !checked
                                        {
                                            actions.push(StatusbarAction::SwitchProfile(
                                                prof.id.clone(),
                                            ));
                                        }
                                    }
                                });
                        }
                    }

                    ui.spacer();

                    // --- Right cluster: OSC 133 last command, active mode pills, dimensions, encoding ---
                    if let Some(ref cmd) = view.last_command {
                        render_last_command_status(ui, cmd, tokens, &mut actions);
                    }

                    if view.broadcast_active {
                        let (_, resp) = ui
                            .row()
                            .h(18)
                            .px(6)
                            .gap(4)
                            .items_center()
                            .rounded(tokens.radius_sm)
                            .bg(tokens.warning.alpha(0.16))
                            .hover(|s| s.bg(tokens.warning.alpha(0.24)))
                            .children_with_response(|ui| {
                                ui.text("广播中")
                                    .text_size(11)
                                    .font_medium()
                                    .text_color(tokens.warning);
                            });
                        ui.tooltip(&resp, "关闭广播");
                        if resp.clicked() {
                            actions.push(StatusbarAction::ToggleBroadcast);
                        }
                    }

                    if view.zoom_active {
                        let (_, resp) = ui
                            .row()
                            .h(18)
                            .px(6)
                            .gap(4)
                            .items_center()
                            .rounded(tokens.radius_sm)
                            .bg(tokens.accent_soft)
                            .children_with_response(|ui| {
                                ui.text("缩放中")
                                    .text_size(11)
                                    .font_medium()
                                    .text_color(tokens.accent);
                            });
                        ui.tooltip(&resp, "退出缩放");
                        if resp.clicked() {
                            actions.push(StatusbarAction::ToggleZoom);
                        }
                    }

                    ui.text(format!("{}×{}", view.cols, view.rows))
                        .mono()
                        .text_size(11)
                        .text_color(tokens.fg_muted);

                    let enc = if view.encoding.trim().is_empty() {
                        "UTF-8"
                    } else {
                        view.encoding.trim()
                    };
                    ui.text(enc)
                        .mono()
                        .text_size(11)
                        .text_color(tokens.fg_muted);

                    if let Some(ver) = version
                        && render_version_badge(ui, ver, tokens)
                    {
                        open_update_clicked = true;
                    }
                });
        });

    (actions, open_update_clicked)
}

fn format_version_tag(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        "v0.0.0".into()
    } else {
        format!("v{trimmed}")
    }
}

fn render_version_badge(
    ui: &mut Ui<'_>,
    badge: &StatusbarVersionBadge,
    tokens: &UiTokens,
) -> bool {
    if let Some(ref avail) = badge.available_version
        && !avail.trim().is_empty()
    {
        let tag = format_version_tag(avail);
        let tip = format!("发现新版本 {tag}");
        let (_, resp) = ui
            .row()
            .h(19)
            .px(6)
            .gap(4)
            .items_center()
            .rounded(tokens.radius_sm)
            .bg(tokens.accent_soft)
            .border(1, tokens.border_focus.alpha(0.65))
            .hover(|s| s.bg(tokens.active_bg))
            .children_with_response(|ui| {
                ui.icon(IconName::Download)
                    .size(11)
                    .text_color(tokens.accent);
                ui.text(&tag)
                    .mono()
                    .text_size(11)
                    .font_medium()
                    .text_color(tokens.accent);
            });
        ui.tooltip(&resp, &tip);
        if resp.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        return resp.clicked();
    }

    let cur_tag = format_version_tag(&badge.current_version);
    let tip = if badge.checking {
        "正在检查更新"
    } else {
        "检查更新"
    };
    let (_, resp) = ui
        .row()
        .h(19)
        .px(5)
        .gap(4)
        .items_center()
        .rounded(tokens.radius_sm)
        .hover(|s| s.bg(tokens.hover_bg))
        .children_with_response(|ui| {
            if badge.checking {
                ui.spinner().size(10);
            }
            ui.text(&cur_tag)
                .mono()
                .text_size(11.5)
                .text_color(tokens.fg_muted);
        });
    ui.tooltip(&resp, tip);
    if resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    resp.clicked()
}

fn render_last_command_status(
    ui: &mut Ui<'_>,
    cmd: &LastCommandStatus,
    tokens: &UiTokens,
    actions: &mut Vec<StatusbarAction>,
) {
    if cmd.running {
        ui.row()
            .h(18)
            .px(6)
            .gap(5)
            .items_center()
            .rounded(tokens.radius_sm)
            .bg(tokens.accent_soft)
            .children(|ui| {
                status_dot(ui, tokens.gutter_running, 6.0);
                ui.text("运行中")
                    .text_size(11)
                    .text_color(tokens.accent);
            });
        return;
    }

    match cmd.exit_code {
        Some(code) if code != 0 => {
            let label = match cmd.duration_ms {
                Some(ms) => format!("{code} · {}", LastCommandStatus::format_duration(ms)),
                None => code.to_string(),
            };
            let (_, resp) = ui
                .row()
                .h(19)
                .px(6)
                .gap(4)
                .items_center()
                .rounded(tokens.radius_sm)
                .bg(tokens.error.alpha(0.14))
                .border(1, tokens.error.alpha(0.35))
                .hover(|s| s.bg(tokens.error.alpha(0.22)))
                .children_with_response(|ui| {
                    ui.icon(IconName::Close)
                        .size(11)
                        .text_color(tokens.error);
                    ui.text(&label)
                        .mono()
                        .text_size(11)
                        .font_medium()
                        .text_color(tokens.error);
                    ui.icon(IconName::Sparkle)
                        .size(11)
                        .text_color(tokens.error);
                });
            ui.tooltip(&resp, "AI 诊断");
            if resp.clicked() {
                actions.push(StatusbarAction::DiagnoseLastError(cmd.command_id));
            }
        }
        _ => {
            let dur = cmd
                .duration_ms
                .map(LastCommandStatus::format_duration)
                .unwrap_or_else(|| "0ms".into());
            ui.row()
                .h(18)
                .px(5)
                .gap(4)
                .items_center()
                .children(|ui| {
                    ui.icon(IconName::Check)
                        .size(11)
                        .text_color(tokens.success);
                    ui.text(&dur)
                        .mono()
                        .text_size(11)
                        .text_color(tokens.fg_muted);
                });
        }
    }
}

/// Safely shorten long Windows/POSIX paths for the bottom status bar without breaking UTF-8.
pub(crate) fn shorten_path(path: &str, max_chars: usize) -> String {
    let trimmed = path.trim();
    let count = trimmed.chars().count();
    if count <= max_chars || max_chars < 6 {
        return trimmed.to_string();
    }
    let keep_tail = max_chars - 2;
    let skip = count - keep_tail;
    let tail = match trimmed.char_indices().nth(skip) {
        Some((byte_idx, _)) => &trimmed[byte_idx..],
        None => trimmed,
    };
    format!("…{tail}")
}
