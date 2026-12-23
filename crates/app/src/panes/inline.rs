//! A text to edit beside what it was before: the lines that are new are tinted, and those that are gone stand between
//! the others, where they were.

use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::{
    Editor, EditorState, LineDecoration, LineDecorationCollection, LineDecorationProvider, Rope, RopeExt, Spacer,
    SpacerProvider,
};
use gpui_kit::*;
use similar::{Algorithm, DiffOp, capture_diff_slices};

use super::editor::{editor_for, highlight_of, wraps};

pub struct Inline {
    pub editor: Entity<EditorState>,
    /// The file both texts are of, which says what language they are in.
    path: PathBuf,
    before: String,
    marks: Rc<Marks>,
    tints: LineDecorationCollection,
    /// The change to bring into sight, once it is known where it is drawn.
    wanted: Rc<Cell<Option<usize>>>,
}

/// What differs, for the editor to make room for and for the lines that are gone to be drawn there.
#[derive(Default)]
struct Marks {
    changes: Vec<Change>,
    /// How many rows the text has.
    rows: usize,
    /// Whether long lines wrap, and the width the lines that are gone were last wrapped in.
    wraps: bool,
    width: Cell<Pixels>,
}

struct Change {
    /// The rows it takes in the text before, and in the text now.
    old: Range<usize>,
    new: Range<usize>,
    gone: Rc<Vec<Line>>,
    /// How many rows the lines that are gone take, some of which may wrap.
    height: Cell<usize>,
}

/// A line that is gone, as it is drawn, with the style of each of its parts.
struct Line {
    text: SharedString,
    parts: Vec<(usize, HighlightStyle)>,
}

/// How strong the tint of changed lines is, as in the kit's diffs.
const TINT: f32 = 0.12;

impl Inline {
    pub fn new(path: &Path, before: String, now: &str, window: &mut Window, cx: &mut App) -> Self {
        let editor = cx.new(|cx| editor_for(path, now, window, cx));
        let tints =
            editor.update(cx, |editor, cx| editor.create_line_decorations_collection(Rc::new(Marks::default()), cx));
        let mut inline = Self {
            editor,
            path: path.to_owned(),
            before: String::new(),
            marks: Rc::default(),
            tints,
            wanted: Rc::default(),
        };
        inline.compare_with(before, cx);
        inline
    }

    /// Shows the text beside another one.
    pub fn compare_with(&mut self, before: String, cx: &mut App) {
        self.before = before;
        self.marks = Rc::new(Marks { wraps: wraps(&self.path), ..Marks::default() });
        self.changed(cx);
    }

    /// Takes note that the text changed.
    pub fn changed(&mut self, cx: &mut App) {
        let now = self.editor.read(cx).text().to_string();
        let marks = Rc::new(Marks::between(&self.path, &self.before, &now, &self.marks, cx));
        self.marks = marks.clone();
        self.tints.set_provider(marks.clone(), cx);
        self.editor.update(cx, |editor, cx| editor.set_spacer_provider(Some(marks), cx));
    }

    /// How many lines are new, and how many are gone.
    pub fn counts(&self) -> (usize, usize) {
        self.marks.changes.iter().fold((0, 0), |(new, old), it| (new + it.new.len(), old + it.old.len()))
    }

    /// Goes to the next change from the cursor, or to the one before, around the ends.
    pub fn go(&self, next: bool, window: &mut Window, cx: &mut App) {
        let row = self.editor.read(cx).cursor_position().line as usize;
        let starts: Vec<usize> = (0..self.marks.changes.len()).map(|change| self.marks.row_of(change)).collect();
        let found = if next {
            starts.iter().position(|start| *start > row).unwrap_or(0)
        } else {
            starts.iter().rposition(|start| *start < row).unwrap_or(starts.len().saturating_sub(1))
        };
        self.show(found, window, cx);
    }

    /// Puts the cursor at a change and brings all of it into sight.
    pub fn show(&self, change: usize, window: &mut Window, cx: &mut App) {
        if change < self.marks.changes.len() {
            let position = lsp_types::Position { line: self.marks.row_of(change) as u32, character: 0 };
            self.editor.update(cx, |editor, cx| editor.set_cursor_position(position, window, cx));
            self.wanted.set(Some(change));
        }
    }

    pub fn render(&self, font: SharedString, size: Pixels) -> impl IntoElement + use<> {
        let style = TextStyle { font_family: font.clone(), font_size: size.into(), ..TextStyle::default() };
        let (measured, drawn) = (self.editor.clone(), self.editor.clone());
        let (measuring, drawing, wanted) = (self.marks.clone(), self.marks.clone(), self.wanted.clone());
        let wrapped = style.clone();
        div()
            .relative()
            .size_full()
            .child(
                Editor::new(&self.editor).h_full().appearance(false).bordered(false).font_family(font).text_size(size),
            )
            // After the editor, whose rows are in their places by then.
            .child(
                canvas(
                    move |_, window, cx| {
                        if !measuring.measure(&measured, &wrapped, size, window, cx)
                            && let Some(change) = wanted.take()
                        {
                            measuring.scroll_to(change, &measured, cx);
                        }
                    },
                    move |_, (), window, cx| drawing.draw(&drawn, &style, size, window, cx),
                )
                .absolute()
                .size_full(),
            )
    }
}

impl Marks {
    fn between(path: &Path, before: &str, now: &str, known: &Self, cx: &App) -> Self {
        // A file that is not there yet has no line, where an empty text has one.
        let old: Vec<&str> = if before.is_empty() { Vec::new() } else { before.split('\n').collect() };
        let new: Vec<&str> = now.split('\n').collect();
        let mut spans: Vec<(Range<usize>, Range<usize>)> = Vec::new();
        for run in capture_diff_slices(Algorithm::Patience, &old, &new) {
            if matches!(run, DiffOp::Equal { .. }) {
                continue;
            }
            let (old, new) = (run.old_range(), run.new_range());
            match spans.last_mut() {
                Some(last) if last.0.end == old.start && last.1.end == new.start => {
                    (last.0.end, last.1.end) = (old.end, new.end);
                }
                _ => spans.push((old, new)),
            }
        }
        let (mut highlighter, mut width) = (None, known.width.get());
        let mut gone = |rows: &Range<usize>| {
            if let Some(known) = known.changes.iter().find(|change| change.old == *rows) {
                return (known.gone.clone(), known.height.clone());
            }
            width = px(0.0);
            let highlighter = highlighter.get_or_insert_with(|| {
                let (mut highlighter, text) = (SyntaxHighlighter::new(highlight_of(path)), Rope::from(before));
                highlighter.update(None, &text, None);
                highlighter
            });
            (Rc::new(styled(highlighter, rows, cx)), Cell::new(rows.len()))
        };
        let changes = spans.into_iter().map(|(old, new)| {
            let (gone, height) = gone(&old);
            Change { old, new, gone, height }
        });
        let changes = changes.collect();
        Self { changes, rows: new.len(), wraps: known.wraps, width: Cell::new(width) }
    }

    /// The width lines wrap in, if they do.
    fn wrap_width(&self, editor: &EditorState) -> Option<Pixels> {
        // What the editor keeps free at its right.
        const MARGIN: Pixels = px(10.0);
        let width = editor.input_bounds().size.width - editor.text_origin_offset()? - MARGIN;
        self.wraps.then_some(width)
    }

    /// The row the cursor goes to for a change.
    fn row_of(&self, change: usize) -> usize {
        self.changes[change].new.start.min(self.rows - 1)
    }

    /// Finds how many rows the lines that are gone take in the width there is, and has the editor make room for them.
    /// Says whether that moves anything.
    fn measure(
        &self,
        editor: &Entity<EditorState>,
        style: &TextStyle,
        size: Pixels,
        window: &Window,
        cx: &mut App,
    ) -> bool {
        let width = self.wrap_width(editor.read(cx));
        let Some(width) = width.filter(|width| *width != self.width.get()) else { return false };
        self.width.set(width);
        let mut moved = false;
        for change in &self.changes {
            let shaped = change.gone.iter().map(|line| line.shape(style, size, Some(width), window));
            let height = shaped.map(|line| line.map_or(1, |line| rows(&line))).sum();
            moved |= change.height.replace(height) != height;
        }
        if moved {
            editor.update(cx, |editor, cx| editor.refresh_spacers(cx));
        }
        moved
    }

    /// Scrolls a change into sight with the lines that are gone, which stand above the cursor, unless it is.
    fn scroll_to(&self, change: usize, editor: &Entity<EditorState>, cx: &mut App) {
        const ABOVE: usize = 2;
        let (Some(change), state) = (self.changes.get(change), editor.read(cx)) else { return };
        let Some(row_height) = state.line_height() else { return };
        let (rows, height) = (state.display_map(), change.height.get());
        let (start, end) = if change.new.start < self.rows {
            let last = change.new.end.max(change.new.start + 1) - 1;
            (
                rows.buffer_line_to_display_row(change.new.start).saturating_sub(height),
                rows.buffer_line_to_display_row(last) + 1,
            )
        } else {
            let last = rows.buffer_line_to_display_row(self.rows - 1);
            (last + 1, last + 1 + height)
        };
        let top = -state.scroll_offset().y;
        let shown = top..top + state.input_bounds().size.height;
        if row_height * start < shown.start || row_height * end > shown.end {
            let to = row_height * start.saturating_sub(ABOVE);
            editor.update(cx, |editor, cx| editor.set_scroll_y_f64(-f64::from(f32::from(to)), cx));
        }
    }

    fn draw(&self, editor: &Entity<EditorState>, style: &TextStyle, size: Pixels, window: &mut Window, cx: &mut App) {
        let state = editor.read(cx);
        let (Some(row_height), Some(start)) = (state.line_height(), state.text_origin_offset()) else { return };
        let (bounds, width) = (state.input_bounds(), self.wrap_width(state));
        let style = TextStyle { color: cx.theme().foreground, ..style.clone() };
        let left = bounds.left() + start;
        let clip = Bounds::from_corners(point(left, bounds.top()), bounds.bottom_right());
        let tops: Vec<(&Change, Pixels)> = self
            .changes
            .iter()
            .filter(|change| !change.gone.is_empty())
            .filter_map(|change| {
                let height = row_height * change.height.get();
                let row = change.new.start;
                // The row below may be out of sight while they are not.
                let above = || state.row_bounds(row.checked_sub(1)?).map(|row| row.bottom());
                Some((change, state.row_bounds(row).map(|row| row.top() - height).or_else(above)?))
            })
            .collect();
        let left = left + state.scroll_offset().x;
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            for (change, top) in tops {
                let mut at = point(left, top);
                for line in change.gone.iter() {
                    let Some(shaped) = line.shape(&style, size, width, window) else { continue };
                    let height = row_height * rows(&shaped);
                    if at.y + height > clip.top() && at.y < clip.bottom() {
                        let _ = shaped.paint(at, row_height, TextAlign::Left, None, window, cx);
                    }
                    at.y += height;
                }
            }
        });
    }
}

fn rows(line: &WrappedLine) -> usize {
    line.wrap_boundaries().len() + 1
}

impl Line {
    fn shape(&self, style: &TextStyle, size: Pixels, width: Option<Pixels>, window: &Window) -> Option<WrappedLine> {
        let runs: Vec<TextRun> =
            self.parts.iter().map(|(length, part)| style.clone().highlight(*part).to_run(*length)).collect();
        window.text_system().shape_text(self.text.clone(), size, &runs, width, None).ok()?.into_iter().next()
    }
}

/// Some lines of a text with their colors, and with spaces for tabs.
fn styled(highlighter: &SyntaxHighlighter, rows: &Range<usize>, cx: &App) -> Vec<Line> {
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

impl SpacerProvider for Marks {
    fn spacers(&self, lines: Range<usize>, cx: &App) -> Vec<Spacer> {
        let tint = cx.theme().danger.opacity(TINT);
        let gone = self.changes.iter().filter(|change| !change.gone.is_empty());
        let spacers = gone.map(|change| match change.new.start {
            row if row < self.rows => Spacer::above(row, change.height.get()),
            row => Spacer::below(row - 1, change.height.get()),
        });
        spacers.filter(|spacer| lines.contains(&spacer.line())).map(|spacer| spacer.with_background(tint)).collect()
    }
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let tint = cx.theme().success.opacity(TINT);
        let new = self.changes.iter().flat_map(|change| change.new.clone()).filter(|row| rows.contains(row));
        new.map(|row| LineDecoration::new(row).with_background(tint)).collect()
    }
}
