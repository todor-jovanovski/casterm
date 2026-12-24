//! Drawing the canvas: its elements as Excalidraw looks, in colors that suit the window's theme.

use casterm_paper::canvas::{Element, LINE_HEIGHT, Shape};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

use super::{CanvasPane, Gesture, HANDLE};
use crate::window::theme::ActiveTones;

impl CanvasPane {
    pub fn paint(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.paint_grid(window, cx);
        let written = self.writing.as_ref().map(|(id, ..)| id);
        for element in self.scene.visible().filter(|element| Some(&element.id) != written) {
            self.paint_element(element, window, cx);
        }
        let accent = cx.theme().primary;
        for element in self.selected.iter().filter_map(|id| self.scene.element(id)) {
            let [left, top, right, bottom] = element.bounds();
            let (from, to) = (self.on_screen(left, top), self.on_screen(right, bottom));
            let frame = Bounds::from_corners(from - point(px(4.0), px(4.0)), to + point(px(4.0), px(4.0)));
            window.paint_quad(outline(frame, accent, BorderStyle::Solid));
            let handle = Bounds::centered_at(frame.bottom_right(), size(px(HANDLE), px(HANDLE)));
            window.paint_quad(fill(handle, accent).corner_radii(px(2.0)));
        }
        if let Some(Gesture::Box { from, to }) = &self.gesture {
            let corners = [from, to].map(|at| self.on_screen(at.x, at.y));
            let left_top = point(corners[0].x.min(corners[1].x), corners[0].y.min(corners[1].y));
            let right_bottom = point(corners[0].x.max(corners[1].x), corners[0].y.max(corners[1].y));
            window.paint_quad(fill(Bounds::from_corners(left_top, right_bottom), accent.opacity(0.1)));
        }
    }

    fn paint_grid(&self, window: &mut Window, cx: &App) {
        let step = 24.0;
        if self.zoom < 0.5 {
            return;
        }
        let color = cx.tones().ink.faint.opacity(0.28);
        let (width, height) =
            (f32::from(self.bounds.size.width) / self.zoom, f32::from(self.bounds.size.height) / self.zoom);
        let mut y = (self.origin.y / step).ceil() * step;
        while y < self.origin.y + height {
            let mut x = (self.origin.x / step).ceil() * step;
            while x < self.origin.x + width {
                window.paint_quad(fill(Bounds::centered_at(self.on_screen(x, y), size(px(1.5), px(1.5))), color));
                x += step;
            }
            y += step;
        }
    }

    fn paint_element(&self, element: &Element, window: &mut Window, cx: &mut App) {
        let stroke = ink(element.stroke(), cx).opacity(element.alpha());
        let fill_color = element.fill().and_then(|color| wash(color, cx)).map(|color| color.opacity(element.alpha()));
        let width = px(element.line_width() * self.zoom);
        let bounds_of = |element: &Element| {
            Bounds::from_corners(
                self.on_screen(element.x, element.y),
                self.on_screen(element.right(), element.bottom()),
            )
        };
        let bounds = bounds_of(element);
        let path = |points: &[[f32; 2]]| -> Vec<Point<Pixels>> {
            points.iter().map(|[x, y]| self.on_screen(*x, *y)).collect()
        };
        match element.shape {
            Shape::Rectangle => {
                let style = if element.is_solid() { BorderStyle::Solid } else { BorderStyle::Dashed };
                let radius = px(element.radius() * self.zoom);
                let inside = fill_color.unwrap_or(transparent_black());
                window.paint_quad(quad(bounds, radius, inside, width, stroke, style));
            }
            Shape::Ellipse => paint_ellipse(bounds, fill_color, stroke, width, window),
            Shape::Diamond => paint_polygon(&path(&element.path()), fill_color, stroke, width, window),
            Shape::Arrow | Shape::Line | Shape::Freedraw => {
                let label = self.scene.label_of(element).map(|label| bounds_of(label).dilate(px(3.0 * self.zoom)));
                for part in around(path(&element.path()), label) {
                    paint_line(&part, element.shape == Shape::Freedraw, stroke, width, window);
                }
                if let Some(head) = element.arrow_head() {
                    paint_line(&path(&head), false, stroke, width, window);
                }
            }
            Shape::Text => self.paint_text(element, stroke, window, cx),
            Shape::Other => window.paint_quad(outline(bounds, cx.tones().ink.faint, BorderStyle::Dashed)),
        }
    }

    fn paint_text(&self, element: &Element, color: Hsla, window: &mut Window, cx: &mut App) {
        let size = element.text_size();
        let line_height = px(size * LINE_HEIGHT * self.zoom);
        for (index, line) in element.text.lines().enumerate().filter(|(_, line)| !line.is_empty()) {
            let run = TextRun {
                len: line.len(),
                font: window.text_style().font(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(line.to_owned().into(), px(size * self.zoom), &[run], None);
            let mut at = self.on_screen(element.x, element.y + index as f32 * size * LINE_HEIGHT);
            if element.is_centered() {
                at.x += (px(element.width * self.zoom) - shaped.width()) / 2.0;
            }
            let _ = shaped.paint(at, line_height, TextAlign::Left, None, window, cx);
        }
    }
}

fn paint_polygon(
    corners: &[Point<Pixels>],
    fill_color: Option<Hsla>,
    stroke: Hsla,
    width: Pixels,
    window: &mut Window,
) {
    let outline = |mut path: PathBuilder| {
        path.move_to(corners[0]);
        corners[1..].iter().for_each(|corner| path.line_to(*corner));
        path.close();
        path.build()
    };
    if let (Some(color), Ok(path)) = (fill_color, outline(PathBuilder::fill())) {
        window.paint_path(path, color);
    }
    if let Ok(path) = outline(PathBuilder::stroke(width)) {
        window.paint_path(path, stroke);
    }
}

fn paint_ellipse(bounds: Bounds<Pixels>, fill_color: Option<Hsla>, stroke: Hsla, width: Pixels, window: &mut Window) {
    let center = bounds.center();
    let corners: Vec<Point<Pixels>> = (0..64)
        .map(|step| {
            let angle = step as f32 / 64.0 * std::f32::consts::TAU;
            center + point(bounds.size.width / 2.0 * angle.cos(), bounds.size.height / 2.0 * angle.sin())
        })
        .collect();
    paint_polygon(&corners, fill_color, stroke, width, window);
}

/// The parts of a line that are not behind its label.
fn around(line: Vec<Point<Pixels>>, label: Option<Bounds<Pixels>>) -> Vec<Vec<Point<Pixels>>> {
    let Some(label) = label else { return vec![line] };
    let (mut parts, mut part) = (Vec::new(), line[..1].to_vec());
    for pair in line.windows(2) {
        if let Some((enters, leaves)) = crossing(pair[0], pair[1], label) {
            let at = |share: f32| pair[0] + (pair[1] - pair[0]) * share;
            part.push(at(enters));
            parts.push(std::mem::replace(&mut part, vec![at(leaves)]));
        }
        part.push(pair[1]);
    }
    parts.push(part);
    parts
}

/// Where the way between two points goes into a box and leaves it, as shares of its length.
fn crossing(from: Point<Pixels>, to: Point<Pixels>, inside: Bounds<Pixels>) -> Option<(f32, f32)> {
    let (mut enters, mut leaves) = (0.0_f32, 1.0_f32);
    let sides = [(from.x, to.x, inside.left(), inside.right()), (from.y, to.y, inside.top(), inside.bottom())];
    for (from, to, low, high) in sides {
        if from == to {
            if from < low || from > high {
                return None;
            }
            continue;
        }
        let (a, b) = ((low - from) / (to - from), (high - from) / (to - from));
        (enters, leaves) = (enters.max(a.min(b)), leaves.min(a.max(b)));
    }
    (enters < leaves).then_some((enters, leaves))
}

/// Draws a line through points; one drawn by hand is smoothed.
fn paint_line(points: &[Point<Pixels>], smooth: bool, color: Hsla, width: Pixels, window: &mut Window) {
    let [first, rest @ ..] = points else { return };
    if rest.is_empty() {
        return;
    }
    let mut path = PathBuilder::stroke(width);
    path.move_to(*first);
    if smooth {
        for pair in points.windows(2).skip(1) {
            let middle = point((pair[0].x + pair[1].x) / 2.0, (pair[0].y + pair[1].y) / 2.0);
            path.curve_to(middle, pair[0]);
        }
        path.line_to(points[points.len() - 1]);
    } else {
        rest.iter().for_each(|next| path.line_to(*next));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A drawing's color in the window: black ink, made for white paper, is the text's color on a dark one.
pub fn ink(color: &str, cx: &App) -> Hsla {
    let parsed: Hsla = Rgba::try_from(color).map_or(cx.theme().foreground, Into::into);
    match (cx.theme().is_dark(), parsed.s < 0.12) {
        (true, true) => hsla(parsed.h, parsed.s, 1.0 - parsed.l, parsed.a),
        (true, false) => hsla(parsed.h, parsed.s, parsed.l.max(0.68), parsed.a),
        (false, _) => parsed,
    }
}

/// A fill, softened on a dark ground, where Excalidraw's pastels would glare.
fn wash(color: &str, cx: &App) -> Option<Hsla> {
    let parsed: Hsla = Rgba::try_from(color).ok()?.into();
    (color != "transparent")
        .then(|| if cx.theme().is_dark() { hsla(parsed.h, parsed.s * 0.55, 0.26, 1.0) } else { parsed })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, Pixels, Point, point, px};

    use super::around;

    #[test]
    fn a_line_makes_room_for_its_label() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let label = Bounds::from_corners(at(25.0, -12.5), at(75.0, 12.5));
        let parts = |line: Vec<Point<Pixels>>| around(line, Some(label));
        assert_eq!(
            parts(vec![at(0.0, 0.0), at(100.0, 0.0)]),
            [[at(0.0, 0.0), at(25.0, 0.0)], [at(75.0, 0.0), at(100.0, 0.0)]]
        );
        // One that goes past it is whole, and so is one that turns beside it.
        let past = vec![at(0.0, 20.0), at(100.0, 20.0)];
        assert_eq!(parts(past.clone()), [past]);
        // One that turns behind it goes on from where it comes out.
        let turns = parts(vec![at(0.0, 0.0), at(50.0, 0.0), at(50.0, 50.0)]);
        assert_eq!((turns[0][1], turns.last().unwrap()[0]), (at(25.0, 0.0), at(50.0, 12.5)));
    }
}
