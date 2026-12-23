//! How a tab divides its space between panes: a tree of splits, each along one axis.

use clap::ValueEnum;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::PaneId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Axis {
    /// Side by side.
    Horizontal,
    /// One above the other.
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Side {
    Left,
    #[default]
    Right,
    Up,
    Down,
}

impl Side {
    pub fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Up | Self::Down => Axis::Vertical,
        }
    }

    fn is_before(self) -> bool {
        matches!(self, Self::Left | Self::Up)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Layout {
    Pane(PaneId),
    Split {
        axis: Axis,
        children: Vec<Layout>,
        /// Each child's share of the space; together they are 1.
        shares: Vec<f32>,
    },
}

/// A pane never shrinks below this share of its split.
const MIN_SHARE: f32 = 0.08;

impl Layout {
    pub fn panes(&self) -> Vec<PaneId> {
        match self {
            Self::Pane(id) => vec![*id],
            Self::Split { children, .. } => children.iter().flat_map(Self::panes).collect(),
        }
    }

    pub fn contains(&self, pane: PaneId) -> bool {
        match self {
            Self::Pane(id) => *id == pane,
            Self::Split { children, .. } => children.iter().any(|child| child.contains(pane)),
        }
    }

    /// Puts `added` beside `target`, joining the split `target` is in when it runs along the same axis.
    pub fn insert(&mut self, target: PaneId, side: Side, added: PaneId) -> bool {
        match self {
            Self::Pane(id) if *id == target => {
                let (old, new) = (Self::Pane(target), Self::Pane(added));
                let children = if side.is_before() { vec![new, old] } else { vec![old, new] };
                *self = Self::Split { axis: side.axis(), children, shares: vec![0.5, 0.5] };
                true
            }
            Self::Pane(_) => false,
            Self::Split { axis, children, shares } => {
                let beside = children.iter().position(|child| matches!(child, Self::Pane(id) if *id == target));
                if let Some(index) = beside.filter(|_| *axis == side.axis()) {
                    let share = shares[index] / 2.0;
                    shares[index] = share;
                    let at = if side.is_before() { index } else { index + 1 };
                    children.insert(at, Self::Pane(added));
                    shares.insert(at, share);
                    return true;
                }
                children.iter_mut().any(|child| child.insert(target, side, added))
            }
        }
    }

    /// Puts a pane at a side of all others, with a share of the space that suits something to work in.
    pub fn insert_at_edge(&mut self, side: Side, added: PaneId) {
        const SHARE: f32 = 0.44;
        let whole = std::mem::replace(self, Self::Pane(added));
        let (mut children, mut shares) = match whole {
            Self::Split { axis, children, shares } if axis == side.axis() => (children, shares),
            whole => (vec![whole], vec![1.0]),
        };
        shares.iter_mut().for_each(|share| *share *= 1.0 - SHARE);
        let at = if side.is_before() { 0 } else { children.len() };
        children.insert(at, Self::Pane(added));
        shares.insert(at, SHARE);
        *self = Self::Split { axis: side.axis(), children, shares };
    }

    /// Takes a pane out, giving its space to its neighbours; `None` when nothing is left.
    pub fn remove(self, pane: PaneId) -> Option<Self> {
        match self {
            Self::Pane(id) => (id != pane).then_some(self),
            Self::Split { axis, children, shares } => {
                let mut kept: Vec<(Self, f32)> = children
                    .into_iter()
                    .zip(shares)
                    .filter_map(|(child, share)| child.remove(pane).map(|child| (child, share)))
                    .collect();
                if kept.len() < 2 {
                    return kept.pop().map(|(child, _)| child);
                }
                let total: f32 = kept.iter().map(|(_, share)| share).sum();
                let (children, shares) = kept.into_iter().map(|(child, share)| (child, share / total)).unzip();
                Some(Self::Split { axis, children, shares })
            }
        }
    }

    pub fn swap(&mut self, a: PaneId, b: PaneId) {
        match self {
            Self::Pane(id) if *id == a => *id = b,
            Self::Pane(id) if *id == b => *id = a,
            Self::Pane(_) => {}
            Self::Split { children, .. } => children.iter_mut().for_each(|child| child.swap(a, b)),
        }
    }

    /// Moves the divider after child `index` of the split at `path` so that the child has `share` of its split.
    pub fn resize(&mut self, path: &[usize], index: usize, share: f32) -> bool {
        let Self::Split { children, shares, .. } = self else { return false };
        if let Some((first, rest)) = path.split_first() {
            return children.get_mut(*first).is_some_and(|child| child.resize(rest, index, share));
        }
        if index + 1 >= shares.len() {
            return false;
        }
        let pair = shares[index] + shares[index + 1];
        if pair <= 2.0 * MIN_SHARE {
            return false;
        }
        shares[index] = share.clamp(MIN_SHARE, pair - MIN_SHARE);
        shares[index + 1] = pair - shares[index];
        true
    }

    /// Gives every pane of every split an equal share.
    pub fn balance(&mut self) {
        if let Self::Split { children, shares, .. } = self {
            shares.fill(1.0 / children.len() as f32);
            children.iter_mut().for_each(Self::balance);
        }
    }

    /// Each pane's rectangle in a unit square, as (x, y, width, height).
    fn rects(&self) -> Vec<(PaneId, [f32; 4])> {
        fn place(layout: &Layout, [x, y, w, h]: [f32; 4], out: &mut Vec<(PaneId, [f32; 4])>) {
            match layout {
                Layout::Pane(id) => out.push((*id, [x, y, w, h])),
                Layout::Split { axis, children, shares } => {
                    let mut before = 0.0;
                    for (child, share) in children.iter().zip(shares) {
                        let rect = match axis {
                            Axis::Horizontal => [x + w * before, y, w * share, h],
                            Axis::Vertical => [x, y + h * before, w, h * share],
                        };
                        place(child, rect, out);
                        before += share;
                    }
                }
            }
        }
        let mut out = Vec::new();
        place(self, [0.0, 0.0, 1.0, 1.0], &mut out);
        out
    }

    /// The share of the tab's width a pane has.
    pub fn width(&self, pane: PaneId) -> Option<f32> {
        self.rects().into_iter().find(|(id, _)| *id == pane).map(|(_, [_, _, width, _])| width)
    }

    /// The pane next to another in a direction: the one whose facing edge it shares the most of.
    pub fn neighbour(&self, pane: PaneId, side: Side) -> Option<PaneId> {
        const EDGE: f32 = 1e-3;
        let rects = self.rects();
        let (_, [x, y, w, h]) = *rects.iter().find(|(id, _)| *id == pane)?;
        let overlap = |a: f32, a_len: f32, b: f32, b_len: f32| (a + a_len).min(b + b_len) - a.max(b);
        // Of two that share as much, the first wins, which `max_by` gives to the last.
        rects
            .into_iter()
            .rev()
            .filter_map(|(id, [ox, oy, ow, oh])| {
                let (touches, shared) = match side {
                    Side::Left => ((ox + ow - x).abs() < EDGE, overlap(y, h, oy, oh)),
                    Side::Right => ((x + w - ox).abs() < EDGE, overlap(y, h, oy, oh)),
                    Side::Up => ((oy + oh - y).abs() < EDGE, overlap(x, w, ox, ow)),
                    Side::Down => ((y + h - oy).abs() < EDGE, overlap(x, w, ox, ow)),
                };
                (touches && shared > EDGE).then_some((id, shared))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three() -> Layout {
        // 1 | 2 over 3
        let mut layout = Layout::Pane(1);
        layout.insert(1, Side::Right, 2);
        layout.insert(2, Side::Down, 3);
        layout
    }

    #[test]
    fn splits_along_the_same_axis_join_and_removal_gives_the_space_back() {
        let mut layout = Layout::Pane(1);
        assert!(layout.insert(1, Side::Right, 2));
        assert!(layout.insert(2, Side::Right, 3));
        assert_eq!(layout.panes(), [1, 2, 3]);
        assert!(matches!(&layout, Layout::Split { children, .. } if children.len() == 3));
        let layout = layout.remove(1).unwrap();
        let Layout::Split { shares, .. } = &layout else { panic!("still a split") };
        assert_eq!(shares, &[0.5, 0.5]);
        assert_eq!(layout.remove(2), Some(Layout::Pane(3)));
    }

    #[test]
    fn a_pane_at_the_edge_is_beside_all_others() {
        let mut layout = Layout::Pane(1);
        layout.insert(1, Side::Down, 2);
        layout.insert_at_edge(Side::Right, 3);
        assert_eq!([1, 2].map(|pane| layout.neighbour(pane, Side::Right)), [Some(3); 2]);
        layout.insert_at_edge(Side::Right, 4);
        let Layout::Split { children, shares, .. } = &layout else { panic!("a split") };
        assert_eq!(children.len(), 3);
        assert!((shares.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn neighbours_are_the_panes_that_share_an_edge() {
        let layout = three();
        assert_eq!(layout.neighbour(1, Side::Right), Some(2));
        assert_eq!(layout.neighbour(3, Side::Up), Some(2));
        assert_eq!(layout.neighbour(3, Side::Left), Some(1));
        assert_eq!(layout.neighbour(1, Side::Left), None);
    }

    #[test]
    fn a_divider_moves_only_the_two_panes_beside_it() {
        let mut layout = three();
        assert!(layout.resize(&[1], 0, 0.25));
        let rects = layout.rects();
        assert_eq!(rects[0].1, [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(rects[1].1, [0.5, 0.0, 0.5, 0.25]);
    }
}
