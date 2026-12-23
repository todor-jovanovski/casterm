//! The notes pane: a list of notes, and the chosen one in an editor that saves as it is typed in.

use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_paper::notes::{self, Note};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::commands::TogglePreview;
use crate::window::theme::ActiveTones;

pub struct NotesPane {
    folder: PathBuf,
    notes: Vec<Note>,
    open: Option<OpenNote>,
    preview: bool,
    focus: FocusHandle,
    _watch: Task<()>,
}

struct OpenNote {
    path: PathBuf,
    editor: Entity<EditorState>,
    /// The text on disk as this pane last wrote or read it.
    saved: String,
    _typed: Subscription,
    _save: Task<()>,
}

const SAVE_AFTER: Duration = Duration::from_millis(500);

impl NotesPane {
    pub fn new(folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Watched from the start, so it must be there.
        let _ = std::fs::create_dir_all(&folder);
        let (this, handle) = (cx.entity().downgrade(), window.window_handle());
        let watch = crate::watch::watch(vec![folder.clone()], Duration::from_millis(150), cx, move |_, cx| {
            let _ = handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.refresh(window, cx)));
        });
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |this, window, cx| {
            if let Some(open) = this.open.as_ref().filter(|_| !this.preview) {
                open.editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
        })
        .detach();
        let mut pane = Self { folder, notes: Vec::new(), open: None, preview: false, focus, _watch: watch };
        pane.refresh(window, cx);
        pane
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notes = notes::list(&self.folder);
        match &mut self.open {
            Some(open) => {
                let text = std::fs::read_to_string(&open.path).unwrap_or_default();
                let typed = open.editor.read(cx).text().to_string();
                // Someone else wrote it, and nothing typed here is lost by showing that.
                if text != open.saved && typed == open.saved {
                    open.saved.clone_from(&text);
                    open.editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
                }
            }
            None => {
                if let Some(first) = self.notes.first().map(|note| note.path.clone()) {
                    self.show(&first, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn show(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let shown = text.clone();
        let editor =
            cx.new(|cx| EditorState::new(window, cx).language("markdown").line_number(false).default_value(shown));
        editor.update(cx, |editor, cx| editor.set_soft_wrap(true, window, cx));
        let typed = cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, _, cx| {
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
            let _ = this.update(cx, |this, cx| {
                let Some(open) = &mut this.open else { return };
                let text = open.editor.read(cx).text().to_string();
                if text != open.saved && std::fs::write(&open.path, &text).is_ok() {
                    open.saved = text;
                }
            });
        });
        if let Some(open) = &mut self.open {
            open._save = save;
        }
    }

    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        crate::window::ask_for_text("The note's name".into(), String::new(), window, cx, move |name, window, cx| {
            this.update(cx, |this, cx| {
                if let Some(path) =
                    Some(name).filter(|name| !name.is_empty()).and_then(|name| notes::create(&this.folder, &name).ok())
                {
                    this.refresh(window, cx);
                    this.show(&path, window, cx);
                }
            });
        });
    }

    fn render_note(&self, index: usize, note: &Note, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active = self.open.as_ref().is_some_and(|open| open.path == note.path);
        let path = note.path.clone();
        v_flex()
            .id(("note", index))
            .px_3()
            .py_2()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .when(active, |it| it.bg(cx.tones().raised))
            .hover(|it| it.bg(cx.tones().raised.opacity(0.6)))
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
        let list: Vec<_> = (0..self.notes.len()).map(|index| self.render_note(index, &self.notes[index], cx)).collect();
        let text = self.open.as_ref().map(|open| {
            if self.preview {
                let text = open.editor.read(cx).text().to_string();
                let document = TextView::markdown("note", text).selectable(true);
                return div()
                    .id("document")
                    .size_full()
                    .overflow_y_scroll()
                    .px_8()
                    .py_5()
                    .child(document)
                    .into_any_element();
            }
            div()
                .size_full()
                .p_3()
                .child(Editor::new(&open.editor).h_full().appearance(false).bordered(false))
                .into_any_element()
        });
        let icon = if self.preview { IconName::Pencil } else { IconName::BookOpen };
        h_flex()
            .size_full()
            .items_start()
            .key_context("CodeEditor")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| {
                this.preview = !this.preview;
                cx.notify();
            }))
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
                                    .on_click(cx.listener(|this, _, window, cx| this.new_note(window, cx))),
                            )
                            .child(
                                Button::new("preview")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(icon))
                                    .tooltip("Document or text")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.preview = !this.preview;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        v_flex().id("notes").flex_1().min_h_0().overflow_y_scroll().px_1().gap(px(2.0)).children(list),
                    ),
            )
            .child(div().flex_1().min_w_0().h_full().children(text))
            .when(self.open.is_none(), |pane| {
                pane.child(div().p_6().text_color(cx.tones().faint).child("No notes yet"))
            })
    }
}
