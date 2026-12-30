//! Reusable Win11-styled CPUI helper widgets adhering to the LovelyShell UI Constitution.

use std::ops::RangeInclusive;

use cpui::{Color, CursorIcon, IconName, Place, Rect, Response, Sizing, Ui};

use crate::theme_bridge::UiTokens;

/// Check whether logical point `(px, py)` falls inside `rect`.
pub fn rect_contains(rect: Rect, px: f32, py: f32) -> bool {
    rect.w > 0.0
        && rect.h > 0.0
        && px >= rect.x
        && px <= rect.x + rect.w
        && py >= rect.y
        && py <= rect.y + rect.h
}

/// Compact square vector icon button with subtle Win11 hover/active highlight.
pub fn icon_button(
    ui: &mut Ui<'_>,
    icon: IconName,
    tooltip: &str,
    active: bool,
    tokens: &UiTokens,
) -> Response {
    let mut btn = ui
        .button("")
        .icon(icon)
        .icon_only()
        .small()
        .tab_stop(false)
        .aria_label(tooltip)
        .tooltip(tooltip);

    btn = if active {
        btn.primary()
    } else {
        btn.ghost()
    };

    let _ = tokens;
    btn.response()
}

/// Compact pill/chip button with optional leading vector icon.
pub fn pill_button(
    ui: &mut Ui<'_>,
    label: &str,
    icon: Option<IconName>,
    active: bool,
    tokens: &UiTokens,
) -> Response {
    let bg = if active {
        tokens.accent_soft
    } else {
        tokens.panel_bg
    };
    let border = if active {
        tokens.border_focus
    } else {
        tokens.border
    };
    let fg = if active {
        tokens.accent
    } else {
        tokens.fg_secondary
    };
    let hover_bg = if active {
        tokens.accent_soft
    } else {
        tokens.hover_bg
    };
    let pressed_bg = tokens.active_bg;

    let (_, resp) = ui
        .row()
        .px(10)
        .py(5)
        .gap(5)
        .items_center()
        .rounded(tokens.radius_md)
        .bg(bg)
        .border(1, border)
        .hover(|s| s.bg(hover_bg))
        .active(|s| s.bg(pressed_bg))
        .children_with_response(|ui| {
            if let Some(ic) = icon {
                ui.icon(ic).size(13).text_color(fg);
            }
            // Keep font weight invariant across active/inactive states so toggling a chip never
            // shifts sibling chip hit-boxes horizontally during rapid consecutive clicks.
            ui.text(label)
                .text_size(12)
                .font_medium()
                .text_color(fg);
        });

    if resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }

    resp
}

/// Monospace shortcut keycap badge (e.g. `Ctrl+Shift+P`).
pub fn keycap_badge(ui: &mut Ui<'_>, shortcut: &str, tokens: &UiTokens) {
    ui.row()
        .px(6)
        .py(2)
        .items_center()
        .rounded(tokens.radius_sm)
        .bg(tokens.panel_bg)
        .border(1, tokens.border)
        .children(|ui| {
            ui.text(shortcut)
                .mono()
                .text_size(11)
                .text_color(tokens.fg_muted);
        });
}

/// Crisp section title ONLY (strictly no subtitles).
pub fn section_title(ui: &mut Ui<'_>, title: &str, tokens: &UiTokens) {
    ui.row().w_fill().pt(4).pb(6).children(|ui| {
        ui.text(title)
            .text_size(13)
            .font_semibold()
            .text_color(tokens.fg_primary);
    });
}

/// Single clean horizontal setting row: short Chinese label left, interactive control right.
pub fn setting_row<R>(
    ui: &mut Ui<'_>,
    label: &str,
    tokens: &UiTokens,
    control: impl FnOnce(&mut Ui<'_>) -> R,
) -> R {
    ui.row()
        .w_fill()
        .min_h(34)
        .py(5)
        .gap(12)
        .items_center()
        .justify_between()
        .children(|ui| {
            ui.text(label)
                .text_size(13)
                .text_color(tokens.fg_primary);
            control(ui)
        })
}

/// Setting row containing a labeled toggle switch. Returns `true` when toggled.
pub fn toggle_row(ui: &mut Ui<'_>, label: &str, value: &mut bool, tokens: &UiTokens) -> bool {
    setting_row(ui, label, tokens, |ui| {
        ui.switch(value, "").aria_label(label).changed()
    })
}

/// Setting row containing a slider with compact monospace numeric readout. Returns `true` when changed.
pub fn slider_row(
    ui: &mut Ui<'_>,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    value_text: &str,
    tokens: &UiTokens,
) -> bool {
    setting_row(ui, label, tokens, |ui| {
        ui.row().gap(10).items_center().children(|ui| {
            ui.text(value_text)
                .mono()
                .text_size(12)
                .text_color(tokens.fg_secondary)
                .w(44);
            ui.slider(value, range)
                .step(step)
                .w(156)
                .aria_label(label)
                .changed()
        })
    })
}

/// Horizontal selectable chip group. Returns `true` if `current` changed.
pub fn choice_chips<T: Copy + PartialEq>(
    ui: &mut Ui<'_>,
    options: &[(T, &str)],
    current: &mut T,
    tokens: &UiTokens,
) -> bool {
    let mut changed = false;
    ui.flow().gap(6).children(|ui| {
        for (idx, &(value, label)) in options.iter().enumerate() {
            let active = *current == value;
            let resp = ui.key((idx, label), |ui| {
                pill_button(ui, label, None, active, tokens)
            });
            if resp.clicked() && !active {
                *current = value;
                changed = true;
            }
        }
    });
    changed
}

/// Crisp filled status dot painted directly on a tiny vector canvas.
pub fn status_dot(ui: &mut Ui<'_>, color: Color, size: f32) {
    let d = size.max(4.0);
    ui.canvas(d, d).pointer_events_none().paint(move |p| {
        p.rounded(Rect::new(0.0, 0.0, d, d), d * 0.5, color);
    });
}

/// Minimal empty state: vector icon + 2–4 character Chinese label + optional single button.
pub fn empty_state(
    ui: &mut Ui<'_>,
    icon: IconName,
    label: &str,
    action_label: Option<&str>,
    tokens: &UiTokens,
) -> bool {
    let mut clicked = false;
    ui.column()
        .w_fill()
        .py(28)
        .gap(8)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.icon(icon).size(20).text_color(tokens.fg_muted);
            ui.text(label)
                .text_size(12.5)
                .text_color(tokens.fg_muted);
            if let Some(btn_label) = action_label
                && ui
                    .button(btn_label)
                    .icon(IconName::Plus)
                    .outline()
                    .small()
                    .clicked()
            {
                clicked = true;
            }
        });
    clicked
}

/// Elevated rounded Win11 modal card container returning `(inner_result, card_response)`.
pub fn modal_card<R>(
    ui: &mut Ui<'_>,
    width: f32,
    max_height: f32,
    tokens: &UiTokens,
    content: impl FnOnce(&mut Ui<'_>) -> R,
) -> (R, Response) {
    ui.column()
        .w(width)
        .max_h(max_height)
        .bg(tokens.elevated_bg)
        .border(1, tokens.border)
        .rounded(tokens.radius_lg)
        .shadow_lg()
        .overflow_hidden()
        .children_with_response(content)
}

/// Full-window dimmed modal backdrop centered on screen.
///
/// The closure must return `(output, card_response)` (typically from [`modal_card`]).
/// Returns `(output, clicked_outside)` so callers can cleanly dismiss on backdrop click.
pub fn modal_backdrop<R>(
    ui: &mut Ui<'_>,
    tokens: &UiTokens,
    top_aligned_offset: Option<f32>,
    content: impl FnOnce(&mut Ui<'_>) -> (R, Response),
) -> (R, bool) {
    let ((result, card_resp), scrim_resp) = ui
        .overlay(Place::Fill)
        .fill()
        .bg(tokens.scrim)
        .items_center()
        .when(top_aligned_offset.is_none(), |c| c.justify_center())
        .when_some(top_aligned_offset, |c, top| c.justify_start().pt(top))
        .children_with_response(content);

    let card_rect = card_resp.rect();
    let clicked_outside = scrim_resp.clicked()
        && card_rect.w > 0.0
        && ui
            .pointer()
            .is_none_or(|(px, py)| !rect_contains(card_rect, px, py));

    (result, clicked_outside)
}

/// Thin 1px horizontal divider using theme border token.
pub fn hairline_divider(ui: &mut Ui<'_>, tokens: &UiTokens) {
    ui.row().w_fill().h(1).bg(tokens.border).children(|_| {});
}

/// Thin 1px vertical divider using theme border token.
pub fn vertical_hairline(ui: &mut Ui<'_>, tokens: &UiTokens) {
    ui.column()
        .w(1)
        .h(Sizing::FILL)
        .bg(tokens.border)
        .children(|_| {});
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{App, MotionEffect};
    use cpui_test::{Harness, Role, Setup};
    use lovely_config::{BackdropMode, resolve_theme};

    struct BackdropChipTestApp {
        backdrop: BackdropMode,
        tokens: UiTokens,
        change_count: usize,
        icon_clicks: usize,
    }

    impl App for BackdropChipTestApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.set_theme(
                self.tokens
                    .to_cpui_theme()
                    .with_motion_effect(MotionEffect::Feedback, false),
            );
            let opts: [(BackdropMode, &str); 4] = [
                (BackdropMode::Mica, BackdropMode::Mica.label()),
                (BackdropMode::MicaAlt, BackdropMode::MicaAlt.label()),
                (BackdropMode::Acrylic, BackdropMode::Acrylic.label()),
                (BackdropMode::None, BackdropMode::None.label()),
            ];
            ui.column()
                .fill()
                .p(16)
                .gap(12)
                .bg(self.tokens.elevated_bg)
                .children(|ui| {
                    if setting_row(ui, "背景材质", &self.tokens, |ui| {
                        choice_chips(ui, &opts, &mut self.backdrop, &self.tokens)
                    }) {
                        self.change_count += 1;
                        self.tokens = UiTokens::from_palette(&resolve_theme("mist-dusk"))
                            .with_backdrop_material(self.backdrop);
                        ui.request_repaint();
                    }

                    // Verify an icon-bearing pill_button passes clicks through its icon cleanly.
                    if pill_button(ui, "刷新", Some(IconName::Refresh), false, &self.tokens)
                        .clicked()
                    {
                        self.icon_clicks += 1;
                    }
                });
        }
    }

    #[test]
    fn choice_chips_handle_repeated_consecutive_clicks_without_geometry_jitter() {
        let labels = ["Mica", "Mica Alt", "亚克力", "纯色"];
        for motion in [false, true] {
            let base = UiTokens::from_palette(&resolve_theme("mist-dusk"));
            let app = BackdropChipTestApp {
                backdrop: BackdropMode::Mica,
                tokens: base.with_backdrop_material(BackdropMode::Mica),
                change_count: 0,
                icon_clicks: 0,
            };
            let setup = Setup::new()
                .size(640, 220)
                .theme(app.tokens.to_cpui_theme())
                .motion(motion);
            let mut h = Harness::with(setup, app);
            h.frame();

            let initial_rects: Vec<Rect> = labels
                .iter()
                .map(|&l| h.get(Role::Label, l).rect())
                .collect();
            for (label, r) in labels.iter().zip(&initial_rects) {
                assert!(
                    r.w > 12.0 && r.h > 8.0,
                    "chip label '{label}' rect must be non-zero: {r:?}"
                );
            }

            let sequence = [
                (BackdropMode::MicaAlt, "Mica Alt"),
                (BackdropMode::Acrylic, "亚克力"),
                (BackdropMode::None, "纯色"),
                (BackdropMode::Mica, "Mica"),
                (BackdropMode::Acrylic, "亚克力"),
                (BackdropMode::MicaAlt, "Mica Alt"),
            ];

            for (step, &(expected, label)) in sequence.iter().enumerate() {
                let target = h.get(Role::Label, label);
                h.click_at(target.center());
                assert_eq!(
                    h.app.backdrop, expected,
                    "motion={motion} step={step}: clicking {label} must switch backdrop"
                );
                assert_eq!(h.app.change_count, step + 1);

                // Verify chip label geometry stayed 100% invariant across active/inactive flips.
                for (&chip_label, before) in labels.iter().zip(&initial_rects) {
                    let after = h.get(Role::Label, chip_label).rect();
                    assert!(
                        (before.x - after.x).abs() < 0.01 && (before.w - after.w).abs() < 0.01,
                        "motion={motion} step={step} chip='{chip_label}' shifted: {before:?} -> {after:?}"
                    );
                }
            }

            // Clicking the leading icon side of an icon-bearing pill_button must also fire.
            let refresh_label = h.get(Role::Label, "刷新");
            let icon_point = (refresh_label.rect().x - 8.0, refresh_label.center().1);
            h.click_at(icon_point);
            assert_eq!(
                h.app.icon_clicks, 1,
                "motion={motion}: clicking icon area of pill_button must trigger click"
            );
        }
    }
}
