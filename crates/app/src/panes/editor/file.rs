//! One open file: its text and its marks, kept in step with the disk.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use casterm_lang::Language;
use casterm_proto::Request;
use casterm_proto::debugger::DebuggerState;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{
    EditorState, GutterColumn, GutterDecoration, GutterDecorationCollection, InputEvent, LineDecorationCollection,
    RopeExt, TabSize,
};
use gpui_kit::*;

use super::EditorPane;
use super::intelligence::Intelligence;
use super::marks::{Change, DebugMarks, changes};
use crate::window::hub::{Hub, request};

pub struct OpenFile {
    pub path: PathBuf,
    pub content: Content,
    _watch: Task<()>,
    _typed: Option<Subscription>,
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
    /// The text on disk when it was last read or written.
    saved: String,
    pub dirty: bool,
    /// Whether the file changed on disk under unsaved text.
    pub conflict: bool,
    /// Whether a Markdown file shows as a document.
    pub preview: bool,
    pub problems: (usize, usize),
    debug: LineDecorationCollection,
    changes: GutterDecorationCollection,
    _changes: Task<()>,
}

/// Larger files are not for reading.
const LARGEST: u64 = 24 << 20;

const DISK_SETTLES: Duration = Duration::from_millis(60);

impl OpenFile {
    pub fn open(path: &Path, window: &mut Window, cx: &mut Context<EditorPane>) -> Self {
        let content = match read(path) {
            _ if is_picture(path) => Content::Picture,
            Ok(text) => Content::Text(Box::new(TextFile::new(path, text, window, cx))),
            Err(why) => Content::Unreadable(why.into()),
        };
        let mut file = Self { path: path.to_owned(), content, _watch: Self::watch(path, window, cx), _typed: None };
        let own = path.to_owned();
        file._typed = file.text().map(|text| {
            cx.subscribe(&text.editor, move |pane, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    pane.with_text(&own, cx, |text, cx| text.changed(cx));
                }
            })
        });
        file
    }

    fn watch(path: &Path, window: &Window, cx: &mut Context<EditorPane>) -> Task<()> {
        let (pane, window, own) = (cx.weak_entity(), window.window_handle(), path.to_owned());
        crate::watch::file(path, DISK_SETTLES, cx, move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.with_text(&own, cx, |text, cx| text.changed_on_disk(window, cx)))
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

fn is_picture(path: &Path) -> bool {
    let ending = path.extension().map(|ending| ending.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"].contains(&ending.as_str())
}

fn read(path: &Path) -> Result<String, String> {
    match std::fs::metadata(path) {
        Ok(data) if data.len() > LARGEST => return Err("This file is too large to edit.".into()),
        Ok(data) if data.is_dir() => return Err("This is a folder.".into()),
        // A new file starts empty and is made as it is saved.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if bytes.contains(&0) {
        return Err("This is no text file.".into());
    }
    Ok(String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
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

impl TextFile {
    fn new(path: &Path, text: String, window: &mut Window, cx: &mut App) -> Self {
        let intelligence = Intelligence { path: path.to_owned() };
        let language = Language::of(path).map_or("text", |(name, language)| language.highlight(name));
        let (shown, tabs) = (text.clone(), indentation(&text));
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .folding(true)
                .indent_guides(true)
                .auto_close(true)
                .smart_indent(true)
                .tab_size(tabs)
                .scroll_beyond_last_line(Some(8))
                .gutter_order([GutterColumn::Decorations, GutterColumn::FoldIcons])
                .default_value(shown);
            intelligence.install(&mut editor);
            editor
        });
        editor.update(cx, |editor, cx| editor.set_soft_wrap(language == "markdown", window, cx));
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
            dirty: false,
            conflict: false,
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

    /// The text is the file's again.
    fn settled(&mut self, saved: String, cx: &mut App) {
        self.saved = saved;
        (self.dirty, self.conflict) = (false, false);
        self.intelligence.tell(&self.rope(cx), true, cx);
        self.refresh_changes(cx);
    }

    /// Takes note that the user typed.
    pub fn changed(&mut self, cx: &mut App) {
        let text = self.rope(cx);
        self.dirty = text.len() != self.saved.len() || text != self.saved.as_str();
        self.intelligence.tell(&text, false, cx);
    }

    pub fn save(&mut self, cx: &mut App) -> std::io::Result<()> {
        let text = self.value(cx);
        if let Some(folder) = self.intelligence.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(&self.intelligence.path, &text)?;
        self.settled(text, cx);
        Ok(())
    }

    /// Follows a change on disk, unless it would take unsaved text away.
    fn changed_on_disk(&mut self, window: &mut Window, cx: &mut App) {
        let Ok(text) = read(&self.intelligence.path) else { return };
        if text == self.saved {
            return;
        }
        if self.dirty && text != self.value(cx) {
            self.conflict = true;
            return;
        }
        self.take_disk(window, cx);
    }

    pub fn take_disk(&mut self, window: &mut Window, cx: &mut App) {
        let Ok(text) = read(&self.intelligence.path) else { return };
        self.replace(&text, window, cx);
        self.settled(text, cx);
    }

    /// Puts another text in, changing only the lines that differ, so the view and the cursor stay where they are.
    pub fn replace(&self, new: &str, window: &mut Window, cx: &mut App) {
        let old = self.value(cx);
        let mut start = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
        while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
            start -= 1;
        }
        let rest = (old.len() - start).min(new.len() - start);
        let mut end = old.bytes().rev().zip(new.bytes().rev()).take(rest).take_while(|(a, b)| a == b).count();
        while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
            end -= 1;
        }
        if old == new {
            return;
        }
        let (range, text) = (start..old.len() - end, new[start..new.len() - end].to_owned());
        self.editor.update(cx, |editor, cx| super::edits::change(editor, vec![(range, text)], window, cx));
    }

    pub fn reveal(&self, line: u32, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |editor, cx| {
            let position = lsp_types::Position { line: line.saturating_sub(1), character: 0 };
            editor.set_cursor_position(position, window, cx);
        });
    }

    pub fn show_problems(&mut self, problems: &serde_json::Value, cx: &mut App) {
        let mut problems: Vec<lsp_types::Diagnostic> = serde_json::from_value(problems.clone()).unwrap_or_default();
        for lsp_types::Range { start, end } in problems.iter_mut().map(|problem| &mut problem.range) {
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
    fn refresh_changes(&mut self, cx: &mut App) {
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

    /// The row the cursor is on, from 1, and what is selected.
    pub fn place(&self, cx: &App) -> (u32, String) {
        let editor = self.editor.read(cx);
        (editor.cursor_position().line + 1, editor.selected_value().to_string())
    }

    pub fn toggle_breakpoint(&self, line: u32, cx: &mut App) {
        let path = self.intelligence.path.clone();
        request(Request::Breakpoint { path, line, condition: None, log: None }, cx);
    }
}
