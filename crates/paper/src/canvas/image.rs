//! A drawing as an image, for agents to look at and for other programs.

use std::fmt::Write;
use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};

use super::{Element, LINE_HEIGHT, Scene, Shape};

const MARGIN: f32 = 24.0;
/// The longest side of an image, which is as much as models look at.
const LONGEST_SIDE: f32 = 1568.0;

fn svg(scene: &Scene) -> String {
    let [left, top, right, bottom] = scene.bounds().unwrap_or([0.0, 0.0, 400.0, 300.0]);
    let (x, y) = (left - MARGIN, top - MARGIN);
    let (width, height) = (right - left + 2.0 * MARGIN, bottom - top + 2.0 * MARGIN);
    let paper = |x: f32, y: f32, width: f32, height: f32| {
        format!(r#"<rect x="{x}" y="{y}" width="{width}" height="{height}" fill="white"/>"#)
    };
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{x} {y} {width} {height}">"#
    );
    svg.push_str(&paper(x, y, width, height));
    for element in scene.visible() {
        if scene.is_on_line(element) {
            svg.push_str(&paper(element.x, element.y, element.width, element.height));
        }
        draw(element, &mut svg);
    }
    svg.push_str("</svg>");
    svg
}

fn draw(element: &Element, svg: &mut String) {
    let Element { x, y, width, height, .. } = element;
    let stroke = escape(element.stroke());
    let fill = element.fill().map_or("none".into(), escape);
    let line_width = element.line_width();
    let dash = match element.stroke_style.as_deref() {
        _ if element.is_solid() => String::new(),
        Some("dotted") => format!(r#" stroke-dasharray="{line_width} {}""#, line_width * 2.0),
        _ => format!(r#" stroke-dasharray="{} {}""#, line_width * 4.0, line_width * 3.0),
    };
    let look = format!(
        r#"stroke="{stroke}" stroke-width="{line_width}" stroke-linecap="round" stroke-linejoin="round" opacity="{}"{dash}"#,
        element.alpha()
    );
    let _ = match element.shape {
        Shape::Rectangle => {
            let radius = element.radius();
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
            write!(svg, r#"<polygon points="{}" fill="{fill}" {look}/>"#, points(&element.path()))
        }
        Shape::Arrow | Shape::Line | Shape::Freedraw => {
            let head = element.arrow_head().map(Vec::from);
            [element.path()]
                .into_iter()
                .chain(head)
                .try_for_each(|path| write!(svg, r#"<polyline points="{}" fill="none" {look}/>"#, points(&path)))
        }
        Shape::Text => text(element, &stroke, svg),
        Shape::Other => Ok(()),
    };
}

fn points(path: &[[f32; 2]]) -> String {
    path.iter().map(|[x, y]| format!("{x},{y}")).collect::<Vec<_>>().join(" ")
}

fn text(element: &Element, color: &str, svg: &mut String) -> std::fmt::Result {
    let size = element.text_size();
    let middle = element.x + element.width / 2.0;
    let (x, anchor) = if element.is_centered() { (middle, "middle") } else { (element.x, "start") };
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
