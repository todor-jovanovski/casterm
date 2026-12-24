//! Lines of code as they are drawn without an editor: those an edit takes away, and a file that is seen from above.

use std::ops::Range;

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::{Rope, RopeExt};
use gpui_kit::*;

/// A line as it is drawn, with the style of each of its parts.
pub struct Line {
    text: SharedString,
    parts: Vec<(usize, HighlightStyle)>,
}

impl Line {
    pub fn shape(
        &self,
        style: &TextStyle,
        size: Pixels,
        width: Option<Pixels>,
        window: &Window,
    ) -> Option<WrappedLine> {
        let runs: Vec<TextRun> =
            self.parts.iter().map(|(length, part)| style.clone().highlight(*part).to_run(*length)).collect();
        window.text_system().shape_text(self.text.clone(), size, &runs, width, None).ok()?.into_iter().next()
    }
}

/// Some lines of a text with their colors, and with spaces for tabs.
pub fn styled(highlighter: &SyntaxHighlighter, rows: &Range<usize>, cx: &App) -> Vec<Line> {
    const TAB: usize = 4;
    let text = highlighter.text();
    let whole = text.line_start_offset(rows.start)..text.line_end_offset(rows.end.saturating_sub(1));
    let styles = highlighter.styles(&whole, &*cx.theme().highlight_theme);
    let line = |row| {
        let (mut at, mut shown, mut parts) = (text.line_start_offset(row), String::new(), Vec::new());
        for c in text.slice_line(row).chars() {
            let style = styles.iter().find(|(range, _)| range.contains(&at)).map(|(_, style)| *style);
            let style: HighlightStyle = style.unwrap_or_default();
            let before = shown.len();
            match c {
                '\t' => shown.extend(std::iter::repeat_n(' ', TAB - shown.chars().count() % TAB)),
                c => shown.push(c),
            }
            match parts.last_mut() {
                Some((length, last)) if *last == style => *length += shown.len() - before,
                _ => parts.push((shown.len() - before, style)),
            }
            at += c.len_utf8();
        }
        Line { text: shown.into(), parts }
    };
    rows.clone().map(line).collect()
}

/// The lines of an editor that were in view, to be drawn at any size.
pub struct Picture {
    lines: Vec<Line>,
    /// Where they begin in the editor, behind the line numbers.
    at: Point<Pixels>,
    line_height: Pixels,
    font_size: Pixels,
    font: SharedString,
}

/// More rows than a window has.
const ROWS: usize = 90;
/// What takes longer than a moment to color has no colors from above.
const LARGEST: usize = 512 << 10;

impl Picture {
    /// Takes the lines of a text from a row on, in the language the highlighter knows it by.
    pub fn of(text: &Rope, language: &str, first: usize, cx: &App) -> Vec<Line> {
        let mut highlighter = SyntaxHighlighter::new(if text.len() > LARGEST { "text" } else { language });
        highlighter.update(None, text, None);
        let rows = text.lines_len();
        styled(&highlighter, &(first.min(rows)..(first + ROWS).min(rows)), cx)
    }

    pub fn new(
        lines: Vec<Line>,
        at: Point<Pixels>,
        line_height: Pixels,
        font_size: Pixels,
        font: SharedString,
    ) -> Self {
        Self { lines, at, line_height, font_size, font }
    }

    /// Paints it at a scale into the bounds there are.
    pub fn paint(&self, bounds: Bounds<Pixels>, scale: f32, letters: f32, window: &mut Window, cx: &mut App) {
        let (height, size) = (self.line_height * scale, self.font_size * letters);
        let style =
            TextStyle { color: window.text_style().color, font_family: self.font.clone(), ..TextStyle::default() };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (row, line) in self.lines.iter().enumerate() {
                let at = bounds.origin + self.at * scale + point(px(0.0), height * row as f32);
                if at.y > bounds.bottom() {
                    break;
                }
                if let Some(line) = line.shape(&style, size, None, window) {
                    let _ = line.paint(at, height, TextAlign::Left, None, window, cx);
                }
            }
        });
    }
}
