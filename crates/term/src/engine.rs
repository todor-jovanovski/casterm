//! The engine: a program's output in, a screen and effects out.

use std::time::{Duration, Instant};

use libghostty_vt::Terminal;
use libghostty_vt::color::{Palette, PaletteIndex, Rgb};
use libghostty_vt::fmt::{Extras, Format, Formatter};
use libghostty_vt::mode::Mode;
use libghostty_vt::point::{Coordinate, Point};
use libghostty_vt::search::Search;
use libghostty_vt::selection::gesture::{DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent};
use libghostty_vt::snapshot::Decoder;
use libghostty_vt::terminal::{CompressionMode, ScrollViewport};
use libghostty_vt::{key, mouse};

use crate::effects::{Collector, register};
use crate::frame::Drawing;
use crate::{Effect, Frame};

pub type Error = libghostty_vt::error::Error;
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    /// A cell's size in device pixels, which programs that draw images ask for.
    pub cell: (u32, u32),
}

/// The theme's colors, which programs can ask for and change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// The 16 ANSI colors.
    pub ansi: [Rgb; 16],
    pub dark: bool,
}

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
    started: Instant,
    held_since: Option<Instant>,
    pub(crate) size: Size,
}

/// How much of an unfinished escape sequence a snapshot keeps, so a client that attaches in the middle of one reads
/// the rest right. Long ones are images and pastes, which are drawn again anyway.
const CONTINUATION_BYTES: usize = 64 << 10;
const IMAGE_BYTES: u64 = 256 << 20;
/// A program that holds its screen back longer has forgotten to let it go.
const LONGEST_HOLD: Duration = Duration::from_millis(150);

impl Engine {
    pub fn new(size: Size, scrollback_lines: usize, colors: &Colors) -> Result<Self> {
        let mut terminal = Terminal::new(size.cols.max(1), size.rows.max(1))?;
        terminal.set_scrollback_max_bytes(Some(usize::MAX))?;
        terminal.set_scrollback_max_lines(Some(scrollback_lines))?;
        Self::with_terminal(terminal, size, colors)
    }

    /// An engine from another's [`snapshot`](Self::snapshot).
    pub fn restore(snapshot: &[u8], cell: (u32, u32), colors: &Colors) -> Result<Self> {
        let terminal = Decoder::new_buf(snapshot)?.decode()?;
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
            started: Instant::now(),
            held_since: None,
            size,
        };
        engine.terminal.resize(size.cols.max(1), size.rows.max(1), size.cell.0, size.cell.1)?;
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
        self.terminal.resize(size.cols, size.rows, size.cell.0, size.cell.1)
    }

    pub fn set_colors(&mut self, colors: &Colors) -> Result<()> {
        let mut palette = Palette::default();
        for (index, color) in colors.ansi.iter().enumerate() {
            palette.set(PaletteIndex(index as u8), *color);
        }
        self.terminal.set_default_color_palette(Some(palette))?;
        self.terminal.set_default_fg_color(Some(colors.foreground))?;
        self.terminal.set_default_bg_color(Some(colors.background))?;
        self.terminal.set_default_cursor_color(Some(colors.cursor))?;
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
        self.drawing.update(&self.terminal)
    }

    /// The whole terminal for another [`Engine`], scrollback, modes and images included.
    pub fn snapshot(&mut self) -> Result<Vec<u8>> {
        let mut snapshot = Vec::new();
        self.terminal.encode_snapshot(&mut snapshot)?;
        Ok(snapshot)
    }

    /// The terminal as escape codes that draw it in any other terminal.
    pub fn escape_codes(&self) -> Result<Vec<u8>> {
        self.format(Format::Vt, Extras::ALL, false)
    }

    /// The screen's text, or its last lines with the scrollback.
    pub fn text(&self, last: Option<usize>, ansi: bool) -> Result<String> {
        let format = if ansi { Format::Vt } else { Format::Plain };
        let text = String::from_utf8_lossy(&self.format(format, Extras::NONE, true)?).into_owned();
        let last = last.unwrap_or(self.size.rows.into());
        let lines: Vec<&str> = text.trim_end().lines().collect();
        Ok(lines[lines.len().saturating_sub(last)..].join("\n"))
    }

    fn format(&self, format: Format, extras: Extras, unwrap: bool) -> Result<Vec<u8>> {
        let mut formatter = Formatter::new(&self.terminal)?;
        formatter.set_format(format)?.set_extras(extras)?.set_unwrap(unwrap)?;
        let mut bytes = vec![0; formatter.format_len()?];
        let written = formatter.format_buf(&mut bytes)?;
        bytes.truncate(written);
        Ok(bytes)
    }

    /// Whether the program draws the whole screen, as editors and most agents do.
    pub fn full_screen(&self) -> bool {
        self.terminal.active_screen().is_ok_and(|screen| screen == libghostty_vt::screen::Screen::Alternate)
    }

    pub fn wants_mouse(&self) -> bool {
        self.terminal.is_mouse_tracking().unwrap_or(false)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.mode(Mode::BRACKETED_PASTE)
    }

    fn mode(&self, mode: Mode) -> bool {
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

    pub fn scroll_to_row(&mut self, row: usize) {
        let _ = self.terminal.scroll_viewport(ScrollViewport::Row(row));
    }

    /// Scrolls to an earlier (negative) or later prompt, where the shell marks its prompts.
    pub fn scroll_to_prompt(&mut self, prompts: isize) {
        let _ = self.terminal.scroll_viewport(ScrollViewport::DeltaPrompt(prompts));
    }

    /// The view's first row, its height and the rows there are.
    pub fn scroll_position(&self) -> (usize, usize, usize) {
        self.terminal
            .scrollbar()
            .map(|bar| (bar.offset as usize, bar.len as usize, bar.total as usize))
            .unwrap_or_default()
    }

    /// Squeezes the scrollback of a terminal that has been quiet; it opens again as it is read.
    pub fn compress(&mut self) {
        let _ = self.terminal.compress(CompressionMode::Full);
    }

    /// Clears the screen and its scrollback.
    pub fn clear(&mut self) -> Vec<Effect> {
        self.write(b"\x1b[H\x1b[2J\x1b[3J")
    }

    fn point(&self, x: f64, y: f64) -> Point {
        let (width, height) = (f64::from(self.size.cell.0.max(1)), f64::from(self.size.cell.1.max(1)));
        let col = (x / width).clamp(0.0, f64::from(self.size.cols.saturating_sub(1)));
        let row = (y / height).clamp(0.0, f64::from(self.size.rows.saturating_sub(1)));
        Point::Viewport(Coordinate { x: col as u16, y: row as u32 })
    }

    /// Starts a selection at a place in the grid, in device pixels; the engine counts double and triple clicks.
    pub fn select_start(&mut self, x: f64, y: f64) -> Result<()> {
        let grid = self.terminal.grid_ref(self.point(x, y))?;
        let selection = self
            .press
            .set_repeat_distance(f64::from(self.size.cell.0))?
            .set_time(self.started.elapsed())?
            .set_position(x, y)?
            .apply(&mut self.gesture, &self.terminal, grid)?;
        self.terminal.set_selection(selection)?;
        Ok(())
    }

    pub fn select_drag(&mut self, x: f64, y: f64, rectangle: bool) -> Result<()> {
        let grid = self.terminal.grid_ref(self.point(x, y))?;
        let geometry = Geometry {
            columns: self.size.cols.into(),
            cell_width: self.size.cell.0,
            padding_left: 0,
            screen_height: u32::from(self.size.rows) * self.size.cell.1,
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
        let mut formatter = Formatter::new(&self.terminal).ok()?;
        formatter.set_selection(Some(selection)).ok()?.set_unwrap(true).ok()?.set_trim(true).ok()?;
        let mut bytes = vec![0; formatter.format_len().ok()?];
        let written = formatter.format_buf(&mut bytes).ok()?;
        bytes.truncate(written);
        Some(String::from_utf8_lossy(&bytes).into_owned()).filter(|text| !text.is_empty())
    }

    /// Selects the next match, going up from the newest; returns its place among all matches.
    pub fn find(&mut self, needle: &str, older: bool) -> Result<Option<(usize, usize)>> {
        if self.search.is_none() {
            self.search = Some(Search::new(&self.terminal)?);
        }
        let Some(search) = self.search.as_mut() else { return Ok(None) };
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
    use super::*;
    use crate::StatusState;

    pub fn colors() -> Colors {
        let grey = Rgb { r: 200, g: 200, b: 200 };
        Colors { foreground: grey, background: Rgb::default(), cursor: grey, ansi: [grey; 16], dark: true }
    }

    pub fn engine() -> Engine {
        Engine::new(Size { cols: 20, rows: 4, cell: (10, 20) }, 1000, &colors()).unwrap()
    }

    #[test]
    fn a_snapshot_carries_the_screen_the_scrollback_and_an_unfinished_sequence() {
        let mut engine = engine();
        for line in 0..10 {
            engine.write(format!("line {line}\r\n").as_bytes());
        }
        engine.write(b"\x1b[31");
        let mut copy = Engine::restore(&engine.snapshot().unwrap(), (10, 20), &colors()).unwrap();
        copy.write(b"mred");
        assert_eq!(copy.text(Some(3), false).unwrap(), "line 8\nline 9\nred");
        assert_eq!(copy.text(Some(100), false).unwrap().lines().count(), 11);
    }

    #[test]
    fn programs_get_answers_and_say_what_they_do() {
        let mut engine = engine();
        assert!(matches!(engine.write(b"\x1b[6n").as_slice(), [Effect::Reply(reply)] if reply == b"\x1b[1;1R"));
        let effects = engine.write(b"\x1b]2;hello\x07\x1b]7501;state=blocked:kind=question:msg=T2s/\x07");
        assert_eq!(effects[0], Effect::Title("hello".into()));
        let Effect::Status(Some(status)) = &effects[1] else { panic!("a status: {effects:?}") };
        assert_eq!((status.state, status.message.as_str()), (StatusState::Blocked, "Ok?"));
    }

    #[test]
    fn a_drag_selects_text_and_find_selects_matches() {
        let mut engine = engine();
        engine.write(b"hello world\r\nhello again");
        engine.select_start(1.0, 5.0).unwrap();
        engine.select_drag(49.0, 5.0, false).unwrap();
        engine.select_end(49.0, 5.0).unwrap();
        assert_eq!(engine.selected_text().as_deref(), Some("hello"));
        assert_eq!(engine.find("hello", true).unwrap(), Some((1, 2)));
        assert_eq!(engine.find("hello", true).unwrap(), Some((2, 2)));
    }
}
