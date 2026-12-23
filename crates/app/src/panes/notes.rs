//! The notes pane: a list of notes, and the chosen one in an editor that saves as it is typed in.

use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_paper::notes::{self, Note};
use casterm_proto::paths;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use super::editor::document;
use crate::ui::{Looks, icon_button, nothing};
use crate::window::commands::{EDITOR, TogglePreview};
use crate::window::hub::{ask_for_text, fail};
use crate::window::theme::ActiveTones;

pub struct NotesPane {
    folder: PathBuf,
    notes: Vec<Note>,
    open: Option<OpenNote>,
    preview: bool,
    focus: FocusHandle,
    _watch: Task<()>,
    _list: Task<()>,
    _subscriptions: [Subscription; 3],
}

struct OpenNote {
    path: PathBuf,
    editor: Entity<EditorState>,
    /// The text on disk as this pane last wrote or read it.
    saved: String,
    _typed: Subscription,
    _save: Task<()>,
}

const SETTLES: Duration = Duration::from_millis(150);
const SAVE_AFTER: Duration = Duration::from_millis(500);

impl NotesPane {
    pub fn new(folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Watched from the start, so it must be there.
        let _ = std::fs::create_dir_all(&folder);
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let watch = crate::watch::folder(&folder, SETTLES, cx, move |cx| {
            let _ = handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.refresh(window, cx)));
        });
        let focus = cx.focus_handle();
        let subscriptions = [
            cx.on_focus(&focus, window, |this, window, cx| {
                if let Some(open) = this.open.as_ref().filter(|_| !this.preview) {
                    open.editor.update(cx, |editor, cx| editor.focus(window, cx));
                }
            }),
            // What was typed last may still wait to be saved.
            cx.on_release(|this, cx| this.save(cx)),
            cx.on_app_quit(|this, cx| {
                this.save(cx);
                async {}
            }),
        ];
        let mut pane = Self {
            folder,
            notes: Vec::new(),
            open: None,
            preview: false,
            focus,
            _watch: watch,
            _list: Task::ready(()),
            _subscriptions: subscriptions,
        };
        pane.refresh(window, cx);
        pane
    }

    /// Follows the notes on disk, and the open one when someone else wrote it.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            let text = std::fs::read_to_string(&open.path).unwrap_or_default();
            // Nothing typed here is lost by showing it.
            if text != open.saved && *open.editor.read(cx).text() == open.saved.as_str() {
                open.saved.clone_from(&text);
                open.editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
            }
        }
        let folder = self.folder.clone();
        let list = cx.background_spawn(async move { notes::list(&folder) });
        self._list = cx.spawn_in(window, async move |this, cx| {
            let notes = list.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.notes = notes;
                if let Some(first) = this.notes.first().filter(|_| this.open.is_none()).map(|note| note.path.clone()) {
                    this.show(&first, window, cx);
                }
                cx.notify();
            });
        });
    }

    fn show(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let editor = cx
            .new(|cx| EditorState::new(window, cx).language("markdown").line_number(false).default_value(text.clone()));
        editor.update(cx, |editor, cx| editor.set_soft_wrap(true, window, cx));
        let typed = cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_soon(cx);
            }
        });
        self.open =
            Some(OpenNote { path: path.to_owned(), editor, saved: text, _typed: typed, _save: Task::ready(()) });
        cx.notify();
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        let save = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        });
        if let Some(open) = &mut self.open {
            open._save = save;
        }
    }

    fn save(&mut self, cx: &mut App) {
        let Some(open) = &mut self.open else { return };
        let text = open.editor.read(cx).text().to_string();
        if text == open.saved {
            return;
        }
        match paths::write(&open.path, &text) {
            Ok(()) => open.saved = text,
            Err(error) => fail(format!("The note is not saved: {error}"), cx),
        }
    }

    fn new_note(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity();
        ask_for_text("The note's name", "", cx, move |name, window, cx| {
            this.update(cx, |this, cx| {
                if name.is_empty() {
                    return;
                }
                match notes::create(&this.folder, &name) {
                    Ok(path) => this.show(&path, window, cx),
                    Err(error) => fail(format!("{error:#}"), cx),
                }
            });
        });
    }

    fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = !self.preview;
        cx.notify();
    }

    fn render_note(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let note = &self.notes[index];
        let active = self.open.as_ref().is_some_and(|open| open.path == note.path);
        let path = note.path.clone();
        v_flex()
            .id(index)
            .px_3()
            .py_2()
            .rounded(cx.theme().radius)
            .choice(active.then(|| cx.tones().raised), cx)
            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(note.title.clone()))
            .child(div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(note.excerpt.clone()))
            .on_click(cx.listener(move |this, _, window, cx| this.show(&path, window, cx)))
    }
}

impl Focusable for NotesPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NotesPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list: Vec<_> = (0..self.notes.len()).map(|index| self.render_note(index, cx)).collect();
        let text = match &self.open {
            None => nothing("No notes yet", cx).into_any_element(),
            Some(open) if self.preview => document(open.editor.read(cx).text().to_string()).into_any_element(),
            Some(open) => div()
                .size_full()
                .p_3()
                .child(Editor::new(&open.editor).h_full().appearance(false).bordered(false))
                .into_any_element(),
        };
        let icon = if self.preview { IconName::Pencil } else { IconName::BookOpen };
        h_flex()
            .size_full()
            .items_start()
            .key_context(EDITOR)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| this.toggle_preview(cx)))
            .child(
                v_flex()
                    .flex_none()
                    .w(px(220.0))
                    .h_full()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .p_2()
                            .justify_between()
                            .child(
                                Button::new("new-note")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::Plus))
                                    .label("New note")
                                    .on_click(cx.listener(|this, _, _, cx| this.new_note(cx))),
                            )
                            .child(
                                icon_button("preview", icon, "Document or text")
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
                            ),
                    )
                    .child(
                        v_flex().id("notes").flex_1().min_h_0().overflow_y_scroll().px_1().gap(px(2.0)).children(list),
                    ),
            )
            .child(div().flex_1().min_w_0().h_full().child(text))
    }
}
