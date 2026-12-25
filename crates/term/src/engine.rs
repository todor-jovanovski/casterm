//! The engine: a program's output in, a screen and effects out.

use std::sync::Once;
use std::time::{Duration, Instant};

use casterm_proto::terminal::{Colors, Size};
use libghostty_vt::Terminal;
use libghostty_vt::color::{Palette, PaletteIndex, Rgb};
use libghostty_vt::fmt::{Extras, Format, Formatter};
use libghostty_vt::mode::Mode;
use libghostty_vt::point::{Coordinate, Point};
use libghostty_vt::screen::Screen;
use libghostty_vt::search::Search;
use libghostty_vt::selection::Selection;
use libghostty_vt::selection::gesture::{Behavior, Behaviors, DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent};
use libghostty_vt::snapshot::Decoder;
use libghostty_vt::sys::{PNG_DECODER, RustPngDecoder};
use libghostty_vt::terminal::{CompressionMode, CompressionResult, ScrollViewport};
use libghostty_vt::{key, mouse};

use crate::effects::{Collector, register};
use crate::frame::Drawing;
use crate::{Effect, Frame};

pub type Error = libghostty_vt::error::Error;
pub type Result<T> = std::result::Result<T, Error>;

pub struct Engine {
    pub(crate) terminal: Terminal<'static>,
    pub(crate) drawing: Drawing,
    pub(crate) keys: key::Encoder<'static>,
    pub(crate) mouse: mouse::Encoder<'static>,
    gesture: Gesture<'static>,
    press: PressEvent<'static>,
    drag: DragEvent<'static>,
    release: ReleaseEvent<'static>,
    search: Option<Search<'static>>,
    held_since: Option<Instant>,
    pub(crate) size: Size,
}

/// How much of an unfinished escape sequence a snapshot keeps, so a client that attaches in the middle of one reads
/// the rest right. In the middle of a longer one, such as an image sent in one piece, there is no snapshot to have.
const CONTINUATION_BYTES: usize = 64 << 10;
const IMAGE_BYTES: u64 = 256 << 20;
/// A program that holds its screen back longer has forgotten to let it go.
const LONGEST_HOLD: Duration = Duration::from_millis(150);

/// Has the engine take PNGs, as which programs send their images, and which it leaves to whoever runs it. It listens to
/// that only before anything else.
fn take_pngs() {
    static ONCE: Once = Once::new();
    static DECODER: RustPngDecoder = RustPngDecoder::new();
    ONCE.call_once(|| {
        if let Err(error) = PNG_DECODER.install(&DECODER) {
            eprintln!("terminals show no PNGs: {error}");
        }
    });
}

impl Engine {
    /// What clears a screen and its scrollback, as a program would.
    pub const CLEAR: &'static [u8] = b"\x1b[H\x1b[2J\x1b[3J";

    pub fn new(size: Size, scrollback_lines: usize, colors: &Colors) -> Result<Self> {
        take_pngs();
        let mut terminal = Terminal::new(size.cols.max(1), size.rows.max(1))?;
        terminal.set_scrollback_max_bytes(Some(usize::MAX))?;
        terminal.set_scrollback_max_lines(Some(scrollback_lines))?;
        Self::with_terminal(terminal, size, colors)
    }

    /// An engine from another's [`snapshot`](Self::snapshot).
    pub fn restore(snapshot: &[u8], cell: (u16, u16), colors: &Colors) -> Result<Self> {
        take_pngs();
        let mut decoder = Decoder::new_buf(snapshot)?;
        // Of itself it has less room for images than one screenshot takes.
        let _ = decoder.set_kitty_image_storage_limit(IMAGE_BYTES);
        let terminal = decoder.decode()?;
        let size = Size { cols: terminal.cols()?, rows: terminal.rows()?, cell };
        Self::with_terminal(terminal, size, colors)
    }

    fn with_terminal(mut terminal: Terminal<'static>, size: Size, colors: &Colors) -> Result<Self> {
        terminal.set_continuation_max_bytes(CONTINUATION_BYTES)?;
        // Without this, an engine built without images refuses it, which is no reason to have no terminal.
        let _ = terminal.set_kitty_image_storage_limit(IMAGE_BYTES);
        register(&mut terminal, Collector { effects: Vec::new(), cell: size.cell, dark: colors.dark })?;
        let mut engine = Self {
            terminal,
            drawing: Drawing::new()?,
            keys: key::Encoder::new()?,
            mouse: mouse::Encoder::new()?,
            gesture: Gesture::new()?,
            press: PressEvent::new()?,
            drag: DragEvent::new()?,
            release: ReleaseEvent::new()?,
            search: None,
            held_since: None,
            size,
        };
        engine.terminal.resize(size.cols.max(1), size.rows.max(1), size.cell.0.into(), size.cell.1.into())?;
        engine.set_colors(colors)?;
        Ok(engine)
    }

    /// Reads a program's output and answers with what it asked for besides drawing.
    pub fn write(&mut self, output: &[u8]) -> Vec<Effect> {
        self.terminal.vt_write(output);
        self.terminal
            .effect_handler_mut::<Collector>()
            .map(|collector| std::mem::take(&mut collector.effects))
            .unwrap_or_default()
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        if size == self.size || size.cols == 0 || size.rows == 0 {
            return Ok(());
        }
        self.size = size;
        self.terminal.effect_handler_mut::<Collector>()?.cell = size.cell;
        self.terminal.resize(size.cols, size.rows, size.cell.0.into(), size.cell.1.into())
    }

    pub fn set_colors(&mut self, colors: &Colors) -> Result<()> {
        let rgb = |[r, g, b]: [u8; 3]| Rgb { r, g, b };
        let mut palette = Palette::default();
        for (index, color) in colors.ansi.into_iter().enumerate() {
            palette.set(PaletteIndex(index as u8), rgb(color));
        }
        self.terminal.set_default_color_palette(Some(palette))?;
        self.terminal.set_default_fg_color(Some(rgb(colors.foreground)))?;
        self.terminal.set_default_bg_color(Some(rgb(colors.background)))?;
        self.terminal.set_default_cursor_color(Some(rgb(colors.cursor)))?;
        self.terminal.effect_handler_mut::<Collector>()?.dark = colors.dark;
        self.drawing.invalidate();
        Ok(())
    }

    /// What to draw now, updated from what was drawn last. While a program holds its screen back to change it as one
    /// (mode 2026), that is what it was before.
    pub fn frame(&mut self) -> Result<&Frame> {
        if self.mode(Mode::SYNC_OUTPUT) && self.held_since.get_or_insert_with(Instant::now).elapsed() < LONGEST_HOLD {
            return Ok(self.drawing.frame());
        }
        self.held_since = None;
        self.drawing.update(&self.terminal, self.size.cell)
    }

    /// The whole terminal for another [`Engine`], scrollback, modes and images included.
    pub fn snapshot(&mut self) -> Result<Vec<u8>> {
        let mut snapshot = Vec::new();
        self.terminal.encode_snapshot(&mut snapshot)?;
        Ok(snapshot)
    }

    /// The terminal as escape codes that draw it in any other terminal.
    pub fn escape_codes(&self) -> Result<Vec<u8>> {
        let mut formatter = Formatter::new(&self.terminal)?;
        formatter.set_format(Format::Vt)?.set_extras(Extras::ALL)?;
        Ok(formatter.format_alloc(None)?.to_vec())
    }

    /// The last lines with text, as many as the screen has when `last` does not say.
    pub fn text(&self, last: Option<usize>, ansi: bool) -> Result<String> {
        let format = if ansi { Format::Vt } else { Format::Plain };
        let last = last.unwrap_or(self.size.rows.into());
        // Only as many rows as that takes, since a long scrollback is slow to read: a line may take several, and the
        // rows below the last one with text are none.
        let mut rows = 2 * last.max(self.size.rows.into());
        loop {
            let first = self.terminal.total_rows()?.saturating_sub(rows);
            let text = self.text_of(self.rows_from(first)?, format)?;
            let lines: Vec<&str> = text.trim_end().lines().collect();
            // The first line may be the end of one, so there must be one to spare.
            if first == 0 || lines.len() > last {
                return Ok(lines[lines.len().saturating_sub(last)..].join("\n"));
            }
            rows = rows.saturating_mul(4);
        }
    }

    fn rows_from(&self, first: usize) -> Result<Selection<'_>> {
        let last = self.terminal.total_rows()?.saturating_sub(1);
        let at = |x: u16, y: usize| self.terminal.grid_ref(Point::Screen(Coordinate { x, y: y as u32 }));
        Ok(Selection::new(&self.terminal, at(0, first)?, at(self.size.cols.saturating_sub(1), last)?, false))
    }

    /// What a selection holds, with the lines the terminal wrapped whole again.
    fn text_of(&self, selection: Selection<'_>, format: Format) -> Result<String> {
        let mut formatter = Formatter::new(&self.terminal)?;
        formatter.set_format(format)?.set_extras(Extras::NONE)?.set_unwrap(true)?.set_selection(Some(selection))?;
        Ok(String::from_utf8_lossy(&formatter.format_alloc(None)?).into_owned())
    }

    /// Whether the program draws the whole screen, as editors and most agents do.
    pub fn full_screen(&self) -> bool {
        self.terminal.active_screen().is_ok_and(|screen| screen == Screen::Alternate)
    }

    pub fn wants_mouse(&self) -> bool {
        self.terminal.is_mouse_tracking().unwrap_or(false)
    }

    pub(crate) fn mode(&self, mode: Mode) -> bool {
        self.terminal.mode(mode).unwrap_or(false)
    }

    /// Whether the program takes even plain characters as escape codes (the kitty keyboard protocol).
    pub fn reports_all_keys(&self) -> bool {
        self.has_key_flag(key::KittyKeyFlags::REPORT_ALL)
    }

    pub fn reports_releases(&self) -> bool {
        self.has_key_flag(key::KittyKeyFlags::REPORT_EVENTS)
    }

    fn has_key_flag(&self, flag: key::KittyKeyFlags) -> bool {
        self.terminal.kitty_keyboard_flags().is_ok_and(|flags| flags.contains(flag))
    }

    /// What a program that asked to know gets when its terminal gains or loses the user.
    pub fn encode_focus(&self, focused: bool) -> Option<Vec<u8>> {
        let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
        self.mode(Mode::FOCUS_EVENT).then(|| report.to_vec())
    }

    /// Scrolls the view, up when negative.
    pub fn scroll(&mut self, rows: isize) {
        let _ = self.terminal.scroll_viewport(ScrollViewport::Delta(rows));
    }

    pub fn scroll_to_bottom(&mut self) {
        let _ = self.terminal.scroll_viewport(ScrollViewport::Bottom);
    }

    /// Scrolls to an earlier (negative) or later prompt, where the shell marks its prompts.
    pub fn scroll_to_prompt(&mut self, prompts: isize) {
        let _ = self.terminal.scroll_viewport(ScrollViewport::DeltaPrompt(prompts));
    }

    /// Squeezes a part of the scrollback of a terminal that is quiet; it opens again as it is read. Says whether there is
    /// more to squeeze.
    pub fn compress(&mut self) -> bool {
        matches!(self.terminal.compress(CompressionMode::Incremental), Ok(CompressionResult::Pending))
    }

    fn point(&self, x: f64, y: f64) -> Point {
        let (width, height) = (f64::from(self.size.cell.0.max(1)), f64::from(self.size.cell.1.max(1)));
        let col = (x / width).clamp(0.0, f64::from(self.size.cols.saturating_sub(1)));
        let row = (y / height).clamp(0.0, f64::from(self.size.rows.saturating_sub(1)));
        Point::Viewport(Coordinate { x: col as u16, y: row as u32 })
    }

    /// Starts a selection at a place in the grid, in device pixels: of characters by a click, of words by a double click
    /// and of lines by a triple one. The system counts them, at the speed the user set.
    pub fn select_start(&mut self, x: f64, y: f64, clicks: usize) -> Result<()> {
        let of = match clicks {
            0 | 1 => Behavior::Cell,
            2 => Behavior::Word,
            _ => Behavior::Line,
        };
        let grid = self.terminal.grid_ref(self.point(x, y))?;
        let selection = self
            .press
            .set_behaviors(&Behaviors::new().with_single_click_behavior(of))?
            .set_position(x, y)?
            .apply(&mut self.gesture, &self.terminal, grid)?;
        self.terminal.set_selection(selection)?;
        Ok(())
    }

    pub fn select_drag(&mut self, x: f64, y: f64, rectangle: bool) -> Result<()> {
        let grid = self.terminal.grid_ref(self.point(x, y))?;
        let geometry = Geometry {
            columns: self.size.cols.into(),
            cell_width: self.size.cell.0.into(),
            padding_left: 0,
            screen_height: u32::from(self.size.rows) * u32::from(self.size.cell.1),
        };
        let selection = self.drag.set_rectangle(rectangle)?.set_position(x, y)?.apply(
            &mut self.gesture,
            &self.terminal,
            grid,
            geometry,
        )?;
        self.terminal.set_selection(selection)?;
        Ok(())
    }

    pub fn select_end(&mut self, x: f64, y: f64) -> Result<()> {
        let grid = self.terminal.grid_ref(self.point(x, y)).ok();
        self.release.apply(&mut self.gesture, &self.terminal, grid)
    }

    pub fn select_all(&mut self) {
        if let Ok(all) = self.terminal.select_all() {
            let _ = self.terminal.set_selection(all);
        }
    }

    pub fn clear_selection(&mut self) {
        let _ = self.terminal.set_selection(None);
    }

    pub fn selected_text(&self) -> Option<String> {
        let selection = self.terminal.selection().ok()??;
        self.text_of(selection, Format::Plain).ok().filter(|text| !text.is_empty())
    }

    /// Selects the next match, going up from the newest; returns its place among all matches.
    pub fn find(&mut self, needle: &str, older: bool) -> Result<Option<(usize, usize)>> {
        let search = match &mut self.search {
            Some(search) => search,
            none => none.insert(Search::new(&self.terminal)?),
        };
        search.set_needle(&mut self.terminal, needle)?;
        search.run(&self.terminal)?;
        let total = search.total_matches()?;
        let found = if older { search.select_next(&self.terminal)? } else { search.select_prev(&self.terminal)? };
        let Some(found) = found else { return Ok(None) };
        self.terminal.set_selection(Some(found.selection()?))?;
        Ok(Some((found.index()? + 1, total)))
    }

    pub fn end_find(&mut self) {
        self.search = None;
        self.clear_selection();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use casterm_proto::AgentState;

    use super::*;

    pub fn engine() -> Engine {
        Engine::new(Size { cols: 20, rows: 4, cell: (10, 20) }, 1000, &Colors::default()).unwrap()
    }

    #[test]
    fn a_snapshot_carries_the_screen_the_scrollback_and_an_unfinished_sequence() {
        let mut engine = engine();
        for line in 0..10 {
            engine.write(format!("line {line}\r\n").as_bytes());
        }
        engine.write(b"\x1b[31");
        let mut copy = Engine::restore(&engine.snapshot().unwrap(), (10, 20), &Colors::default()).unwrap();
        copy.write(b"mred");
        assert_eq!(copy.text(Some(3), false).unwrap(), "line 8\nline 9\nred");
        assert_eq!(copy.text(Some(100), false).unwrap().lines().count(), 11);
    }

    #[test]
    fn the_last_lines_are_whole_however_many_rows_they_take() {
        let mut engine = engine();
        for line in 0..30 {
            engine.write(format!("{line} {}\r\n", "long ".repeat(20)).as_bytes());
        }
        engine.write(b"\r\nend\r\n\r\n");
        let text = engine.text(Some(4), false).unwrap();
        let starts: Vec<&str> = text.lines().map(|line| line.split(' ').next().unwrap()).collect();
        assert_eq!(starts, ["28", "29", "", "end"]);
    }

    #[test]
    fn programs_get_answers_and_say_what_they_do() {
        let mut engine = engine();
        assert!(matches!(engine.write(b"\x1b[6n").as_slice(), [Effect::Reply(reply)] if reply == b"\x1b[1;1R"));
        let effects = engine.write(b"\x1b]2;hello\x07\x1b]7501;state=blocked:kind=question:msg=T2s/\x07");
        assert_eq!(effects[0], Effect::Title("hello".into()));
        let Effect::Status(Some(report)) = &effects[1] else { panic!("a report: {effects:?}") };
        assert_eq!((report.state, report.message.as_deref()), (AgentState::Blocked, Some("Ok?")));
    }

    #[test]
    fn a_drag_and_clicks_select_text_and_find_selects_matches() {
        let mut engine = engine();
        engine.write(b"hello world\r\nhello again");
        engine.select_start(1.0, 5.0, 1).unwrap();
        engine.select_drag(49.0, 5.0, false).unwrap();
        engine.select_end(49.0, 5.0).unwrap();
        assert_eq!(engine.selected_text().as_deref(), Some("hello"));
        for (clicks, selected) in [(1, None), (2, Some("world")), (3, Some("hello world"))] {
            engine.select_start(75.0, 5.0, clicks).unwrap();
            engine.select_end(75.0, 5.0).unwrap();
            assert_eq!(engine.selected_text().as_deref(), selected);
        }
        assert_eq!(engine.find("hello", true).unwrap(), Some((1, 2)));
        assert_eq!(engine.find("hello", true).unwrap(), Some((2, 2)));
    }
}
