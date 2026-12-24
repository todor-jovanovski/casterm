//! One open file: its text and its marks, kept in step with the disk.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use casterm_lang::Language;
use casterm_lang::text::{self, Form};
use casterm_proto::debugger::DebuggerState;
use casterm_proto::location::Selection;
use casterm_proto::request::Debugging;
use casterm_proto::{Location, Request, paths};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{
    EditorState, GutterColumn, GutterDecoration, GutterDecorationCollection, InputEvent, LineDecorationCollection,
    RopeExt, TabSize,
};
use gpui_kit::*;

use super::EditorPane;
use super::intelligence::Intelligence;
use super::marks::{Change, DebugMarks, changes};
use super::places;
use crate::window::hub::{Hub, request};

pub struct OpenFile {
    pub path: PathBuf,
    /// Where it is, as people read it.
    pub folder: SharedString,
    pub content: Content,
    /// Saves it once the user pauses.
    pub saving: Task<()>,
    _watch: Task<()>,
    _followed: Option<[Subscription; 2]>,
}

pub enum Content {
    Text(Box<TextFile>),
    Picture,
    /// Why it cannot be shown.
    Unreadable(SharedString),
}

pub struct TextFile {
    pub editor: Entity<EditorState>,
    pub intelligence: Intelligence,
    /// The text on disk when it was last read or written, and its form there.
    saved: String,
    form: Form,
    pub dirty: bool,
    /// Whether the file is on disk, as a new one is not until it is saved.
    on_disk: bool,
    pub trouble: Option<Trouble>,
    /// Whether a Markdown file shows as a document.
    pub preview: bool,
    pub problems: (usize, usize),
    debug: LineDecorationCollection,
    changes: GutterDecorationCollection,
    _changes: Task<()>,
}

/// A file as one editor leaves it to the next.
pub struct Left {
    path: PathBuf,
    /// The row the cursor is on, from 1.
    line: u32,
    preview: bool,
    unsaved: Option<Unsaved>,
}

/// Text that is not in its file yet, with what the file held before it.
struct Unsaved {
    text: String,
    saved: String,
    on_disk: bool,
}

/// Why a file's text and the disk do not come together on their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Both changed the same lines.
    Conflict,
    /// The file was removed.
    Gone,
    /// It could not be written.
    Unwritten(String),
}

/// Larger files are not for reading.
const LARGEST: u64 = 24 << 20;

const DISK_SETTLES: Duration = Duration::from_millis(60);
/// How much of a selection agents are told.
const QUOTED: usize = 80;

impl OpenFile {
    pub fn open(path: &Path, window: &mut Window, cx: &mut Context<EditorPane>) -> Self {
        let content = match read(path) {
            _ if is_picture(path) => Content::Picture,
            Ok(read) => Content::Text(Box::new(TextFile::new(path, read, window, cx))),
            Err(why) => Content::Unreadable(why.into()),
        };
        let (saving, watch) = (Task::ready(()), Self::watch(path, window, cx));
        let folder = path.parent().map(place_of).unwrap_or_default().into();
        let mut file = Self { path: path.to_owned(), folder, content, saving, _watch: watch, _followed: None };
        let own = path.to_owned();
        file._followed = file.text().map(|text| {
            let typed = cx.subscribe_in(&text.editor, window, move |pane, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    pane.with_text(&own, cx, |text, cx| text.changed(cx));
                    pane.save_soon(&own, window, cx);
                }
            });
            [typed, cx.observe(&text.editor, |pane, _, cx| pane.tell_location(cx))]
        });
        file
    }

    pub fn leave(&self, cx: &App) -> Left {
        let text = self.text();
        let unsaved = text.filter(|text| text.dirty).map(|text| Unsaved {
            text: text.value(cx),
            saved: text.saved.clone(),
            on_disk: text.on_disk,
        });
        Left {
            path: self.path.clone(),
            line: text.map_or(1, |text| text.place(cx).0),
            preview: text.is_some_and(|text| text.preview),
            unsaved,
        }
    }

    /// Opens a file as another editor left it.
    pub fn take_over(left: Left, window: &mut Window, cx: &mut Context<EditorPane>) -> Self {
        let mut file = Self::open(&left.path, window, cx);
        let Some(text) = file.text_mut() else { return file };
        text.preview = left.preview;
        if let Some(unsaved) = left.unsaved {
            text.replace(&unsaved.text, window, cx);
            // As if it had been read here then, so that what the disk has since is told from what the user wrote.
            (text.saved, text.on_disk) = (unsaved.saved, unsaved.on_disk);
            text.changed(cx);
            text.follow_disk(window, cx);
        }
        text.reveal(left.line, window, cx);
        file
    }

    fn watch(path: &Path, window: &Window, cx: &mut Context<EditorPane>) -> Task<()> {
        let (pane, window, own) = (cx.weak_entity(), window.window_handle(), path.to_owned());
        crate::watch::file(path, DISK_SETTLES, cx, move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.with_text(&own, cx, |text, cx| text.follow_disk(window, cx)))
            });
        })
    }

    pub fn text(&self) -> Option<&TextFile> {
        match &self.content {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut TextFile> {
        match &mut self.content {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.text().is_some_and(|text| text.dirty)
    }

    pub fn is_markdown(&self) -> bool {
        self.path.extension().is_some_and(|ending| ending == "md" || ending == "markdown")
    }
}

/// The way to a folder from the project it is in, or else from the user's home.
fn place_of(folder: &Path) -> String {
    let above = casterm_git::checkout(folder).and_then(|root| root.parent().map(Path::to_owned));
    match above.and_then(|above| folder.strip_prefix(above).ok()) {
        Some(way) => way.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join(" / "),
        None => paths::short(folder),
    }
}

fn is_picture(path: &Path) -> bool {
    let ending = path.extension().map(|ending| ending.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"].contains(&ending.as_str())
}

/// A file's text, with its form on disk.
pub fn read(path: &Path) -> Result<(String, Form), String> {
    match std::fs::metadata(path) {
        Ok(data) if data.len() > LARGEST => return Err("This file is too large to edit.".into()),
        Ok(data) if data.is_dir() => return Err("This is a folder.".into()),
        // A new file starts empty and is made as it is saved.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    text::read(&bytes).ok_or_else(|| "This is no text file.".into())
}

/// The indentation a text uses: that of its first indented line.
fn indentation(text: &str) -> TabSize {
    let indented = text.lines().take(2000).find(|line| line.starts_with([' ', '\t']) && !line.trim().is_empty());
    match indented {
        Some(line) if line.starts_with('\t') => TabSize { tab_size: 4, hard_tabs: true },
        Some(line) => {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            TabSize { tab_size: if spaces == 2 { 2 } else { 4 }, hard_tabs: false }
        }
        None => TabSize { tab_size: 4, hard_tabs: false },
    }
}

/// The name of a file's language as the highlighter knows it.
pub fn highlight_of(path: &Path) -> &'static str {
    Language::of(path).map_or("text", |(name, language)| language.highlight(name))
}

/// Whether a file's long lines wrap, as those of prose do.
pub fn wraps(path: &Path) -> bool {
    highlight_of(path) == "markdown"
}

/// An editor for a file's text.
pub fn editor_for(path: &Path, text: &str, window: &mut Window, cx: &mut Context<EditorState>) -> EditorState {
    let mut editor = EditorState::new(window, cx)
        .language(highlight_of(path))
        .line_number(true)
        .folding(true)
        .indent_guides(true)
        .auto_close(true)
        .smart_indent(true)
        .tab_size(indentation(text))
        .scroll_beyond_last_line(Some(8))
        .gutter_order([GutterColumn::Decorations, GutterColumn::FoldIcons])
        .default_value(text.to_owned());
    editor.set_soft_wrap(wraps(path), window, cx);
    editor
}

impl TextFile {
    fn new(path: &Path, (text, form): (String, Form), window: &mut Window, cx: &mut App) -> Self {
        let intelligence = Intelligence { path: path.to_owned() };
        let editor = cx.new(|cx| {
            let mut editor = editor_for(path, &text, window, cx);
            intelligence.install(&mut editor);
            editor
        });
        let (debug, changes) = editor.update(cx, |editor, cx| {
            (
                editor.create_line_decorations_collection(Rc::new(DebugMarks::default()), cx),
                editor.create_gutter_decorations_collection(Vec::new(), cx),
            )
        });
        let mut file = Self {
            editor,
            intelligence,
            saved: text,
            form,
            dirty: false,
            on_disk: path.exists(),
            trouble: None,
            preview: false,
            problems: (0, 0),
            debug,
            changes,
            _changes: Task::ready(()),
        };
        file.intelligence.tell(&file.rope(cx), false, cx);
        file.refresh_changes(cx);
        file.show_debugger(&Hub::of(cx).read(cx).debugger.clone(), cx);
        file
    }

    pub fn rope(&self, cx: &App) -> ropey::Rope {
        self.editor.read(cx).text().clone()
    }

    pub fn value(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    /// Takes note of the text the file has on disk now.
    fn settled(&mut self, saved: String, cx: &mut App) {
        let text = self.rope(cx);
        self.dirty = text != saved.as_str();
        (self.saved, self.on_disk, self.trouble) = (saved, true, None);
        self.intelligence.tell(&text, !self.dirty, cx);
        self.refresh_changes(cx);
    }

    /// Takes note that the user typed.
    pub fn changed(&mut self, cx: &mut App) {
        let text = self.rope(cx);
        self.dirty = text.len() != self.saved.len() || text != self.saved.as_str();
        self.intelligence.tell(&text, false, cx);
    }

    /// Writes the text to the file, whatever the file holds.
    pub fn save(&mut self, cx: &mut App) {
        let text = self.value(cx);
        let write = |bytes| {
            if let Some(folder) = self.intelligence.path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&self.intelligence.path, bytes)
        };
        match self.form.write(&text).and_then(|bytes| write(bytes).map_err(|error| error.to_string())) {
            Ok(()) => self.settled(text, cx),
            Err(why) => self.trouble = Some(Trouble::Unwritten(why)),
        }
    }

    /// Whether the user is in the middle of putting a character together, which nothing should disturb.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.editor.read(cx).is_composing()
    }

    /// Takes in what changed on disk, together with text that is not saved yet, unless both changed the same lines.
    pub fn follow_disk(&mut self, window: &mut Window, cx: &mut App) {
        if !self.intelligence.path.exists() {
            // The text stays, since what replaces a file may remove it first.
            self.trouble = self.on_disk.then_some(Trouble::Gone);
            return;
        }
        let Ok((text, form)) = read(&self.intelligence.path) else { return };
        if text == self.saved {
            self.form = form;
            self.trouble.take_if(|trouble| *trouble == Trouble::Gone);
            return;
        }
        if self.is_composing(cx) {
            return;
        }
        let own = if self.dirty { text::merge(&self.saved, &self.value(cx), &text) } else { Some(text.clone()) };
        match own {
            Some(own) => {
                self.form = form;
                self.replace(&own, window, cx);
                self.settled(text, cx);
            }
            None => self.trouble = Some(Trouble::Conflict),
        }
    }

    pub fn take_disk(&mut self, window: &mut Window, cx: &mut App) {
        let Ok((text, form)) = read(&self.intelligence.path) else { return };
        self.form = form;
        self.replace(&text, window, cx);
        self.settled(text, cx);
    }

    /// Puts another text in, changing only what differs.
    pub fn replace(&self, new: &str, window: &mut Window, cx: &mut App) {
        let changes = text::changes(&self.value(cx), &self.form.lines(new.to_owned()));
        self.editor.update(cx, |editor, cx| super::edits::change(editor, changes, window, cx));
    }

    pub fn reveal(&self, line: u32, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |editor, cx| {
            let position = lsp_types::Position { line: line.saturating_sub(1), character: 0 };
            editor.set_cursor_position(position, window, cx);
        });
    }

    pub fn show_problems(&mut self, problems: &serde_json::Value, cx: &mut App) {
        let mut problems: Vec<lsp_types::Diagnostic> = serde_json::from_value(problems.clone()).unwrap_or_default();
        let text = self.rope(cx);
        for range in problems.iter_mut().map(|problem| &mut problem.range) {
            *range = places::for_editor(&text, *range);
            let lsp_types::Range { start, end } = range;
            // Something that is missing has no characters to mark, but one beside it.
            if start == end {
                start.character = start.character.saturating_sub(1);
                end.character = end.character.max(1);
            }
        }
        // The editor finds them by where they are, and servers give them in any order.
        problems.sort_by_key(|problem| (problem.range.start, problem.range.end));
        let count = |severity| problems.iter().filter(|it| it.severity == Some(severity)).count();
        self.problems = (count(lsp_types::DiagnosticSeverity::ERROR), count(lsp_types::DiagnosticSeverity::WARNING));
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            // One that is settled does not stay over the text.
            let popover = editor.diagnostic_popover();
            if popover.is_some_and(|shown| !problems.iter().any(|problem| problem.message == *shown.message)) {
                editor.clear_diagnostic_popover(cx);
            }
            if let Some(shown) = editor.diagnostics_mut() {
                shown.reset(&text);
                shown.extend(problems);
            }
            cx.notify();
        });
    }

    pub fn show_debugger(&self, state: &DebuggerState, cx: &mut App) {
        self.debug.set_provider(Rc::new(DebugMarks::of(&self.intelligence.path, state)), cx);
    }

    /// Marks what changed since the last commit.
    pub fn refresh_changes(&mut self, cx: &mut App) {
        let path = self.intelligence.path.clone();
        let found = cx.background_spawn(async move { changes(&path) });
        let (editor, marks) = (self.editor.downgrade(), self.changes.clone());
        self._changes = cx.spawn(async move |cx| {
            let found = found.await;
            cx.update(|cx| {
                let Some(editor) = editor.upgrade() else { return };
                let text = editor.read(cx).text().clone();
                let rows = text.len_lines(ropey::LineType::LF_CR);
                let at = |row: usize| text.line_start_offset(row.min(rows.saturating_sub(1)));
                let theme = cx.theme();
                let marked = found
                    .into_iter()
                    .map(|(rows, change)| {
                        let color = match change {
                            Change::Added => theme.success,
                            Change::Modified => theme.info,
                            Change::Removed => theme.danger,
                        };
                        GutterDecoration::new(at(rows.start)..at(rows.end)).with_color(color)
                    })
                    .collect();
                marks.set(marked, cx);
            });
        });
    }

    /// Where the user is in it, for agents.
    pub fn location(&self, cx: &App) -> Location {
        let editor = self.editor.read(cx);
        let (text, selected, cursor) = (editor.text(), editor.selected_range(), editor.cursor_position());
        let row = |offset| text.offset_to_position(offset).line + 1;
        let selection = (!selected.is_empty()).then(|| {
            let (from, to) = (row(selected.start), row(selected.end));
            // A selection that ends where a line starts has nothing of that line.
            let to = if to > from && text.line_start_offset(to as usize - 1) == selected.end { to - 1 } else { to };
            let within = (row(selected.end) == from).then(|| text.slice(selected.clone()));
            let text = within.map(|text| match text.chars().count() {
                ..=QUOTED => text.to_string(),
                _ => text.chars().take(QUOTED).chain(['…']).collect(),
            });
            Selection { from, to, text }
        });
        let word = selection.is_none().then(|| self.word_at_cursor(cx)).filter(|word| !word.is_empty());
        Location {
            path: self.intelligence.path.clone(),
            line: Some(cursor.line + 1),
            column: Some(cursor.character + 1),
            word,
            selection,
            errors: self.problems.0,
        }
    }

    /// The row the cursor is on, from 1, and what is selected.
    pub fn place(&self, cx: &App) -> (u32, String) {
        let editor = self.editor.read(cx);
        (editor.cursor_position().line + 1, editor.selected_value().to_string())
    }

    pub fn toggle_breakpoint(&self, line: u32, cx: &mut App) {
        let path = self.intelligence.path.clone();
        let state = Hub::of(cx).read(cx).debugger.clone();
        let is_there = state.breakpoints.iter().any(|it| it.path == path && it.line == line);
        let action = if is_there {
            Debugging::Clear { path, line }
        } else {
            Debugging::Break { path, line, condition: None, log: None }
        };
        request(Request::Debug { cwd: None, pane: None, action }, cx);
    }
}
