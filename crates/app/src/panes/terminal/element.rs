//! Drawing a terminal's grid. Box drawing, blocks and Powerline's separators are drawn as shapes, so they meet at the
//! cells' edges whatever the font does.

use std::sync::Arc;

use casterm_term::{Cursor, CursorShape, Frame, Line, Rgb, Run};
use gpui_kit::*;

use super::TerminalView;

/// A cell's size in the window, a whole number of device pixels so every column is as wide as the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub cell: Size<Pixels>,
    pub font_size: Pixels,
}

pub fn measure(font: &Font, font_size: Pixels, line_height: f32, window: &Window) -> Metrics {
    let text = window.text_system();
    let id = text.resolve_font(font);
    let width = text.advance(id, font_size, 'm').map_or(font_size * 0.6, |advance| advance.width);
    let scale = window.scale_factor();
    let whole = |length: Pixels| px((f32::from(length) * scale).round().max(1.0) / scale);
    Metrics { cell: size(whole(width), whole(font_size * line_height)), font_size }
}

pub fn color(rgb: Rgb) -> Hsla {
    Rgba { r: f32::from(rgb.r) / 255.0, g: f32::from(rgb.g) / 255.0, b: f32::from(rgb.b) / 255.0, a: 1.0 }.into()
}

/// The space around the grid.
pub const PADDING: Pixels = px(10.0);

pub struct TerminalElement {
    pub view: Entity<TerminalView>,
}

pub struct Prepared {
    metrics: Metrics,
    grid: Bounds<Pixels>,
    hitbox: Hitbox,
    font: Font,
    selection: Hsla,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepared;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style { size: size(relative(1.0).into(), relative(1.0).into()), ..Style::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepared {
        let font = self.view.read(cx).font.clone();
        let metrics = self.view.read(cx).metrics(window, cx);
        let grid = Bounds {
            origin: bounds.origin + point(PADDING, PADDING),
            size: size(bounds.size.width - PADDING * 2.0, bounds.size.height - PADDING * 1.5),
        };
        self.view.update(cx, |view, _| view.fit(grid, metrics, window.scale_factor()));
        Prepared {
            metrics,
            grid,
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            font,
            selection: gpui_kit::component::ActiveTheme::theme(cx).selection,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        prepared: &mut Prepared,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(prepared.grid, self.view.clone()), cx);
        TerminalView::listen(&self.view, &prepared.hitbox, window);

        let focused = focus.is_focused(window) && window.is_window_active();
        let Some(frame) = self.view.update(cx, |view, _| view.frame()) else { return };
        let mask = ContentMask { bounds: prepared.hitbox.bounds, ..Default::default() };
        window.with_content_mask(Some(mask), |window| {
            for (row, line) in frame.lines.iter().enumerate() {
                paint_line(prepared, row, line, window, cx);
            }
            paint_images(&self.view, prepared, &frame, window, cx);
            paint_overlays(&self.view, prepared, &frame, focused, window, cx);
        });
    }
}

fn cell_at(prepared: &Prepared, col: i32, row: i32) -> Point<Pixels> {
    let Size { width, height } = prepared.metrics.cell;
    prepared.grid.origin + point(width * col as f32, height * row as f32)
}

fn cells(prepared: &Prepared, cols: std::ops::Range<u16>, row: usize) -> Bounds<Pixels> {
    let Size { width, height } = prepared.metrics.cell;
    let origin = cell_at(prepared, cols.start.into(), row as i32);
    Bounds { origin, size: size(width * f32::from(cols.end - cols.start), height) }
}

fn paint_line(prepared: &Prepared, row: usize, line: &Line, window: &mut Window, cx: &mut App) {
    for (cols, background) in &line.backgrounds {
        window.paint_quad(fill(cells(prepared, cols.clone(), row), color(*background)));
    }
    if let Some(selected) = &line.selected {
        window.paint_quad(fill(cells(prepared, selected.clone(), row), prepared.selection));
    }
    for run in &line.runs {
        paint_run(prepared, row, run, window, cx);
    }
}

fn paint_run(prepared: &Prepared, row: usize, run: &Run, window: &mut Window, cx: &mut App) {
    let mut ink = color(run.style.color);
    if run.style.faint {
        ink.a *= 0.6;
    }
    let mut text = run.text.clone();
    if text.chars().any(super::shapes::is_shape) {
        for (offset, character) in run.text.chars().enumerate() {
            if super::shapes::is_shape(character) {
                let col = run.col + offset as u16;
                super::shapes::paint(character, cells(prepared, col..col + 1, row), ink, window);
            }
        }
        text = text.chars().map(|character| if super::shapes::is_shape(character) { ' ' } else { character }).collect();
        if text.trim().is_empty() {
            return;
        }
    }
    let mut font = prepared.font.clone();
    if run.style.bold {
        font.weight = FontWeight::BOLD;
    }
    if run.style.italic {
        font.style = FontStyle::Italic;
    }
    let text_run = TextRun {
        len: text.len(),
        font,
        color: ink,
        background_color: None,
        underline: run.style.underline.map(|underline| UnderlineStyle {
            thickness: px(1.0),
            color: underline.color.map(color).or(Some(ink)),
            wavy: underline.wavy,
        }),
        strikethrough: run
            .style
            .strikethrough
            .then_some(StrikethroughStyle { thickness: px(1.0), color: Some(ink) }),
    };
    let Metrics { cell, font_size } = prepared.metrics;
    // A cluster or a wide character keeps the width its font gives it, and a run of cells is held to the grid.
    let single = run.cells != run.text.chars().count() as u16;
    let width = (!single).then_some(cell.width);
    let shaped = window.text_system().shape_line(text.into(), font_size, &[text_run], width);
    let origin = cell_at(prepared, run.col.into(), row as i32);
    let _ = shaped.paint(origin, cell.height, TextAlign::Left, None, window, cx);
}

fn paint_images(view: &Entity<TerminalView>, prepared: &Prepared, frame: &Frame, window: &mut Window, cx: &mut App) {
    if frame.images.is_empty() {
        return;
    }
    let scale = window.scale_factor();
    let device = |length: u32| px(length as f32 / scale);
    for image in &frame.images {
        let Some(texture) = view.update(cx, |view, _| view.texture(image)) else { continue };
        let origin = cell_at(prepared, image.col, image.row) + point(device(image.offset.0), device(image.offset.1));
        let bounds = Bounds { origin, size: size(device(image.size.0), device(image.size.1)) };
        let _ = window.paint_image(bounds, bounds, Corners::default(), texture, 0, false);
    }
}

pub fn texture(image: &casterm_term::Image) -> Option<Arc<RenderImage>> {
    // The window's images are blue first.
    let mut pixels = image.rgba.as_ref().clone();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(image.width, image.height, pixels)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

fn paint_overlays(
    view: &Entity<TerminalView>,
    prepared: &Prepared,
    frame: &Frame,
    focused: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let (link, composing, cursor_on) = {
        let view = view.read(cx);
        (view.hovered_link.clone(), view.composing.clone(), view.cursor_on)
    };
    if let Some(link) = link {
        let bounds = cells(prepared, link.cols, link.row.into());
        let line = Bounds { origin: bounds.bottom_left() - point(px(0.0), px(2.0)), size: size(bounds.size.width, px(1.0)) };
        window.paint_quad(fill(line, gpui_kit::component::ActiveTheme::theme(cx).link));
    }
    let Some(cursor) = frame.cursor else { return };
    if let Some(text) = composing {
        paint_composition(prepared, cursor, &text, frame, window, cx);
        return;
    }
    paint_cursor(prepared, cursor, frame, focused, cursor_on, window, cx);
}

/// Text the input method still composes, over the cells after the cursor.
fn paint_composition(
    prepared: &Prepared,
    cursor: Cursor,
    text: &str,
    frame: &Frame,
    window: &mut Window,
    cx: &mut App,
) {
    let ink = color(frame.foreground);
    let run = TextRun {
        len: text.len(),
        font: prepared.font.clone(),
        color: ink,
        background_color: None,
        underline: Some(UnderlineStyle { thickness: px(1.0), color: Some(ink), wavy: false }),
        strikethrough: None,
    };
    let origin = cell_at(prepared, cursor.col.into(), cursor.row.into());
    let shaped = window.text_system().shape_line(text.to_owned().into(), prepared.metrics.font_size, &[run], None);
    let height = prepared.metrics.cell.height;
    window.paint_quad(fill(Bounds { origin, size: size(shaped.width(), height) }, color(frame.background)));
    let _ = shaped.paint(origin, height, TextAlign::Left, None, window, cx);
}

fn paint_cursor(
    prepared: &Prepared,
    cursor: Cursor,
    frame: &Frame,
    focused: bool,
    on: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let width = if cursor.wide { 2 } else { 1 };
    let bounds = cells(prepared, cursor.col..cursor.col + width, cursor.row.into());
    let ink = color(cursor.color);
    if !focused {
        window.paint_quad(outline(bounds, ink.opacity(0.7), BorderStyle::Solid));
        return;
    }
    if cursor.blinks && !on {
        return;
    }
    match cursor.shape {
        CursorShape::Bar => window.paint_quad(fill(Bounds { size: size(px(2.0), bounds.size.height), ..bounds }, ink)),
        CursorShape::Underline => {
            let origin = bounds.bottom_left() - point(px(0.0), px(2.0));
            window.paint_quad(fill(Bounds { origin, size: size(bounds.size.width, px(2.0)) }, ink));
        }
        CursorShape::Block => {
            window.paint_quad(fill(bounds, ink));
            // The character under the block, in the background's color.
            let line = &frame.lines[usize::from(cursor.row)];
            let under = line.runs.iter().find(|run| (run.col..run.col + run.cells).contains(&cursor.col));
            if let Some(run) = under {
                let offset = usize::from(cursor.col - run.col);
                let alone = run.cells != run.text.chars().count() as u16;
                let text = if alone { run.text.clone() } else { run.text.chars().skip(offset).take(1).collect() };
                let mut style = run.style;
                (style.color, style.faint, style.underline) = (frame.background, false, None);
                let run = Run { col: cursor.col, cells: width, text, style };
                paint_run(prepared, cursor.row.into(), &run, window, cx);
            }
        }
    }
}
