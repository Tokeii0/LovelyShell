//! Recursive binary split-pane CPUI layout with interactive 4px draggable splitters
//! and Win11-styled pane borders (focused accent / broadcast highlight / subtle muted).

use std::borrow::Borrow;
use std::collections::HashMap;
use std::sync::Arc;

use cpui::{CursorIcon, Rect, Sizing, Ui};
use lovely_config::{CursorStyle, ThemePalette};
use lovely_term::{
    MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneId, SplitAxis, SplitNode, SplitterPath, TerminalSession,
};

use crate::model::{SplitViewAction, TerminalPaneAction, TerminalPaneMeta};
use crate::terminal_view::{
    PanePaintJob, TerminalViewState, WallpaperBackdrop, render_terminal_pane_slot,
};
use crate::theme_bridge::UiTokens;

/// Interactive thickness (logical px) of each draggable split divider.
pub const SPLITTER_PX: f32 = 4.0;

/// Persistent drag & cached-geometry state for interactive splitters in a tab.
#[derive(Debug, Clone, Default)]
pub struct SplitDragState {
    pub active_splitter: Option<SplitterPath>,
    pub hovered_splitter: Option<SplitterPath>,
    container_rects: HashMap<SplitterPath, Rect>,
}

impl SplitDragState {
    pub fn new() -> Self {
        Self::default()
    }

    /// True while a splitter handle is actively being dragged.
    #[inline]
    pub fn is_dragging(&self) -> bool {
        self.active_splitter.is_some()
    }

    /// Cancel any active splitter drag (e.g. on tab switch or modal open).
    pub fn clear_drag(&mut self) {
        self.active_splitter = None;
    }
}

/// Output produced by [`render_split_tree`] for one UI frame.
#[derive(Debug, Default)]
pub struct SplitPaneRenderResult {
    pub actions: Vec<SplitViewAction>,
    pub pane_actions: Vec<TerminalPaneAction>,
    pub paint_jobs: Vec<PanePaintJob>,
}

/// Recursively render a [`SplitNode`] tree inside CPUI, honoring optional `zoomed_pane`
/// and emitting splitter drags, pane focus/input/resize actions, and [`PanePaintJob`]s.
///
/// For wallpaper-aware rendering, call [`render_split_tree_with_wallpaper`].
#[allow(clippy::too_many_arguments)]
pub fn render_split_tree<S>(
    ui: &mut Ui<'_>,
    root: &SplitNode,
    zoomed_pane: Option<PaneId>,
    broadcast_active: bool,
    drag_state: &mut SplitDragState,
    metas: &HashMap<PaneId, TerminalPaneMeta>,
    sessions: &HashMap<PaneId, S>,
    view_states: &mut HashMap<PaneId, TerminalViewState>,
    tokens: &UiTokens,
    palette: &Arc<ThemePalette>,
    cursor_style: CursorStyle,
    input_blocked: bool,
) -> SplitPaneRenderResult
where
    S: Borrow<TerminalSession>,
{
    render_split_tree_with_wallpaper(
        ui,
        root,
        zoomed_pane,
        broadcast_active,
        drag_state,
        metas,
        sessions,
        view_states,
        tokens,
        palette,
        cursor_style,
        input_blocked,
        None,
    )
}

/// Recursively render a [`SplitNode`] tree inside CPUI with an optional shared
/// [`WallpaperBackdrop`] seamlessly aligned across all split panes, honoring optional
/// `zoomed_pane` and emitting splitter drags, pane focus/input/resize actions, and
/// [`PanePaintJob`]s.
#[allow(clippy::too_many_arguments)]
pub fn render_split_tree_with_wallpaper<S>(
    ui: &mut Ui<'_>,
    root: &SplitNode,
    zoomed_pane: Option<PaneId>,
    broadcast_active: bool,
    drag_state: &mut SplitDragState,
    metas: &HashMap<PaneId, TerminalPaneMeta>,
    sessions: &HashMap<PaneId, S>,
    view_states: &mut HashMap<PaneId, TerminalViewState>,
    tokens: &UiTokens,
    palette: &Arc<ThemePalette>,
    cursor_style: CursorStyle,
    input_blocked: bool,
    wallpaper: Option<&WallpaperBackdrop>,
) -> SplitPaneRenderResult
where
    S: Borrow<TerminalSession>,
{
    let mut out = SplitPaneRenderResult::default();
    if input_blocked {
        drag_state.clear_drag();
    }

    // Zoomed mode renders only the zoomed leaf at 100% fill.
    if let Some(zoom_id) = zoomed_pane
        && root.contains(zoom_id)
    {
        render_leaf_pane(
            ui,
            zoom_id,
            false,
            broadcast_active,
            true,
            metas,
            sessions,
            view_states,
            tokens,
            palette,
            cursor_style,
            input_blocked,
            wallpaper,
            &mut out,
        );
        return out;
    }

    let is_multi_pane = root.pane_count() > 1;
    let mut path = Vec::new();
    render_node_rec(
        ui,
        root,
        &mut path,
        is_multi_pane,
        broadcast_active,
        drag_state,
        metas,
        sessions,
        view_states,
        tokens,
        palette,
        cursor_style,
        input_blocked,
        wallpaper,
        &mut out,
    );

    out
}

#[allow(clippy::too_many_arguments)]
fn render_node_rec<S>(
    ui: &mut Ui<'_>,
    node: &SplitNode,
    path: &mut Vec<u8>,
    is_multi_pane: bool,
    broadcast_active: bool,
    drag_state: &mut SplitDragState,
    metas: &HashMap<PaneId, TerminalPaneMeta>,
    sessions: &HashMap<PaneId, S>,
    view_states: &mut HashMap<PaneId, TerminalViewState>,
    tokens: &UiTokens,
    palette: &Arc<ThemePalette>,
    cursor_style: CursorStyle,
    input_blocked: bool,
    wallpaper: Option<&WallpaperBackdrop>,
    out: &mut SplitPaneRenderResult,
) where
    S: Borrow<TerminalSession>,
{
    match node {
        SplitNode::Leaf(pane_id) => {
            render_leaf_pane(
                ui,
                *pane_id,
                is_multi_pane,
                broadcast_active,
                false,
                metas,
                sessions,
                view_states,
                tokens,
                palette,
                cursor_style,
                input_blocked,
                wallpaper,
                out,
            );
        }
        SplitNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let cur_path = SplitterPath(path.clone());
            let r = if ratio.is_finite() {
                ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
            } else {
                0.5
            };
            let second_r = (1.0 - r).max(MIN_SPLIT_RATIO);

            let (_, container_resp) = ui.key(&cur_path.0, |ui| {
                let container = match axis {
                    SplitAxis::Horizontal => ui.row().fill().items_stretch(),
                    SplitAxis::Vertical => ui.column().fill().items_stretch(),
                };
                container.children_with_response(|ui| {
                    // First child container.
                    let first_box = match axis {
                        SplitAxis::Horizontal => ui
                            .column()
                            .w(Sizing::Grow(r))
                            .h_fill()
                            .overflow_hidden(),
                        SplitAxis::Vertical => ui
                            .column()
                            .w_fill()
                            .h(Sizing::Grow(r))
                            .overflow_hidden(),
                    };
                    first_box.children(|ui| {
                        path.push(0);
                        render_node_rec(
                            ui,
                            first,
                            path,
                            is_multi_pane,
                            broadcast_active,
                            drag_state,
                            metas,
                            sessions,
                            view_states,
                            tokens,
                            palette,
                            cursor_style,
                            input_blocked,
                            wallpaper,
                            out,
                        );
                        path.pop();
                    });

                    // 4px interactive splitter bar.
                    render_splitter_bar(
                        ui,
                        *axis,
                        &cur_path,
                        drag_state,
                        tokens,
                        input_blocked,
                        &mut out.actions,
                    );

                    // Second child container.
                    let second_box = match axis {
                        SplitAxis::Horizontal => ui
                            .column()
                            .w(Sizing::Grow(second_r))
                            .h_fill()
                            .overflow_hidden(),
                        SplitAxis::Vertical => ui
                            .column()
                            .w_fill()
                            .h(Sizing::Grow(second_r))
                            .overflow_hidden(),
                    };
                    second_box.children(|ui| {
                        path.push(1);
                        render_node_rec(
                            ui,
                            second,
                            path,
                            is_multi_pane,
                            broadcast_active,
                            drag_state,
                            metas,
                            sessions,
                            view_states,
                            tokens,
                            palette,
                            cursor_style,
                            input_blocked,
                            wallpaper,
                            out,
                        );
                        path.pop();
                    });
                })
            });

            let crect = container_resp.rect();
            if crect.w > 1.0 && crect.h > 1.0 {
                drag_state.container_rects.insert(cur_path, crect);
            }
        }
    }
}

fn render_splitter_bar(
    ui: &mut Ui<'_>,
    axis: SplitAxis,
    path: &SplitterPath,
    drag_state: &mut SplitDragState,
    tokens: &UiTokens,
    input_blocked: bool,
    actions: &mut Vec<SplitViewAction>,
) {
    let is_dragging = drag_state.active_splitter.as_ref() == Some(path);
    let is_hovered = drag_state.hovered_splitter.as_ref() == Some(path);
    let (w, h) = match axis {
        SplitAxis::Horizontal => (Sizing::Fixed(SPLITTER_PX), Sizing::FILL),
        SplitAxis::Vertical => (Sizing::FILL, Sizing::Fixed(SPLITTER_PX)),
    };

    let bg_idle = tokens.surface_bg;
    let hairline_idle = tokens.border;
    let border_hover = tokens.border_focus;
    let accent = tokens.accent;

    let resp = ui
        .canvas(w, h)
        .track_pointer()
        .aria_label("分屏分割条")
        .paint(move |p| {
            let (pw, ph) = p.size();
            p.rect(Rect::new(0.0, 0.0, pw, ph), bg_idle);
            let line_color = if is_dragging {
                accent
            } else if is_hovered {
                border_hover
            } else {
                hairline_idle
            };
            let thickness = if is_dragging || is_hovered { 2.0 } else { 1.0 };
            match axis {
                SplitAxis::Horizontal => {
                    let x = ((pw - thickness) * 0.5).max(0.0);
                    p.rect(Rect::new(x, 0.0, thickness, ph), line_color);
                }
                SplitAxis::Vertical => {
                    let y = ((ph - thickness) * 0.5).max(0.0);
                    p.rect(Rect::new(0.0, y, pw, thickness), line_color);
                }
            }
        });

    if input_blocked {
        if is_hovered {
            drag_state.hovered_splitter = None;
        }
        return;
    }

    if resp.hovered() {
        drag_state.hovered_splitter = Some(path.clone());
    } else if is_hovered {
        drag_state.hovered_splitter = None;
    }

    if resp.hovered() || is_dragging {
        ui.set_cursor(match axis {
            SplitAxis::Horizontal => CursorIcon::ResizeHorizontal,
            SplitAxis::Vertical => CursorIcon::ResizeVertical,
        });
    }

    if resp.pressed() && ui.input().pressed {
        drag_state.active_splitter = Some(path.clone());
    }

    if drag_state.active_splitter.as_ref() == Some(path) {
        if ui.input().released || !ui.input().down {
            drag_state.active_splitter = None;
        } else if let Some((px, py)) = ui.pointer()
            && let Some(&parent_rect) = drag_state.container_rects.get(path)
        {
            let raw_ratio = match axis {
                SplitAxis::Horizontal if parent_rect.w > SPLITTER_PX + 2.0 => {
                    (px - parent_rect.x) / parent_rect.w
                }
                SplitAxis::Vertical if parent_rect.h > SPLITTER_PX + 2.0 => {
                    (py - parent_rect.y) / parent_rect.h
                }
                _ => return,
            };
            if raw_ratio.is_finite() {
                let clamped = raw_ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                actions.push(SplitViewAction::DragSplitter {
                    path: path.clone(),
                    ratio: clamped,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_leaf_pane<S>(
    ui: &mut Ui<'_>,
    pane_id: PaneId,
    is_multi_pane: bool,
    broadcast_active: bool,
    is_zoomed: bool,
    metas: &HashMap<PaneId, TerminalPaneMeta>,
    sessions: &HashMap<PaneId, S>,
    view_states: &mut HashMap<PaneId, TerminalViewState>,
    tokens: &UiTokens,
    palette: &Arc<ThemePalette>,
    cursor_style: CursorStyle,
    input_blocked: bool,
    wallpaper: Option<&WallpaperBackdrop>,
    out: &mut SplitPaneRenderResult,
) where
    S: Borrow<TerminalSession>,
{
    let (Some(meta), Some(session_entry)) = (metas.get(&pane_id), sessions.get(&pane_id)) else {
        ui.column()
            .fill()
            .bg(tokens.terminal_bg)
            .children(|_| {});
        return;
    };

    let border_color = if broadcast_active {
        tokens.warning.alpha(0.75)
    } else if (is_multi_pane || is_zoomed) && meta.focused {
        tokens.border_focus
    } else if is_multi_pane {
        tokens.border
    } else {
        tokens.terminal_bg
    };

    let radius = if is_multi_pane { tokens.radius_md } else { 0.0 };
    let border_w = if is_multi_pane || broadcast_active || is_zoomed {
        1.0
    } else {
        0.0
    };

    ui.key(pane_id.0, |ui| {
        ui.column()
            .fill()
            .bg(tokens.terminal_bg)
            .when(border_w > 0.0, |c| c.border(border_w, border_color))
            .when(radius > 0.0, |c| c.rounded(radius))
            .overflow_hidden()
            .children(|ui| {
                let state = view_states.entry(pane_id).or_default();
                let (pane_actions, job) = render_terminal_pane_slot(
                    ui,
                    meta,
                    session_entry.borrow(),
                    state,
                    tokens,
                    palette,
                    cursor_style,
                    input_blocked,
                    wallpaper,
                );
                for act in &pane_actions {
                    if let TerminalPaneAction::Focus(id) = act {
                        out.actions.push(SplitViewAction::FocusPane(*id));
                    }
                }
                out.pane_actions.extend(pane_actions);
                out.paint_jobs.push(job);
            });
    });
}
