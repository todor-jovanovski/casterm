//! Where a tab's panes are in the space it has, and the gaps between them, which the user drags to resize them.

use casterm_proto::{Axis, Layout, PaneId, Side};
use gpui_kit::*;

#[derive(Default)]
pub struct Places {
    pub panes: Vec<(PaneId, Bounds<Pixels>)>,
    pub gaps: Vec<Gap>,
}

/// A gap between two children of a split.
#[derive(Clone)]
pub struct Gap {
    pub bounds: Bounds<Pixels>,
    pub axis: Axis,
    /// The way to the split in the layout, and the child before the gap.
    pub path: Vec<usize>,
    pub index: usize,
    /// Where that child starts, and the room all children of the split share.
    start: Pixels,
    room: Pixels,
}

impl Places {
    pub fn of(layout: &Layout, space: Bounds<Pixels>, gap: Pixels) -> Self {
        let mut places = Self::default();
        places.add(layout, space, gap, &mut Vec::new());
        places
    }

    fn add(&mut self, layout: &Layout, space: Bounds<Pixels>, gap: Pixels, path: &mut Vec<usize>) {
        let (axis, children, shares) = match layout {
            Layout::Pane(pane) => return self.panes.push((*pane, space)),
            Layout::Split { axis, children, shares } => (*axis, children, shares),
        };
        let along = if axis == Axis::Horizontal { gpui_kit::Axis::Horizontal } else { gpui_kit::Axis::Vertical };
        let end = space.origin.along(along) + space.size.along(along);
        let room = space.size.along(along) - gap * (children.len() - 1) as f32;
        let mut at = space.origin.along(along);
        for (index, (child, share)) in children.iter().zip(shares).enumerate() {
            let is_last = index + 1 == children.len();
            // Whole pixels, of which the last child takes what is left.
            let length = if is_last { end - at } else { (room * *share).round() };
            let part = |start: Pixels, length: Pixels| Bounds {
                origin: space.origin.apply_along(along, |_| start),
                size: space.size.apply_along(along, |_| length),
            };
            path.push(index);
            self.add(child, part(at, length), gap, path);
            path.pop();
            if !is_last {
                let bounds = part(at + length, gap);
                self.gaps.push(Gap { bounds, axis, path: path.clone(), index, start: at, room });
            }
            at += length + gap;
        }
    }

    pub fn place(&self, pane: PaneId) -> Option<Bounds<Pixels>> {
        self.panes.iter().find(|(id, _)| *id == pane).map(|(_, bounds)| *bounds)
    }

    /// The pane at a point, and the side of it that is nearest.
    pub fn at(&self, point: Point<Pixels>) -> Option<(PaneId, Side)> {
        let (pane, bounds) = self.panes.iter().find(|(_, bounds)| bounds.contains(&point))?;
        let x = (point.x - bounds.left()) / bounds.size.width - 0.5;
        let y = (point.y - bounds.top()) / bounds.size.height - 0.5;
        let side = match (x.abs() > y.abs(), x > 0.0, y > 0.0) {
            (true, true, _) => Side::Right,
            (true, false, _) => Side::Left,
            (false, _, true) => Side::Down,
            (false, _, false) => Side::Up,
        };
        Some((*pane, side))
    }

    /// Where a pane that is new comes from: the edge of the pane whose space it has got.
    pub fn birth(&self, place: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
        let (_, had) = self.panes.iter().find(|(_, bounds)| bounds.contains(&place.center()))?;
        let [left, up] = [place.left() <= had.left(), place.top() <= had.top()];
        let [right, down] = [place.right() >= had.right(), place.bottom() >= had.bottom()];
        let none = px(0.0);
        let (origin, size) = match (left && !right, up && !down, right && !left, down && !up) {
            (true, ..) => (place.origin, size(none, place.size.height)),
            (_, true, ..) => (place.origin, size(place.size.width, none)),
            (_, _, true, _) => (point(place.right(), place.top()), size(none, place.size.height)),
            (.., true) => (point(place.left(), place.bottom()), size(place.size.width, none)),
            _ => return None,
        };
        Some(Bounds { origin, size })
    }
}

impl Gap {
    /// The share of the split the child before the gap has when the gap is at a point.
    pub fn share(&self, point: Point<Pixels>) -> f32 {
        let at = if self.axis == Axis::Horizontal { point.x } else { point.y };
        (at - self.start) / self.room
    }
}

/// The half of a place at one side of it.
pub fn half(place: Bounds<Pixels>, side: Side) -> Bounds<Pixels> {
    let Size { width, height } = place.size;
    let (origin, size) = match side {
        Side::Left => (place.origin, size(width / 2.0, height)),
        Side::Right => (place.origin + point(width / 2.0, px(0.0)), size(width / 2.0, height)),
        Side::Up => (place.origin, size(width, height / 2.0)),
        Side::Down => (place.origin + point(px(0.0), height / 2.0), size(width, height / 2.0)),
    };
    Bounds { origin, size }
}

#[cfg(test)]
mod tests {
    use casterm_proto::{Layout, Side};
    use gpui_kit::{Bounds, Pixels, point, px, size};

    use super::Places;

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) }
    }

    /// 1 at the left, and 2 over 3 at the right, in 1010 by 610 with gaps of 10.
    fn three() -> Places {
        let mut layout = Layout::Pane(1);
        layout.insert(1, Side::Right, 2);
        layout.insert(2, Side::Down, 3);
        Places::of(&layout, bounds(0.0, 50.0, 1010.0, 610.0), px(10.0))
    }

    #[test]
    fn panes_and_gaps_fill_the_space() {
        let places = three();
        assert_eq!(places.place(1), Some(bounds(0.0, 50.0, 500.0, 610.0)));
        assert_eq!(places.place(2), Some(bounds(510.0, 50.0, 500.0, 300.0)));
        assert_eq!(places.place(3), Some(bounds(510.0, 360.0, 500.0, 300.0)));
        let gaps: Vec<_> = places.gaps.iter().map(|gap| (gap.path.as_slice(), gap.bounds)).collect();
        let expected = [(&[][..], bounds(500.0, 50.0, 10.0, 610.0)), (&[1][..], bounds(510.0, 350.0, 500.0, 10.0))];
        assert_eq!(gaps, expected);
        assert_eq!(places.gaps[0].share(point(px(250.0), px(0.0))), 0.25);
    }

    #[test]
    fn a_new_pane_comes_from_the_edge_it_was_split_at() {
        let places = three();
        // 2 is split to the right, and 3 upwards.
        assert_eq!(places.birth(bounds(765.0, 50.0, 245.0, 300.0)), Some(bounds(1010.0, 50.0, 0.0, 300.0)));
        assert_eq!(places.birth(bounds(510.0, 360.0, 500.0, 145.0)), Some(bounds(510.0, 360.0, 500.0, 0.0)));
        assert_eq!(places.at(point(px(530.0), px(200.0))), Some((2, Side::Left)));
    }
}
