//! Drawing a terminal's grid. Box drawing, blocks and Powerline's separators are drawn as shapes, so they meet at the
//! cells' edges whatever the font does.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use casterm_term::{Area, Cursor, CursorShape, Frame, Image, Line, Rgb, Run};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

use super::typing::TextInput;
use super::{TerminalView, shapes};
use crate::window::config::Config;
use crate::window::text_scale::TextScale;
use crate::window::theme::terminal_colors;

/// A cell's size in the window, a whole number of device pixels so every column is as wide as the next.
pub struct Metrics {
    pub cell: Size<Pixels>,
    font: Font,
    font_size: Pixels,
}

impl Metrics {
    /// Those of the user's font.
    fn now(window: &Window, cx: &App) -> Self {
        let config = &cx.global::<Config>().window;
        let (font, font_size) = (font(config.font.clone()), cx.global::<TextScale>().code(config));
        let text = window.text_system();
        let width = text.advance(text.resolve_font(&font), font_size, 'm');
        let width = width.map_or(font_size * 0.6, |advance| advance.width);
        let scale = window.scale_factor();
        let whole = |length: Pixels| px((f32::from(length) * scale).round().max(1.0) / scale);
        Self { cell: size(whole(width), whole(font_size * config.line_height)), font, font_size }
    }
}

impl Metrics {
    /// Those of a terminal drawn small. Cells take the exact scale, so that all of it fits.
    fn scaled(self, scale: f32) -> Self {
        let letters = letters_at(scale);
        Self { cell: self.cell.map(|length| length * scale), font: self.font, font_size: self.font_size * letters }
    }
}

/// How large letters are at a scale. They come in sizes a tenth apart, or each step of a zoom would have to make all of
/// them anew.
pub fn letters_at(scale: f32) -> f32 {
    const STEP: f32 = 0.9;
    if scale < 0.999 { STEP.powf((scale.ln() / STEP.ln()).round()) } else { 1.0 }
}

fn color(rgb: Rgb) -> Hsla {
    Rgba { r: f32::from(rgb.r) / 255.0, g: f32::from(rgb.g) / 255.0, b: f32::from(rgb.b) / 255.0, a: 1.0 }.into()
}

/// The space around the grid, which begins where the words of the pane's header do.
const PADDING: Edges<Pixels> = Edges { top: px(4.0), right: px(16.0), bottom: px(8.0), left: px(16.0) };

pub struct TerminalElement {
    pub view: Entity<TerminalView>,
}

pub struct Prepared {
    at: Place,
    hitbox: Hitbox,
}

/// Where a terminal's grid is drawn, and how.
struct Place {
    metrics: Metrics,
    /// What text without a color of its own is drawn in, which says whether the pane is in the light, and the color
    /// programs know it by.
    plain: (Hsla, Rgb),
    grid: Bounds<Pixels>,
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
        let metrics = Metrics::now(window, cx);
        let grid = Bounds {
            origin: bounds.origin + point(PADDING.left, PADDING.top),
            size: bounds.size - size(PADDING.left + PADDING.right, PADDING.top + PADDING.bottom),
        };
        self.view.update(cx, |view, _| view.fit(grid, &metrics, window.scale_factor()));
        let at = Place { metrics, plain: plain(window, cx), grid };
        Prepared { at, hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal) }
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
        window.handle_input(&focus, TextInput(self.view.clone()), cx);
        TerminalView::listen(&self.view, &prepared.hitbox, window);

        let focused = focus.is_focused(window) && window.is_window_active();
        let mask = ContentMask { bounds: prepared.hitbox.bounds };
        window.with_content_mask(Some(mask), |window| {
            self.view.update(cx, |view, cx| view.paint(&prepared.at, Some(focused), window, cx));
        });
    }
}

/// A terminal drawn small, to see what is in it. Its program keeps its size, and the pointer goes past it. It is a view
/// to be cached, so that it is only drawn again as the terminal changes.
pub struct SmallTerminal {
    terminal: Entity<TerminalView>,
    scale: f32,
    /// Whether what was written last is at the bottom of the space there is, rather than the first row at the top.
    shows_end: bool,
}

impl SmallTerminal {
    pub fn new(terminal: Entity<TerminalView>, scale: f32, shows_end: bool, cx: &mut Context<Self>) -> Self {
        cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
        Self { terminal, scale, shows_end }
    }

    pub fn set_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        if self.scale != scale {
            self.scale = scale;
            cx.notify();
        }
    }
}

impl Render for SmallTerminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (terminal, scale, shows_end) = (self.terminal.clone(), self.scale, self.shows_end);
        let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
            let metrics = Metrics::now(window, cx).scaled(scale);
            let start = if shows_end {
                let rows = terminal.update(cx, |terminal, _| terminal.rows_written());
                point(px(0.0), (bounds.size.height - metrics.cell.height * rows as f32).min(px(0.0)))
            } else {
                point(PADDING.left * scale, PADDING.top * scale)
            };
            let grid = Bounds { origin: bounds.origin + start, size: bounds.size };
            let at = Place { metrics, plain: plain(window, cx), grid };
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                terminal.update(cx, |terminal, cx| terminal.paint(&at, None, window, cx));
            });
        };
        canvas(|_, _, _| (), paint).size_full()
    }
}

/// What text without a color of its own is drawn in, and the color programs know it by.
fn plain(window: &Window, cx: &App) -> (Hsla, Rgb) {
    let [r, g, b] = terminal_colors(cx).foreground;
    (window.text_style().color, Rgb { r, g, b })
}

impl TerminalView {
    /// How many rows there are up to the last one with text.
    fn rows_written(&mut self) -> usize {
        let frame = self.engine.as_mut().and_then(|engine| engine.frame().ok());
        frame.map_or(0, |frame| frame.lines.iter().rposition(|line| !line.runs.is_empty()).map_or(0, |last| last + 1))
    }

    /// Draws the screen, with its cursor where the pane says whether it has the user.
    fn paint(&mut self, at: &Place, focused: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Self { engine, textures, hovered_link, composing, cursor_on, .. } = self;
        let Some(frame) = engine.as_mut().and_then(|engine| engine.frame().ok()) else { return };
        keep_textures(textures, &frame.images, at, window);
        let (behind, before): (Vec<_>, Vec<_>) = frame.images.iter().partition(|image| image.behind_text);
        behind.into_iter().for_each(|image| paint_image(textures, at, image, window));
        for (row, line) in frame.lines.iter().enumerate() {
            paint_line(at, row, line, window, cx);
        }
        before.into_iter().for_each(|image| paint_image(textures, at, image, window));
        if let Some(link) = hovered_link {
            let line = underline(at.cells(link.cols.clone(), link.row.into()), px(1.0));
            window.paint_quad(fill(line, cx.theme().link));
        }
        let Some(focused) = focused else { return };
        match (frame.cursor, composing) {
            (Some(cursor), Some(text)) => paint_composition(at, cursor, text, frame, window, cx),
            (Some(cursor), None) if !focused => {
                let ink = color(cursor.color).opacity(0.7);
                window.paint_quad(outline(at.cursor(&cursor), ink, BorderStyle::Solid));
            }
            (Some(cursor), None) if *cursor_on || !cursor.blinks => paint_cursor(at, &cursor, frame, window, cx),
            _ => {}
        }
    }
}

impl Place {
    fn cell(&self, col: i32, row: i32) -> Point<Pixels> {
        let Size { width, height } = self.metrics.cell;
        self.grid.origin + point(width * col as f32, height * row as f32)
    }

    fn cells(&self, cols: Range<u16>, row: usize) -> Bounds<Pixels> {
        let Size { width, height } = self.metrics.cell;
        let origin = self.cell(cols.start.into(), row as i32);
        Bounds { origin, size: size(width * f32::from(cols.end - cols.start), height) }
    }

    fn area(&self, cells: &Area) -> Bounds<Pixels> {
        let Size { width, height } = self.metrics.cell;
        Bounds {
            origin: self.grid.origin + point(width * cells.x, height * cells.y),
            size: size(width * cells.width, height * cells.height),
        }
    }

    /// Where all of an image would be, of which only a part may be drawn.
    fn whole(&self, image: &Image) -> Bounds<Pixels> {
        let (drawn, part) = (self.area(&image.place), &image.part);
        let (across, down) = (drawn.size.width / part.width.max(1.0), drawn.size.height / part.height.max(1.0));
        Bounds {
            origin: drawn.origin - point(across * part.x, down * part.y),
            size: size(across * image.width as f32, down * image.height as f32),
        }
    }

    fn cursor(&self, cursor: &Cursor) -> Bounds<Pixels> {
        self.cells(cursor.col..cursor.col + if cursor.wide { 2 } else { 1 }, cursor.row.into())
    }
}

/// The lowest part of some cells.
fn underline(cells: Bounds<Pixels>, height: Pixels) -> Bounds<Pixels> {
    Bounds { origin: cells.bottom_left() - point(px(0.0), px(2.0)), size: size(cells.size.width, height) }
}

fn paint_line(at: &Place, row: usize, line: &Line, window: &mut Window, cx: &mut App) {
    for (cols, background) in &line.backgrounds {
        window.paint_quad(fill(at.cells(cols.clone(), row), color(*background)));
    }
    if let Some(selected) = &line.selected {
        window.paint_quad(fill(at.cells(selected.clone(), row), cx.theme().selection));
    }
    for run in &line.runs {
        paint_run(at, row, run, window, cx);
    }
}

fn paint_run(at: &Place, row: usize, run: &Run, window: &mut Window, cx: &mut App) {
    let mut ink = if run.style.color == at.plain.1 { at.plain.0 } else { color(run.style.color) };
    if run.style.faint {
        ink.a *= 0.6;
    }
    let mut text = SharedString::from(&run.text);
    if text.chars().any(shapes::is_shape) {
        for (col, character) in (run.col..).zip(run.text.chars()).filter(|(_, it)| shapes::is_shape(*it)) {
            shapes::paint(character, at.cells(col..col + 1, row), ink, window);
        }
        text = run.text.replace(shapes::is_shape, " ").into();
        if text.trim().is_empty() {
            return;
        }
    }
    let mut font = at.metrics.font.clone();
    if run.style.bold {
        font.weight = FontWeight::BOLD;
    }
    if run.style.italic {
        font.style = FontStyle::Italic;
    }
    let look = TextRun {
        len: text.len(),
        font,
        color: ink,
        background_color: None,
        underline: run.style.underline.map(|underline| UnderlineStyle {
            thickness: px(1.0),
            color: underline.color.map(color).or(Some(ink)),
            wavy: underline.wavy,
        }),
        strikethrough: run.style.strikethrough.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(ink) }),
    };
    // A cluster or a wide character keeps the width its font gives it, and a run of cells is held to the grid.
    let width = (!run.is_alone()).then_some(at.metrics.cell.width);
    let shaped = window.text_system().shape_line(text, at.metrics.font_size, &[look], width);
    let origin = at.cell(run.col.into(), row as i32);
    let _ = shaped.paint(origin, at.metrics.cell.height, TextAlign::Left, None, window, cx);
}

type Textures = HashMap<(u32, u64), Arc<RenderImage>>;

/// Makes the textures of images that came, and lets go of those of images that left.
fn keep_textures(textures: &mut Textures, images: &[Image], at: &Place, window: &mut Window) {
    let scale = window.scale_factor();
    let mut gone: Vec<_> = textures.extract_if(|key, _| images.iter().all(|image| image.key != *key)).collect();
    for image in images {
        let wanted = at.whole(image).size.map(|length| (f32::from(length) * scale).round() as u32);
        let wanted = (wanted.width.clamp(1, image.width), wanted.height.clamp(1, image.height));
        // It is made again for larger text. What is drawn small beside it uses the same one, and with the part that is
        // drawn its size differs by a pixel or two.
        let does = textures.get(&image.key).is_some_and(|texture| {
            let has = texture.size(0).map(|length| length.0 as u32 * 101 / 100);
            has.width >= wanted.0 && has.height >= wanted.1
        });
        if !does && let Some(texture) = texture(image, wanted) {
            gone.extend(textures.insert(image.key, texture).map(|before| (image.key, before)));
        }
    }
    for (_, texture) in gone {
        let _ = window.drop_image(texture);
    }
}

/// An image as the window draws it, no larger than that: the window takes a pixel for each it draws, which leaves letters
/// in pieces where several come to one.
fn texture(image: &Image, (width, height): (u32, u32)) -> Option<Arc<RenderImage>> {
    let rgba = image.rgba.as_slice();
    let whole = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(image.width, image.height, rgba)?;
    let mut pixels = image::imageops::thumbnail(&whole, width, height);
    // The window's images are blue first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

fn paint_image(textures: &Textures, at: &Place, image: &Image, window: &mut Window) {
    let Some(texture) = textures.get(&image.key) else { return };
    let _ = window.paint_image(at.area(&image.place), at.whole(image), Corners::default(), texture.clone(), 0, false);
}

/// Text the input method still composes, over the cells after the cursor.
fn paint_composition(at: &Place, cursor: Cursor, text: &str, frame: &Frame, window: &mut Window, cx: &mut App) {
    let ink = color(frame.foreground);
    let look = TextRun {
        len: text.len(),
        font: at.metrics.font.clone(),
        color: ink,
        background_color: None,
        underline: Some(UnderlineStyle { thickness: px(1.0), color: Some(ink), wavy: false }),
        strikethrough: None,
    };
    let origin = at.cell(cursor.col.into(), cursor.row.into());
    let shaped = window.text_system().shape_line(text.to_owned().into(), at.metrics.font_size, &[look], None);
    let height = at.metrics.cell.height;
    window.paint_quad(fill(Bounds { origin, size: size(shaped.width(), height) }, color(frame.background)));
    let _ = shaped.paint(origin, height, TextAlign::Left, None, window, cx);
}

fn paint_cursor(at: &Place, cursor: &Cursor, frame: &Frame, window: &mut Window, cx: &mut App) {
    let (bounds, ink) = (at.cursor(cursor), color(cursor.color));
    match cursor.shape {
        CursorShape::Bar => window.paint_quad(fill(Bounds { size: size(px(2.0), bounds.size.height), ..bounds }, ink)),
        CursorShape::Underline => window.paint_quad(fill(underline(bounds, px(2.0)), ink)),
        CursorShape::Block => {
            window.paint_quad(fill(bounds, ink));
            // The character under the block, in the background's color.
            let runs = frame.lines.get(usize::from(cursor.row)).into_iter().flat_map(|line| &line.runs);
            if let Some(mut under) = runs.into_iter().find_map(|run| run.at(cursor.col)) {
                (under.style.color, under.style.faint, under.style.underline) = (frame.background, false, None);
                paint_run(at, cursor.row.into(), &under, window, cx);
            }
        }
    }
}
