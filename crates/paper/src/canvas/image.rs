//! A drawing as an image, for agents to look at and for other programs.

use std::fmt::Write;
use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};

use super::{Element, FONT_SIZE, LINE_HEIGHT, Scene, Shape};

const MARGIN: f32 = 24.0;
/// The longest side of an image, which is as much as models look at.
const LONGEST_SIDE: f32 = 1568.0;

pub fn svg(scene: &Scene) -> String {
    let [left, top, right, bottom] = scene.bounds().unwrap_or([0.0, 0.0, 400.0, 300.0]);
    let (x, y) = (left - MARGIN, top - MARGIN);
    let (width, height) = (right - left + 2.0 * MARGIN, bottom - top + 2.0 * MARGIN);
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{x} {y} {width} {height}"><rect x="{x}" y="{y}" width="{width}" height="{height}" fill="#ffffff"/>"##
    );
    scene.visible().for_each(|element| draw(element, &mut svg));
    svg.push_str("</svg>");
    svg
}

fn draw(element: &Element, svg: &mut String) {
    let Element { x, y, width, height, .. } = element;
    let stroke = escape(element.stroke_color.as_deref().unwrap_or("#1e1e1e"));
    let fill = match element.background_color.as_deref() {
        None | Some("transparent" | "") => "none".into(),
        Some(color) => escape(color),
    };
    let stroke_width = element.stroke_width.unwrap_or(2.0);
    let dash = match element.stroke_style.as_deref() {
        Some("dashed") => format!(r#" stroke-dasharray="{} {}""#, stroke_width * 4.0, stroke_width * 3.0),
        Some("dotted") => format!(r#" stroke-dasharray="{stroke_width} {}""#, stroke_width * 2.0),
        _ => String::new(),
    };
    let look = format!(
        r#"stroke="{stroke}" stroke-width="{stroke_width}" stroke-linecap="round" stroke-linejoin="round" opacity="{}"{dash}"#,
        element.opacity.unwrap_or(100.0) / 100.0
    );
    let _ = match element.shape {
        Shape::Rectangle => {
            let radius = if element.rest.get("roundness").is_some_and(|it| !it.is_null()) {
                width.min(*height) * 0.12
            } else {
                0.0
            };
            let radius = radius.min(32.0);
            write!(
                svg,
                r#"<rect x="{x}" y="{y}" width="{width}" height="{height}" rx="{radius}" fill="{fill}" {look}/>"#
            )
        }
        Shape::Ellipse => {
            let (rx, ry) = (width / 2.0, height / 2.0);
            write!(svg, r#"<ellipse cx="{}" cy="{}" rx="{rx}" ry="{ry}" fill="{fill}" {look}/>"#, x + rx, y + ry)
        }
        Shape::Diamond => {
            let (cx, cy) = (x + width / 2.0, y + height / 2.0);
            let (right, bottom) = (element.right(), element.bottom());
            write!(svg, r#"<polygon points="{cx},{y} {right},{cy} {cx},{bottom} {x},{cy}" fill="{fill}" {look}/>"#)
        }
        Shape::Arrow | Shape::Line | Shape::Freedraw => line(element, &look, svg),
        Shape::Text => text(element, &stroke, svg),
        Shape::Other => Ok(()),
    };
}

fn line(element: &Element, look: &str, svg: &mut String) -> std::fmt::Result {
    let points: Vec<[f32; 2]> = element.points.iter().map(|[x, y]| [element.x + x, element.y + y]).collect();
    let path: Vec<String> = points.iter().map(|[x, y]| format!("{x},{y}")).collect();
    write!(svg, r#"<polyline points="{}" fill="none" {look}/>"#, path.join(" "))?;
    if element.shape == Shape::Arrow
        && let Some([[ax, ay], [bx, by], [cx, cy]]) = arrow_head(&points)
    {
        write!(svg, r#"<polyline points="{ax},{ay} {bx},{by} {cx},{cy}" fill="none" {look}/>"#)?;
    }
    Ok(())
}

/// The three points of the head at the end of a line.
pub fn arrow_head(points: &[[f32; 2]]) -> Option<[[f32; 2]; 3]> {
    let [.., [ax, ay], [bx, by]] = points else { return None };
    let length = (bx - ax).hypot(by - ay);
    let size = length.min(14.0);
    let angle = (by - ay).atan2(bx - ax);
    let side = |turn: f32| [bx - size * (angle + turn).cos(), by - size * (angle + turn).sin()];
    (length > 0.0).then(|| [side(0.45), [*bx, *by], side(-0.45)])
}

fn text(element: &Element, color: &str, svg: &mut String) -> std::fmt::Result {
    let size = element.font_size.unwrap_or(FONT_SIZE);
    let centered = element.rest.get("textAlign").is_some_and(|align| align == "center");
    let (x, anchor) = if centered { (element.x + element.width / 2.0, "middle") } else { (element.x, "start") };
    for (index, line) in element.text.lines().enumerate() {
        let y = element.y + size * (index as f32 * LINE_HEIGHT + 0.95);
        let line = escape(line);
        write!(
            svg,
            r#"<text x="{x}" y="{y}" font-family="Helvetica, Arial, sans-serif" font-size="{size}" text-anchor="{anchor}" fill="{color}">{line}</text>"#
        )?;
    }
    Ok(())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

pub fn png(scene: &Scene) -> Result<Vec<u8>> {
    let options = usvg::Options { fontdb: FONTS.clone(), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(&svg(scene), &options).context("the drawing cannot be drawn")?;
    let size = tree.size();
    let scale = (LONGEST_SIDE / size.width().max(size.height())).min(2.0);
    let (width, height) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
    let mut pixels = tiny_skia::Pixmap::new(width.max(1), height.max(1)).context("the drawing is too large")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    pixels.encode_png().context("the image cannot be written")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_drawing_becomes_an_image() {
        let mut scene = Scene::default();
        scene
            .draw(json!([{ "type": "rectangle", "x": 0, "y": 0, "width": 100, "height": 60, "label": "a < b" }]))
            .unwrap();
        assert!(svg(&scene).contains("a &lt; b"));
        assert!(png(&scene).unwrap().starts_with(b"\x89PNG"));
    }
}
