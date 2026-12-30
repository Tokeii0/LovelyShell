//! Floating in-pane overlays: live regex search pill (`Ctrl+Shift+F`),
//! inline AI command capsule (`Ctrl+K`), OSC 133 gutter menu, and transient feedback toast.

use cpui::{IconName, Key, Place, Rect, Ui};
use lovely_ai::{InlineAiMode, MarkdownSegment, split_markdown_segments};
use lovely_term::GutterCommandStatus;

use crate::model::{
    GutterMenuState, InlineAiOverlayState, LastCommandStatus, OverlayAction, SearchOverlayState,
    ToastState, ToastTone, UpdateModalAction, UpdateModalPhase, UpdateModalState,
};
use crate::theme_bridge::UiTokens;
use crate::widgets::{
    hairline_divider, icon_button, keycap_badge, modal_backdrop, modal_card, pill_button,
    rect_contains, status_dot,
};

// ---------------------------------------------------------------------------
// 1. Live Regex Search Pill (Ctrl+Shift+F)
// ---------------------------------------------------------------------------

/// Render the top-right floating terminal search bar.
pub fn render_search_bar(
    ui: &mut Ui<'_>,
    state: &mut SearchOverlayState,
    tokens: &UiTokens,
) -> Vec<OverlayAction> {
    let mut actions = Vec::new();
    if !state.open {
        return actions;
    }

    if ui.take_key(Key::Escape) {
        state.close();
        actions.push(OverlayAction::SearchClose);
        return actions;
    }

    let (win_w, _) = ui.window_size();
    let bar_w = (win_w - 32.0).clamp(280.0, 392.0);
    let x = (win_w - bar_w - 16.0).max(16.0);
    let y = tokens.titlebar_height + 10.0;

    let just_opened = state.just_opened;
    state.just_opened = false;

    let mut close_now = false;
    let mut emit_query_changed = false;

    ui.key("overlay-search-bar", |ui| {
        ui.overlay(Place::At(x, y))
            .w(bar_w)
            .bg(tokens.elevated_bg)
            .border(1, tokens.border)
            .rounded(tokens.radius_lg)
            .shadow_md()
            .px(8)
            .py(5)
            .children(|ui| {
                ui.row().w_fill().gap(4).items_center().children(|ui| {
                    ui.icon(IconName::Search)
                        .size(14)
                        .text_color(tokens.fg_muted);

                    let input = ui
                        .text_input(&mut state.query)
                        .placeholder("搜索")
                        .small()
                        .w_fill()
                        .unframed()
                        .autofocus()
                        .aria_label("搜索终端")
                        .response();
                    if just_opened {
                        ui.focus(&input);
                    }
                    if input.changed() {
                        emit_query_changed = true;
                    }
                    if input.submitted() {
                        if ui.input().shift {
                            actions.push(OverlayAction::SearchPrev);
                        } else {
                            actions.push(OverlayAction::SearchNext);
                        }
                    }

                    // Regex toggle
                    if icon_button(
                        ui,
                        IconName::Regex,
                        "正则表达式",
                        state.regex_enabled,
                        tokens,
                    )
                    .clicked()
                    {
                        state.regex_enabled = !state.regex_enabled;
                        emit_query_changed = true;
                    }

                    // Case-sensitive toggle
                    if icon_button(
                        ui,
                        IconName::Font,
                        "区分大小写",
                        state.case_sensitive,
                        tokens,
                    )
                    .clicked()
                    {
                        state.case_sensitive = !state.case_sensitive;
                        emit_query_changed = true;
                    }

                    ui.text(state.count_label())
                        .mono()
                        .text_size(11.5)
                        .text_color(tokens.fg_muted);

                    if icon_button(ui, IconName::ChevronUp, "上一个", false, tokens).clicked() {
                        actions.push(OverlayAction::SearchPrev);
                    }
                    if icon_button(ui, IconName::ChevronDown, "下一个", false, tokens).clicked() {
                        actions.push(OverlayAction::SearchNext);
                    }
                    if icon_button(ui, IconName::Close, "关闭搜索", false, tokens).clicked() {
                        close_now = true;
                    }
                });
            });
    });

    if emit_query_changed {
        actions.push(OverlayAction::SearchQueryChanged {
            query: state.query.clone(),
            regex_enabled: state.regex_enabled,
            case_sensitive: state.case_sensitive,
        });
    }

    if close_now {
        state.close();
        actions.push(OverlayAction::SearchClose);
    }

    actions
}

// ---------------------------------------------------------------------------
// 2. Inline AI Command Capsule (Ctrl+K)
// ---------------------------------------------------------------------------

/// Render the `Ctrl+K` inline AI command generation / explanation card centered over the window.
pub fn render_ai_inline_overlay(
    ui: &mut Ui<'_>,
    state: &mut InlineAiOverlayState,
    tokens: &UiTokens,
) -> Vec<OverlayAction> {
    render_ai_inline_overlay_in_rect(ui, state, tokens, None)
}

/// Render the `Ctrl+K` inline AI command generation / explanation card centered horizontally
/// inside `viewport_rect` when `Some(vp)` (`vp.w > 100.0`), falling back to the full window.
pub fn render_ai_inline_overlay_in_rect(
    ui: &mut Ui<'_>,
    state: &mut InlineAiOverlayState,
    tokens: &UiTokens,
    viewport_rect: Option<Rect>,
) -> Vec<OverlayAction> {
    let mut actions = Vec::new();
    if !state.open {
        return actions;
    }

    if ui.take_key(Key::Escape) {
        if state.streaming {
            actions.push(OverlayAction::AiInlineCancel);
        }
        state.close();
        actions.push(OverlayAction::AiInlineClose);
        return actions;
    }

    let (win_w, _) = ui.window_size();
    let (area_x, area_y, area_w) = match viewport_rect {
        Some(vp) if vp.w > 100.0 => (vp.x, vp.y, vp.w),
        _ => (0.0, tokens.titlebar_height, win_w.max(1.0)),
    };
    let card_w = (area_w - 48.0)
        .clamp(440.0, 620.0)
        .min((win_w - 24.0).max(280.0));
    let x = (area_x + (area_w - card_w) * 0.5).clamp(12.0, (win_w - card_w - 12.0).max(12.0));
    let y = area_y + 20.0;

    let just_opened = state.just_opened;
    state.just_opened = false;

    let mut close_now = false;
    let mut cancel_now = false;

    ui.key("overlay-ai-inline", |ui| {
        ui.overlay(Place::At(x, y))
            .w(card_w)
            .bg(tokens.elevated_bg)
            .border(1, tokens.border)
            .rounded(12.0)
            .shadow_lg()
            .children(|ui| {
                // Row 1: Segmented mode pills (`生成` / `解释`) on left + `Esc` badge & close on right
                ui.row()
                    .w_fill()
                    .px(12)
                    .py(8)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        for mode in [InlineAiMode::Generate, InlineAiMode::Explain] {
                            let active = state.mode == mode;
                            let icon = match mode {
                                InlineAiMode::Generate => IconName::Sparkle,
                                InlineAiMode::Explain => IconName::Lightbulb,
                            };
                            let resp = ui.key(mode.label(), |ui| {
                                pill_button(ui, mode.label(), Some(icon), active, tokens)
                            });
                            if resp.clicked() && !active {
                                state.mode = mode;
                                actions.push(OverlayAction::AiInlineModeChanged(mode));
                            }
                        }

                        ui.spacer();
                        keycap_badge(ui, "Esc", tokens);

                        if icon_button(ui, IconName::Close, "关闭", false, tokens).clicked() {
                            if state.streaming {
                                cancel_now = true;
                            }
                            close_now = true;
                        }
                    });

                hairline_divider(ui, tokens);

                // Row 2: Clean unobstructed prompt input + primary `发送` / danger `停止`
                ui.row()
                    .w_fill()
                    .px(12)
                    .py(8)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        let placeholder = match state.mode {
                            InlineAiMode::Generate => "描述要执行的命令",
                            InlineAiMode::Explain => "输入要解释的命令",
                        };
                        let input = ui
                            .text_input(&mut state.prompt)
                            .placeholder(placeholder)
                            .w_fill()
                            .unframed()
                            .autofocus()
                            .aria_label("AI 命令输入")
                            .response();
                        if just_opened {
                            ui.focus(&input);
                        }

                        if state.streaming {
                            if ui
                                .button("停止")
                                .icon(IconName::Stop)
                                .danger()
                                .small()
                                .clicked()
                            {
                                cancel_now = true;
                            }
                        } else {
                            let can_submit = !state.prompt.trim().is_empty();
                            let submit_clicked = ui
                                .button("发送")
                                .icon(IconName::Send)
                                .primary()
                                .small()
                                .disabled(!can_submit)
                                .clicked();
                            if can_submit && (submit_clicked || input.submitted()) {
                                actions.push(OverlayAction::AiInlineSubmit {
                                    mode: state.mode,
                                    prompt: state.prompt.trim().to_string(),
                                });
                            }
                        }
                    });

                // Concise error strip if any
                if let Some(ref err) = state.error
                    && !err.trim().is_empty()
                {
                    hairline_divider(ui, tokens);
                    ui.row()
                        .w_fill()
                        .px(12)
                        .py(8)
                        .gap(6)
                        .items_center()
                        .bg(tokens.error.alpha(0.12))
                        .children(|ui| {
                            ui.icon(IconName::Error).size(13).text_color(tokens.error);
                            ui.text(err).text_size(12).text_color(tokens.error);
                        });
                }

                // Streaming / completed result preview card
                let has_response = !state.response.trim().is_empty();
                if state.streaming || has_response {
                    hairline_divider(ui, tokens);

                    ui.scroll()
                        .w_fill()
                        .max_h(240)
                        .scrollbar_gutter()
                        .px(12)
                        .py(10)
                        .gap(8)
                        .children(|ui| {
                            if has_response {
                                let segments = split_markdown_segments(&state.response);
                                for (idx, seg) in segments.into_iter().enumerate() {
                                    ui.key(idx, |ui| match seg {
                                        MarkdownSegment::Text(text) => {
                                            ui.text(&text)
                                                .text_size(12.5)
                                                .text_color(tokens.fg_secondary);
                                        }
                                        MarkdownSegment::Code(block) => {
                                            ui.column()
                                                .w_fill()
                                                .p(10)
                                                .rounded(8.0)
                                                .bg(tokens.panel_bg)
                                                .border(1, tokens.border)
                                                .children(|ui| {
                                                    ui.text(&block.code)
                                                        .mono()
                                                        .text_size(12)
                                                        .text_color(tokens.fg_primary);
                                                });
                                        }
                                    });
                                }
                            }

                            if state.streaming {
                                ui.row().gap(6).items_center().children(|ui| {
                                    status_dot(ui, tokens.accent, 6.0);
                                    ui.text("生成中")
                                        .text_size(11.5)
                                        .text_color(tokens.fg_muted);
                                });
                            }
                        });

                    hairline_divider(ui, tokens);

                    let extracted = state.primary_command();
                    ui.row()
                        .w_fill()
                        .px(12)
                        .py(8)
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
                                if state.streaming {
                                    cancel_now = true;
                                }
                                close_now = true;
                            }

                            if !state.streaming {
                                if let Some(cmd) = extracted {
                                    if ui
                                        .button("复制")
                                        .icon(IconName::Copy)
                                        .ghost()
                                        .small()
                                        .clicked()
                                    {
                                        actions.push(OverlayAction::AiInlineCopy(cmd.clone()));
                                    }
                                    if ui
                                        .button("插入")
                                        .icon(IconName::ReturnKey)
                                        .outline()
                                        .small()
                                        .clicked()
                                    {
                                        actions.push(OverlayAction::AiInlineInsert(cmd.clone()));
                                        close_now = true;
                                    }
                                    if ui
                                        .button("执行")
                                        .icon(IconName::Play)
                                        .primary()
                                        .small()
                                        .clicked()
                                    {
                                        actions.push(OverlayAction::AiInlineExecute(cmd));
                                        close_now = true;
                                    }
                                } else if has_response
                                    && ui
                                        .button("复制")
                                        .icon(IconName::Copy)
                                        .ghost()
                                        .small()
                                        .clicked()
                                {
                                    actions.push(OverlayAction::AiInlineCopy(
                                        state.response.trim().to_string(),
                                    ));
                                }
                            }
                        });
                }
            });
    });

    if cancel_now {
        actions.push(OverlayAction::AiInlineCancel);
    }
    if close_now {
        state.close();
        actions.push(OverlayAction::AiInlineClose);
    }

    actions
}

// ---------------------------------------------------------------------------
// 3. OSC 133 Command Gutter Popover Menu
// ---------------------------------------------------------------------------

/// Render the floating popover card anchored at a clicked OSC 133 command gutter dot.
pub fn render_gutter_menu(
    ui: &mut Ui<'_>,
    state: &GutterMenuState,
    tokens: &UiTokens,
) -> Vec<OverlayAction> {
    let mut actions = Vec::new();
    if !state.open {
        return actions;
    }
    let (Some(pane_id), Some(mark)) = (state.pane_id, state.mark.as_ref()) else {
        return actions;
    };

    if ui.take_key(Key::Escape) {
        actions.push(OverlayAction::GutterClose);
        return actions;
    }

    let (win_w, win_h) = ui.window_size();
    let menu_w = 200.0_f32;
    let x = state.anchor.0.clamp(8.0, (win_w - menu_w - 8.0).max(8.0));
    let y = state.anchor.1.clamp(8.0, (win_h - 196.0).max(8.0));

    let failed = matches!(mark.status, GutterCommandStatus::Failed(_))
        || mark.exit_code.is_some_and(|c| c != 0);
    let has_cmd = !state.command_text.trim().is_empty();
    let command_id = mark.command_id;

    let (dot_color, status_text) = match mark.status {
        GutterCommandStatus::Running => (tokens.gutter_running, "运行中".to_string()),
        GutterCommandStatus::Success => {
            let s = match mark.duration_ms {
                Some(ms) => format!("已完成 · {}", LastCommandStatus::format_duration(ms)),
                None => "已完成".to_string(),
            };
            (tokens.gutter_success, s)
        }
        GutterCommandStatus::Failed(code) => {
            let s = match mark.duration_ms {
                Some(ms) => format!("退出码 {code} · {}", LastCommandStatus::format_duration(ms)),
                None => format!("退出码 {code}"),
            };
            (tokens.gutter_error, s)
        }
        GutterCommandStatus::Cancelled => (tokens.warning, "已中断".to_string()),
    };

    let mut picked_action = false;

    let (_, card_resp) = ui.key("overlay-gutter-menu", |ui| {
        ui.overlay(Place::At(x, y))
            .w(menu_w)
            .bg(tokens.elevated_bg)
            .border(1, tokens.border)
            .rounded(tokens.radius_md)
            .shadow_lg()
            .p(4)
            .gap(2)
            .children_with_response(|ui| {
                // Compact status summary header
                ui.row()
                    .w_fill()
                    .px(8)
                    .py(5)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        status_dot(ui, dot_color, 6.0);
                        ui.text(&status_text)
                            .mono()
                            .text_size(11)
                            .text_color(tokens.fg_muted)
                            .truncate();
                    });

                hairline_divider(ui, tokens);

                if gutter_menu_row(
                    ui,
                    "复制命令",
                    IconName::Copy,
                    !has_cmd,
                    tokens.fg_primary,
                    tokens,
                ) {
                    actions.push(OverlayAction::GutterCopyCommand {
                        pane_id,
                        command_id,
                    });
                    picked_action = true;
                }
                if gutter_menu_row(
                    ui,
                    "复制输出",
                    IconName::Clipboard,
                    !state.has_output,
                    tokens.fg_primary,
                    tokens,
                ) {
                    actions.push(OverlayAction::GutterCopyOutput {
                        pane_id,
                        command_id,
                    });
                    picked_action = true;
                }
                if gutter_menu_row(
                    ui,
                    "重新执行",
                    IconName::Play,
                    !has_cmd,
                    tokens.fg_primary,
                    tokens,
                ) {
                    actions.push(OverlayAction::GutterRerun {
                        pane_id,
                        command_id,
                    });
                    picked_action = true;
                }

                if failed {
                    ui.row().w_fill().py(2).children(|ui| {
                        hairline_divider(ui, tokens);
                    });
                    if gutter_menu_row(
                        ui,
                        "AI 诊断",
                        IconName::Sparkle,
                        false,
                        tokens.accent,
                        tokens,
                    ) {
                        actions.push(OverlayAction::GutterAiDiagnose {
                            pane_id,
                            command_id,
                        });
                        picked_action = true;
                    }
                }
            })
    });

    if picked_action || clicked_outside(ui, card_resp.rect()) {
        actions.push(OverlayAction::GutterClose);
    }

    actions
}

fn gutter_menu_row(
    ui: &mut Ui<'_>,
    label: &str,
    icon: IconName,
    disabled: bool,
    fg: cpui::Color,
    tokens: &UiTokens,
) -> bool {
    let text_color = if disabled { tokens.fg_muted } else { fg };
    let (_, resp) = ui
        .row()
        .w_fill()
        .h(28)
        .px(8)
        .gap(8)
        .items_center()
        .rounded(tokens.radius_sm)
        .disabled(disabled)
        .when(!disabled, |r| r.hover(|s| s.bg(tokens.hover_bg)))
        .children_with_response(|ui| {
            ui.icon(icon).size(13).text_color(text_color);
            ui.text(label).text_size(12.5).text_color(text_color);
        });
    !disabled && resp.clicked()
}

fn clicked_outside(ui: &Ui<'_>, rect: Rect) -> bool {
    if !ui.input().pressed || rect.w <= 0.0 {
        return false;
    }
    let Some((px, py)) = ui.pointer() else {
        return false;
    };
    !rect_contains(rect, px, py)
}

// ---------------------------------------------------------------------------
// 4. Ultra-Compact Transient Toast Pill
// ---------------------------------------------------------------------------

/// Render a subtle bottom-right transient feedback toast pill (e.g. `已复制`, `配置已重载`).
pub fn render_toast(ui: &mut Ui<'_>, toast: &ToastState, tokens: &UiTokens) {
    if toast.is_expired() || toast.message.trim().is_empty() {
        return;
    }

    let (icon, accent) = match toast.tone {
        ToastTone::Info => (IconName::Info, tokens.accent),
        ToastTone::Success => (IconName::Check, tokens.success),
        ToastTone::Warning => (IconName::Warning, tokens.warning),
        ToastTone::Error => (IconName::Error, tokens.error),
    };

    let (win_w, win_h) = ui.window_size();
    let est_text_w: f32 = toast
        .message
        .chars()
        .map(|c| if c.is_ascii() { 7.4 } else { 13.0 })
        .sum();
    let pill_w = (est_text_w + 46.0).clamp(96.0, 320.0);
    let x = (win_w - pill_w - 14.0).max(12.0);
    let y = (win_h - tokens.statusbar_height - 44.0).max(12.0);

    ui.key("overlay-toast", |ui| {
        ui.overlay(Place::At(x, y))
            .w(pill_w)
            .px(10)
            .py(6)
            .bg(tokens.elevated_bg)
            .border(1, accent.alpha(0.45))
            .rounded(tokens.radius_md)
            .shadow_md()
            .children(|ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.icon(icon).size(13).text_color(accent);
                    ui.text(&toast.message)
                        .text_size(12)
                        .text_color(tokens.fg_primary)
                        .truncate();
                });
            });
    });
}

// ---------------------------------------------------------------------------
// 5. Software Update Modal (GitHub Releases Auto-Updater)
// ---------------------------------------------------------------------------

fn format_version_v(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        "v0.0.0".into()
    } else {
        format!("v{trimmed}")
    }
}

fn format_mb(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    format!("{mb:.1} MB")
}

/// Render the centered Win11 software update modal covering all updater lifecycle phases.
pub fn render_update_modal(
    ui: &mut Ui<'_>,
    state: &mut UpdateModalState,
    tokens: &UiTokens,
) -> Option<UpdateModalAction> {
    if !state.open {
        return None;
    }

    let can_dismiss = !matches!(state.phase, UpdateModalPhase::Verifying { .. });
    if can_dismiss && ui.take_key(Key::Escape) {
        state.close();
        return Some(UpdateModalAction::Close);
    }

    let mut action: Option<UpdateModalAction> = None;
    let cur_v = format_version_v(&state.current_version);
    let phase = state.phase.clone();

    let ((), clicked_outside) = ui.key("overlay-update-modal", |ui| {
        modal_backdrop(ui, tokens, None, |ui| {
            modal_card(ui, 440.0, 400.0, tokens, |ui| {
                // Header: title + current version pill + close icon button
                ui.row()
                    .w_fill()
                    .px(16)
                    .py(12)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        ui.text("软件更新")
                            .text_size(14)
                            .font_semibold()
                            .text_color(tokens.fg_primary);
                        ui.row()
                            .px(6)
                            .py(2)
                            .rounded(tokens.radius_sm)
                            .bg(tokens.panel_bg)
                            .border(1, tokens.border)
                            .children(|ui| {
                                ui.text(&cur_v)
                                    .mono()
                                    .text_size(11)
                                    .text_color(tokens.fg_secondary);
                            });
                        ui.spacer();
                        if can_dismiss
                            && icon_button(ui, IconName::Close, "关闭", false, tokens).clicked()
                        {
                            action = Some(UpdateModalAction::Close);
                        }
                    });

                hairline_divider(ui, tokens);

                // Phase body
                ui.column()
                    .w_fill()
                    .px(16)
                    .py(14)
                    .gap(10)
                    .children(|ui| match &phase {
                        UpdateModalPhase::Idle => {
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                ui.icon(IconName::Info)
                                    .size(15)
                                    .text_color(tokens.accent);
                                ui.text(format!("当前版本 {cur_v}"))
                                    .text_size(13)
                                    .text_color(tokens.fg_primary);
                            });
                        }
                        UpdateModalPhase::Checking => {
                            ui.row()
                                .w_fill()
                                .py(8)
                                .gap(10)
                                .items_center()
                                .children(|ui| {
                                    ui.spinner().size(16);
                                    ui.text("正在检查更新")
                                        .text_size(13)
                                        .text_color(tokens.fg_secondary);
                                });
                        }
                        UpdateModalPhase::UpToDate => {
                            ui.row()
                                .w_fill()
                                .py(6)
                                .gap(8)
                                .items_center()
                                .children(|ui| {
                                    ui.icon(IconName::Check)
                                        .size(16)
                                        .text_color(tokens.success);
                                    ui.text("已是最新版本")
                                        .text_size(13)
                                        .font_medium()
                                        .text_color(tokens.fg_primary);
                                });
                        }
                        UpdateModalPhase::Available {
                            version,
                            notes,
                            size_bytes,
                            ..
                        } => {
                            let next_v = format_version_v(version);
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                ui.icon(IconName::Download)
                                    .size(15)
                                    .text_color(tokens.accent);
                                ui.text(format!("{cur_v} → {next_v}"))
                                    .mono()
                                    .text_size(13)
                                    .font_semibold()
                                    .text_color(tokens.fg_primary);
                                ui.spacer();
                                if *size_bytes > 0 {
                                    ui.text(format_mb(*size_bytes))
                                        .mono()
                                        .text_size(11.5)
                                        .text_color(tokens.fg_muted);
                                }
                            });

                            if !notes.trim().is_empty() {
                                ui.scroll()
                                    .w_fill()
                                    .max_h(160)
                                    .scrollbar_gutter()
                                    .p(10)
                                    .rounded(tokens.radius_md)
                                    .bg(tokens.panel_bg)
                                    .border(1, tokens.border)
                                    .children(|ui| {
                                        ui.text(notes.trim())
                                            .text_size(12)
                                            .text_color(tokens.fg_secondary);
                                    });
                            }
                        }
                        UpdateModalPhase::Downloading {
                            version,
                            downloaded,
                            total,
                        } => {
                            let next_v = format_version_v(version);
                            let frac = total
                                .filter(|&t| t > 0)
                                .map(|t| (*downloaded as f64 / t as f64).clamp(0.0, 1.0));
                            let readout = match (total.filter(|&t| t > 0), frac) {
                                (Some(t), Some(f)) => {
                                    let pct = (f * 100.0).round() as u32;
                                    format!("{} / {} · {pct}%", format_mb(*downloaded), format_mb(t))
                                }
                                _ => format_mb(*downloaded),
                            };

                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                ui.text(format!("正在下载 {next_v}"))
                                    .text_size(12.5)
                                    .text_color(tokens.fg_primary);
                                ui.spacer();
                                ui.text(&readout)
                                    .mono()
                                    .text_size(11.5)
                                    .text_color(tokens.fg_secondary);
                            });

                            ui.progress(frac).aria_label("下载进度");
                        }
                        UpdateModalPhase::Verifying { .. } => {
                            ui.row()
                                .w_fill()
                                .py(8)
                                .gap(10)
                                .items_center()
                                .children(|ui| {
                                    ui.spinner().size(16);
                                    ui.text("正在校验文件")
                                        .text_size(13)
                                        .text_color(tokens.fg_secondary);
                                });
                        }
                        UpdateModalPhase::ReadyToInstall { version } => {
                            let next_v = format_version_v(version);
                            ui.row()
                                .w_fill()
                                .py(6)
                                .gap(8)
                                .items_center()
                                .children(|ui| {
                                    ui.icon(IconName::Check)
                                        .size(16)
                                        .text_color(tokens.success);
                                    ui.text("更新已就绪")
                                        .text_size(13)
                                        .font_medium()
                                        .text_color(tokens.fg_primary);
                                    ui.spacer();
                                    ui.text(&next_v)
                                        .mono()
                                        .text_size(11.5)
                                        .text_color(tokens.accent);
                                });
                        }
                        UpdateModalPhase::Error(msg) => {
                            ui.row()
                                .w_fill()
                                .p(10)
                                .gap(8)
                                .items_center()
                                .rounded(tokens.radius_md)
                                .bg(tokens.error.alpha(0.10))
                                .border(1, tokens.error.alpha(0.35))
                                .children(|ui| {
                                    ui.icon(IconName::Error)
                                        .size(15)
                                        .text_color(tokens.error);
                                    ui.text(msg)
                                        .text_size(12.5)
                                        .text_color(tokens.error);
                                });
                        }
                    });

                // Footer action bar (hidden while Verifying so user cannot interrupt SHA-256 verification)
                if !matches!(phase, UpdateModalPhase::Verifying { .. }) {
                    hairline_divider(ui, tokens);

                    ui.row()
                        .w_fill()
                        .px(14)
                        .py(10)
                        .gap(8)
                        .items_center()
                        .bg(tokens.chrome_bg)
                        .children(|ui| match &phase {
                            UpdateModalPhase::Idle => {
                                ui.spacer();
                                if ui
                                    .button("关闭")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Close);
                                }
                                if ui
                                    .button("检查更新")
                                    .icon(IconName::Refresh)
                                    .primary()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::CheckNow);
                                }
                            }
                            UpdateModalPhase::Checking => {
                                ui.spacer();
                                if ui
                                    .button("关闭")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Close);
                                }
                            }
                            UpdateModalPhase::UpToDate => {
                                ui.spacer();
                                if ui
                                    .button("检查更新")
                                    .icon(IconName::Refresh)
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::CheckNow);
                                }
                                if ui
                                    .button("关闭")
                                    .icon(IconName::Close)
                                    .primary()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Close);
                                }
                            }
                            UpdateModalPhase::Available { html_url, .. } => {
                                if !html_url.trim().is_empty()
                                    && ui
                                        .button("查看发布页")
                                        .icon(IconName::ExternalLink)
                                        .ghost()
                                        .small()
                                        .clicked()
                                {
                                    action =
                                        Some(UpdateModalAction::OpenReleasePage(html_url.clone()));
                                }
                                ui.spacer();
                                if ui
                                    .button("关闭")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Close);
                                }
                                if ui
                                    .button("下载并更新")
                                    .icon(IconName::Download)
                                    .primary()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Download);
                                }
                            }
                            UpdateModalPhase::Downloading { .. } => {
                                ui.spacer();
                                if ui
                                    .button("取消")
                                    .icon(IconName::Close)
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::CancelDownload);
                                }
                            }
                            UpdateModalPhase::ReadyToInstall { .. } => {
                                ui.spacer();
                                if ui
                                    .button("稍后")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Close);
                                }
                                if ui
                                    .button("立即重启更新")
                                    .icon(IconName::Refresh)
                                    .primary()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::InstallAndRestart);
                                }
                            }
                            UpdateModalPhase::Error(_) => {
                                ui.spacer();
                                if ui
                                    .button("关闭")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::Close);
                                }
                                if ui
                                    .button("重试")
                                    .icon(IconName::Refresh)
                                    .primary()
                                    .small()
                                    .clicked()
                                {
                                    action = Some(UpdateModalAction::CheckNow);
                                }
                            }
                            UpdateModalPhase::Verifying { .. } => {}
                        });
                }
            })
        })
    });

    if matches!(action, Some(UpdateModalAction::Close)) {
        state.close();
        return action;
    }

    if can_dismiss && clicked_outside && action.is_none() {
        state.close();
        return Some(UpdateModalAction::Close);
    }

    action
}
