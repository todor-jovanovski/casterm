//! A screen ready to draw: each line as runs of text that look the same, rebuilt only where the screen changed.

use std::ops::Range;
use std::sync::Arc;

use libghostty_vt::Terminal;
use libghostty_vt::color::Rgb;
use libghostty_vt::kitty::graphics::ImageFormat;
use libghostty_vt::render::{
    CellIteration, CellIterator, Colors, Dirty, ImageIterator, ImageLayer, ImageProtocol, RenderState, RowIterator,
    Snapshot,
};
use libghostty_vt::screen::CellWide;
use libghostty_vt::style::{Style, StyleColor};
use libghostty_vt::terminal::CursorStyle;

use crate::Result;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub cols: u16,
    pub lines: Vec<Line>,
    pub cursor: Option<Cursor>,
    pub foreground: Rgb,
    pub background: Rgb,
    pub images: Vec<Image>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub runs: Vec<Run>,
    /// Columns with a background of their own.
    pub backgrounds: Vec<(Range<u16>, Rgb)>,
    pub selected: Option<Range<u16>>,
}

/// Neighbouring cells drawn alike. Wide characters and clusters stand alone, so every run's text starts on its column.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub col: u16,
    pub cells: u16,
    pub text: String,
    pub style: RunStyle,
}

impl Run {
    /// Whether it is one wide character or cluster, rather than a character for each cell.
    pub fn is_alone(&self) -> bool {
        self.text.chars().count() != usize::from(self.cells)
    }

    /// The part of the run in a column, as a run of its own.
    pub fn at(&self, col: u16) -> Option<Self> {
        let offset = usize::from(col.checked_sub(self.col).filter(|offset| *offset < self.cells)?);
        if self.is_alone() {
            return Some(self.clone());
        }
        Some(Self { col, cells: 1, text: self.text.chars().skip(offset).take(1).collect(), style: self.style })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunStyle {
    pub color: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub strikethrough: bool,
    pub underline: Option<Underline>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Underline {
    pub wavy: bool,
    pub color: Option<Rgb>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub wide: bool,
    pub shape: CursorShape,
    pub blinks: bool,
    pub color: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

/// An image a program placed on the grid (the kitty graphics protocol), with its place in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// Changes when the pixels do, so a texture made from them can be kept until then.
    pub key: (u32, u64),
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub col: i32,
    pub row: i32,
    pub offset: (u32, u32),
    /// The size it is drawn at.
    pub size: (u32, u32),
    pub behind_text: bool,
}

/// The engine's drawing state between frames.
pub(crate) struct Drawing {
    state: RenderState<'static>,
    rows: RowIterator<'static>,
    cells: CellIterator<'static>,
    images: ImageIterator<'static>,
    images_generation: Option<u64>,
    frame: Frame,
    stale: bool,
}

impl Drawing {
    pub fn new() -> Result<Self> {
        Ok(Self {
            state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            images: ImageIterator::new()?,
            images_generation: None,
            frame: Frame::default(),
            stale: true,
        })
    }

    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    pub fn update(&mut self, terminal: &Terminal<'static>) -> Result<&Frame> {
        let snapshot = self.state.update(terminal)?;
        let (cols, rows, colors) = (snapshot.cols()?, usize::from(snapshot.rows()?), snapshot.colors()?);
        let frame = &mut self.frame;
        let all = std::mem::take(&mut self.stale)
            || snapshot.dirty()? == Dirty::Full
            || (frame.cols, frame.lines.len()) != (cols, rows);
        (frame.cols, frame.foreground, frame.background) = (cols, colors.foreground, colors.background);
        frame.lines.resize(rows, Line::default());

        let mut iteration = self.rows.update(&snapshot)?;
        for line in &mut frame.lines {
            let Some(row) = iteration.next() else { break };
            line.selected = row.selection()?.map(|selection| selection.start_x..selection.end_x + 1);
            if all || row.dirty()? {
                read_line(self.cells.update(row)?, &colors, line)?;
            }
        }

        let cursor = snapshot.cursor()?;
        frame.cursor = cursor.viewport.filter(|_| cursor.visible).map(|place| Cursor {
            col: if place.at_wide_tail { place.x.saturating_sub(1) } else { place.x },
            row: place.y,
            wide: place.at_wide_tail,
            shape: match snapshot.cursor_visual_style() {
                Ok(CursorStyle::Bar) => CursorShape::Bar,
                Ok(CursorStyle::Underline) => CursorShape::Underline,
                _ => CursorShape::Block,
            },
            blinks: snapshot.cursor_blinking().unwrap_or(false),
            color: colors.cursor.unwrap_or(colors.foreground),
        });

        let generation = snapshot.image_placements_generation()?;
        if self.images_generation != Some(generation) {
            self.images_generation = Some(generation);
            frame.images = images(&mut self.images, &snapshot, terminal, &frame.images)?;
        }
        snapshot.clean()?;
        Ok(&self.frame)
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }
}

fn read_line(mut cells: CellIteration, colors: &Colors, line: &mut Line) -> Result<()> {
    line.runs.clear();
    line.backgrounds.clear();
    let mut text = String::new();
    // Whether the last run may go on, which one of a wide character or a cluster may not.
    let mut goes_on = false;
    let mut next = 0;
    while let Some(cell) = cells.next() {
        let col = next;
        next += 1;
        let width = match cell.raw_cell()?.wide()? {
            CellWide::SpacerTail | CellWide::SpacerHead => continue,
            CellWide::Wide => 2,
            _ => 1,
        };
        let style = if cell.has_styling()? { Some(cell.style()?) } else { None };
        let is = |attribute: fn(&Style) -> bool| style.as_ref().is_some_and(attribute);
        let mut color = cell.fg_color()?.unwrap_or(colors.foreground);
        let mut background = cell.bg_color()?;
        if is(|style| style.inverse) {
            background = Some(std::mem::replace(&mut color, background.unwrap_or(colors.background)));
        }
        if let Some(background) = background {
            match line.backgrounds.last_mut() {
                Some((range, last)) if range.end == col && *last == background => range.end = col + width,
                _ => line.backgrounds.push((col..col + width, background)),
            }
        }
        if cell.graphemes_len()? == 0 || is(|style| style.invisible) {
            continue;
        }
        cell.graphemes_utf8(&mut text)?;
        let look = RunStyle {
            color,
            bold: is(|style| style.bold),
            italic: is(|style| style.italic),
            faint: is(|style| style.faint),
            strikethrough: is(|style| style.strikethrough),
            underline: style.as_ref().and_then(underline),
        };
        if text == " " && look.underline.is_none() && !look.strikethrough {
            continue;
        }
        let single = width == 1 && text.chars().nth(1).is_none();
        match line.runs.last_mut() {
            Some(run) if goes_on && single && run.style == look && run.col + run.cells == col => {
                run.text.push_str(&text);
                run.cells += 1;
            }
            _ => line.runs.push(Run { col, cells: width, text: text.clone(), style: look }),
        }
        goes_on = single;
    }
    Ok(())
}

fn underline(style: &Style) -> Option<Underline> {
    use libghostty_vt::style::Underline as Kind;
    let color = match style.underline_color {
        StyleColor::Rgb(color) => Some(color),
        _ => None,
    };
    (style.underline != Kind::None).then_some(Underline { wavy: style.underline == Kind::Curly, color })
}

/// The images on the screen, taking the pixels of those that were there before from `known`.
fn images(
    iterator: &mut ImageIterator<'static>,
    snapshot: &Snapshot<'static, '_>,
    terminal: &Terminal<'static>,
    known: &[Image],
) -> Result<Vec<Image>> {
    let Ok(graphics) = terminal.kitty_graphics() else { return Ok(Vec::new()) };
    let mut placed = Vec::new();
    let mut placements = iterator.update(snapshot)?;
    while let Some(placement) = placements.next() {
        let Ok(ImageProtocol::Kitty) = placement.protocol() else { continue };
        let key = (placement.image_id()?, placement.image_generation()?);
        let Some(image) = graphics.image(key.0) else { continue };
        let (width, height) = (image.width()?, image.height()?);
        let rgba = match known.iter().find(|known| known.key == key) {
            Some(known) => known.rgba.clone(),
            None => {
                let format = image.format()?;
                let Some(rgba) = image.data()?.and_then(|data| to_rgba(data, format)) else { continue };
                Arc::new(rgba)
            }
        };
        if rgba.len() != width as usize * height as usize * 4 {
            continue;
        }
        placed.push((
            placement.z()?,
            Image {
                key,
                width,
                height,
                rgba,
                col: placement.viewport_col()?,
                row: placement.viewport_row()?,
                offset: (placement.cell_offset_x()?, placement.cell_offset_y()?),
                size: (placement.pixel_width()?, placement.pixel_height()?),
                behind_text: placement.layer()? != ImageLayer::AboveText,
            },
        ));
    }
    placed.sort_by_key(|(z, _)| *z);
    Ok(placed.into_iter().map(|(_, image)| image).collect())
}

fn to_rgba(data: &[u8], format: ImageFormat) -> Option<Vec<u8>> {
    Some(match format {
        ImageFormat::Rgba => data.to_vec(),
        ImageFormat::Rgb => data.as_chunks::<3>().0.iter().flat_map(|[r, g, b]| [*r, *g, *b, 255]).collect(),
        ImageFormat::Gray => data.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        ImageFormat::GrayAlpha => data.as_chunks::<2>().0.iter().flat_map(|[v, a]| [*v, *v, *v, *a]).collect(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crate::engine::tests::engine;

    #[test]
    fn cells_that_look_alike_are_one_run_and_wide_ones_stand_alone() {
        let mut engine = engine();
        engine.write("ab\x1b[1mcd\x1b[0m 漢x".as_bytes());
        let frame = engine.frame().unwrap();
        let runs: Vec<(u16, u16, &str)> =
            frame.lines[0].runs.iter().map(|run| (run.col, run.cells, run.text.as_str())).collect();
        assert_eq!(runs, [(0, 2, "ab"), (2, 2, "cd"), (5, 2, "漢"), (7, 1, "x")]);
        assert_eq!(frame.cursor.map(|cursor| (cursor.col, cursor.row)), Some((8, 0)));
    }

    #[test]
    fn a_later_frame_keeps_what_did_not_change() {
        let mut engine = engine();
        engine.write(b"one\r\ntwo");
        engine.frame().unwrap();
        engine.write(b"\x1b[1;1HONE");
        let frame = engine.frame().unwrap();
        assert_eq!((frame.lines[0].runs[0].text.as_str(), frame.lines[1].runs[0].text.as_str()), ("ONE", "two"));
    }
}
