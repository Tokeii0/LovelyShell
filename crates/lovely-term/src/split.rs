//! Recursive binary split-pane tree, geometric layout, splitter hit-testing, and session state conversion.

use lovely_config::{SplitAxisState, SplitNodeState};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Minimum allowed split ratio for either child.
pub const MIN_SPLIT_RATIO: f32 = 0.15;
/// Maximum allowed split ratio for either child.
pub const MAX_SPLIT_RATIO: f32 = 0.85;

/// Unique identifier for a terminal pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PaneId(pub Uuid);

impl PaneId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PaneId {
    fn default() -> Self {
        Self::new()
    }
}

/// Split orientation matching `DESIGN_SPEC.md` §6:
/// - `Horizontal`: side-by-side (`左右分屏`)
/// - `Vertical`: top-over-bottom (`上下分屏`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SplitAxis {
    Horizontal,
    Vertical,
}

impl From<SplitAxis> for SplitAxisState {
    fn from(value: SplitAxis) -> Self {
        match value {
            SplitAxis::Horizontal => Self::Horizontal,
            SplitAxis::Vertical => Self::Vertical,
        }
    }
}

impl From<SplitAxisState> for SplitAxis {
    fn from(value: SplitAxisState) -> Self {
        match value {
            SplitAxisState::Horizontal => Self::Horizontal,
            SplitAxisState::Vertical => Self::Vertical,
        }
    }
}

/// Directional focus navigation between panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Floating-point layout rectangle in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    #[inline]
    pub fn center(self) -> (f32, f32) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// Tree path addressing a specific internal `SplitNode::Split` (`0` = first, `1` = second).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SplitterPath(pub Vec<u8>);

/// Draggable splitter bar geometry emitted by [`SplitNode::layout`].
#[derive(Debug, Clone, PartialEq)]
pub struct SplitterHandle {
    pub path: SplitterPath,
    pub axis: SplitAxis,
    pub rect: RectF,
    /// Bounding box of the owning split container (used to convert pointer position into ratio).
    pub parent_rect: RectF,
}

/// Computed pane bounds and splitter bars for a split tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SplitLayout {
    pub panes: Vec<(PaneId, RectF)>,
    pub splitters: Vec<SplitterHandle>,
}

/// Outcome of closing a pane in a [`SplitNode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosePaneResult {
    NotFound,
    /// The target was the only pane in this tree (caller should close the tab).
    ClosedLastPane,
    /// Removed cleanly; focus should move to `replacement_focus`.
    Closed { replacement_focus: PaneId },
}

/// Persisted metadata needed for each leaf when converting to [`SplitNodeState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafPersistInfo {
    pub profile_id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
}

/// Recursive binary split-pane tree.
#[derive(Debug, Clone, PartialEq)]
pub enum SplitNode {
    Leaf(PaneId),
    Split {
        axis: SplitAxis,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

impl SplitNode {
    pub fn leaf(pane_id: PaneId) -> Self {
        Self::Leaf(pane_id)
    }

    /// Return all pane IDs in left-to-right / top-to-bottom DFS order.
    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_panes(&mut out);
        out
    }

    fn collect_panes(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { first, second, .. } => {
                first.collect_panes(out);
                second.collect_panes(out);
            }
        }
    }

    /// Total number of leaf panes in this tree.
    pub fn pane_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    /// First leaf pane ID in DFS order.
    pub fn first_pane(&self) -> PaneId {
        match self {
            Self::Leaf(id) => *id,
            Self::Split { first, .. } => first.first_pane(),
        }
    }

    /// Return `true` if `pane_id` exists in this tree.
    pub fn contains(&self, pane_id: PaneId) -> bool {
        match self {
            Self::Leaf(id) => *id == pane_id,
            Self::Split { first, second, .. } => {
                first.contains(pane_id) || second.contains(pane_id)
            }
        }
    }

    /// Split `target` along `axis`, placing `new_pane` in the second slot with a 0.5 ratio.
    pub fn split_pane(&mut self, target: PaneId, axis: SplitAxis, new_pane: PaneId) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                let existing = *id;
                *self = Self::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Self::Leaf(existing)),
                    second: Box::new(Self::Leaf(new_pane)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_pane(target, axis, new_pane)
                    || second.split_pane(target, axis, new_pane)
            }
        }
    }

    /// Remove `target` from the tree, collapsing its parent split cleanly.
    pub fn close_pane(&mut self, target: PaneId) -> ClosePaneResult {
        match self {
            Self::Leaf(id) => {
                if *id == target {
                    ClosePaneResult::ClosedLastPane
                } else {
                    ClosePaneResult::NotFound
                }
            }
            Self::Split { first, second, .. } => {
                if matches!(**first, Self::Leaf(id) if id == target) {
                    let replacement = second.first_pane();
                    let promoted = std::mem::replace(second.as_mut(), Self::Leaf(replacement));
                    *self = promoted;
                    return ClosePaneResult::Closed {
                        replacement_focus: replacement,
                    };
                }
                if matches!(**second, Self::Leaf(id) if id == target) {
                    let replacement = first.first_pane();
                    let promoted = std::mem::replace(first.as_mut(), Self::Leaf(replacement));
                    *self = promoted;
                    return ClosePaneResult::Closed {
                        replacement_focus: replacement,
                    };
                }

                match first.close_pane(target) {
                    ClosePaneResult::NotFound => second.close_pane(target),
                    res => res,
                }
            }
        }
    }

    /// Update the split ratio at `path`, clamped to `[MIN_SPLIT_RATIO, MAX_SPLIT_RATIO]`.
    pub fn set_ratio(&mut self, path: &SplitterPath, ratio: f32) -> bool {
        self.set_ratio_slice(&path.0, sanitize_ratio(ratio))
    }

    fn set_ratio_slice(&mut self, steps: &[u8], new_ratio: f32) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split {
                ratio,
                first,
                second,
                ..
            } => {
                if steps.is_empty() {
                    *ratio = new_ratio;
                    true
                } else if steps[0] == 0 {
                    first.set_ratio_slice(&steps[1..], new_ratio)
                } else if steps[0] == 1 {
                    second.set_ratio_slice(&steps[1..], new_ratio)
                } else {
                    false
                }
            }
        }
    }

    /// Compute exact pane rectangles and draggable splitter handles inside `bounds`.
    pub fn layout(&self, bounds: RectF, splitter_px: f32) -> SplitLayout {
        let mut out = SplitLayout::default();
        let mut path = Vec::new();
        let gap = if splitter_px.is_finite() {
            splitter_px.max(0.0)
        } else {
            0.0
        };
        self.layout_rec(bounds, gap, &mut path, &mut out);
        out
    }

    fn layout_rec(
        &self,
        bounds: RectF,
        splitter_px: f32,
        path: &mut Vec<u8>,
        out: &mut SplitLayout,
    ) {
        match self {
            Self::Leaf(id) => {
                out.panes.push((*id, bounds));
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let r = sanitize_ratio(*ratio);
                let (r1, bar, r2) = match axis {
                    SplitAxis::Horizontal => {
                        let gap = splitter_px.min(bounds.width);
                        let avail = (bounds.width - gap).max(0.0);
                        let w1 = (avail * r).round();
                        let w2 = (avail - w1).max(0.0);
                        (
                            RectF::new(bounds.x, bounds.y, w1, bounds.height),
                            RectF::new(bounds.x + w1, bounds.y, gap, bounds.height),
                            RectF::new(bounds.x + w1 + gap, bounds.y, w2, bounds.height),
                        )
                    }
                    SplitAxis::Vertical => {
                        let gap = splitter_px.min(bounds.height);
                        let avail = (bounds.height - gap).max(0.0);
                        let h1 = (avail * r).round();
                        let h2 = (avail - h1).max(0.0);
                        (
                            RectF::new(bounds.x, bounds.y, bounds.width, h1),
                            RectF::new(bounds.x, bounds.y + h1, bounds.width, gap),
                            RectF::new(bounds.x, bounds.y + h1 + gap, bounds.width, h2),
                        )
                    }
                };

                out.splitters.push(SplitterHandle {
                    path: SplitterPath(path.clone()),
                    axis: *axis,
                    rect: bar,
                    parent_rect: bounds,
                });

                path.push(0);
                first.layout_rec(r1, splitter_px, path, out);
                path.pop();

                path.push(1);
                second.layout_rec(r2, splitter_px, path, out);
                path.pop();
            }
        }
    }

    /// Find the nearest neighbor pane in `dir` from `from` using computed layout geometry.
    pub fn neighbor_in_direction(
        &self,
        from: PaneId,
        dir: FocusDirection,
        bounds: RectF,
        splitter_px: f32,
    ) -> Option<PaneId> {
        let layout = self.layout(bounds, splitter_px);
        let (_, src) = layout.panes.iter().find(|(id, _)| *id == from).copied()?;
        let (sx, sy) = src.center();

        let mut best: Option<(PaneId, f32)> = None;
        for &(id, rect) in &layout.panes {
            if id == from {
                continue;
            }
            let (cx, cy) = rect.center();
            let (primary_delta, ortho_overlap, ortho_dist) = match dir {
                FocusDirection::Left => (
                    src.x - rect.right(),
                    interval_overlap(src.y, src.bottom(), rect.y, rect.bottom()),
                    (cy - sy).abs(),
                ),
                FocusDirection::Right => (
                    rect.x - src.right(),
                    interval_overlap(src.y, src.bottom(), rect.y, rect.bottom()),
                    (cy - sy).abs(),
                ),
                FocusDirection::Up => (
                    src.y - rect.bottom(),
                    interval_overlap(src.x, src.right(), rect.x, rect.right()),
                    (cx - sx).abs(),
                ),
                FocusDirection::Down => (
                    rect.y - src.bottom(),
                    interval_overlap(src.x, src.right(), rect.x, rect.right()),
                    (cx - sx).abs(),
                ),
            };

            // Candidate must lie strictly in the requested direction (allow small splitter gap).
            if primary_delta < -1.0 {
                continue;
            }

            // Prefer panes sharing orthogonal overlap and smallest gap + center offset.
            let penalty = if ortho_overlap > 0.0 { 0.0 } else { 10_000.0 };
            let score = penalty + primary_delta.max(0.0) * 4.0 + ortho_dist;
            if best.is_none_or(|(_, best_score)| score < best_score) {
                best = Some((id, score));
            }
        }

        best.map(|(id, _)| id)
    }

    /// Serialize this split tree into `lovely_config::SplitNodeState`.
    pub fn to_state<F>(&self, leaf_meta: &F) -> SplitNodeState
    where
        F: Fn(PaneId) -> LeafPersistInfo,
    {
        match self {
            Self::Leaf(id) => {
                let info = leaf_meta(*id);
                SplitNodeState::Leaf {
                    pane_id: id.0,
                    profile_id: info.profile_id,
                    cwd: info.cwd,
                    title: info.title,
                }
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => SplitNodeState::Split {
                axis: (*axis).into(),
                ratio: sanitize_ratio(*ratio),
                first: Box::new(first.to_state(leaf_meta)),
                second: Box::new(second.to_state(leaf_meta)),
            },
        }
    }

    /// Reconstruct a [`SplitNode`] from persisted `lovely_config::SplitNodeState`,
    /// invoking `on_leaf` for every restored leaf pane.
    pub fn from_state<F>(state: &SplitNodeState, on_leaf: &mut F) -> Self
    where
        F: FnMut(PaneId, &str, Option<&str>, Option<&str>),
    {
        match state {
            SplitNodeState::Leaf {
                pane_id,
                profile_id,
                cwd,
                title,
            } => {
                let id = PaneId(*pane_id);
                on_leaf(id, profile_id, cwd.as_deref(), title.as_deref());
                Self::Leaf(id)
            }
            SplitNodeState::Split {
                axis,
                ratio,
                first,
                second,
            } => Self::Split {
                axis: (*axis).into(),
                ratio: sanitize_ratio(*ratio),
                first: Box::new(Self::from_state(first, on_leaf)),
                second: Box::new(Self::from_state(second, on_leaf)),
            },
        }
    }
}

fn sanitize_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
    } else {
        0.5
    }
}

fn interval_overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}
