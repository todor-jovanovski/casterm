//! The editor pane: files as tabs in it, with what their language servers, the debugger and git know about them.

mod edits;
mod file;
mod intelligence;
mod marks;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_proto::{Event, PaneContent, PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, GutterColumn, InputEvent, InputHitArea, RopeExt};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use lsp_types::{DocumentSymbol, DocumentSymbolResponse, Location, WorkspaceEdit};
use serde_json::json;

pub use self::edits::Offered;
use self::file::{Content, OpenFile, TextFile};
use self::intelligence::path_of;
use crate::window::commands::*;
use crate::window::config::Config;
use crate::window::hub::{Hub, HubEvent, Place};
use crate::window::text_scale::TextScale;
use crate::window::theme::ActiveTones;

pub struct EditorPane {
    pane: PaneId,
    hub: Entity<Hub>,
    files: Vec<OpenFile>,
    active: usize,
    focus: FocusHandle,
    /// Places to go back to, and where among them the user is.
    history: Vec<(PathBuf, u32)>,
    here: usize,
    watched: HashMap<PathBuf, (Task<()>, Option<Subscription>)>,
    _subscriptions: Vec<Subscription>,
}

const MOST_HISTORY: usize = 100;
const DISK_SETTLES: Duration = Duration::from_millis(60);

impl EditorPane {
    pub fn new(pane: PaneId, path: &Path, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe_in(&hub, window, Self::told),
            cx.on_focus(&focus, window, |this, window, cx| this.focus_text(window, cx)),
            cx.observe_global::<TextScale>(|_, cx| cx.notify()),
        ];
        let this = cx.entity().downgrade();
        let window_handle = window.window_handle();
        hub.update(cx, |hub, _| {
            hub.editors.push(std::rc::Rc::new(move |path, edits, cx| {
                let _ = window_handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.take_edits(path, edits, window, cx));
                });
            }));
        });
        let mut editor = Self {
            pane,
            hub,
            files: Vec::new(),
            active: 0,
            focus,
            history: Vec::new(),
            here: 0,
            watched: HashMap::new(),
            _subscriptions: subscriptions,
        };
        editor.show(path, window, cx);
        editor
    }

    /// Shows a file, opening it when it is not open yet.
    pub fn show(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match self.files.iter().position(|file| file.path == path) {
            Some(open) => self.active = open,
            None => {
                let file = OpenFile::open(path, &self.hub, window, cx);
                let typed = file.text().map(|text| {
                    let path = path.to_owned();
                    cx.subscribe_in(&text.editor, window, move |this, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.with_text(&path, cx, |text, cx| text.changed(cx));
                        }
                    })
                });
                self.watched.insert(path.to_owned(), (self.watch(path, window, cx), typed));
                self.files.insert((self.active + 1).min(self.files.len()), file);
                self.active = (self.active + 1).min(self.files.len() - 1);
            }
        }
        self.tell_shown(cx);
        if let Some((_, line)) = self.hub.update(cx, |hub, _| hub.reveal.take_if(|(wanted, _)| wanted == path)) {
            self.with_text(path, cx, |text, cx| text.reveal(line, window, cx));
            self.remember(cx);
        }
        if self.focus.contains_focused(window, cx) {
            self.focus_text(window, cx);
        }
        cx.notify();
    }

    fn watch(&self, path: &Path, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let (this, window, file) = (cx.entity().downgrade(), window.window_handle(), path.to_owned());
        crate::watch::watch(vec![path.to_owned()], DISK_SETTLES, cx, move |changed, cx| {
            if !changed.contains(&file) {
                return;
            }
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.with_text(&file, cx, |text, cx| text.changed_on_disk(window, cx));
                });
            });
        })
    }

    /// Tells the daemon which file the pane is on, for its title and for whoever opens the same file again.
    fn tell_shown(&self, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(self.active) else { return };
        let title = name(&file.path);
        let request =
            Request::Shows { pane: self.pane, content: PaneContent::Editor { path: file.path.clone() }, title };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
    }

    fn told(&mut self, _: &Entity<Hub>, event: &HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        let HubEvent::Daemon(event) = event else { return };
        match event {
            Event::Reveal { path, .. } if self.files.iter().any(|file| file.path == *path) => {
                self.remember(cx);
                self.show(path, window, cx);
            }
            Event::Diagnostics { path, diagnostics } => {
                self.with_text(path, cx, |text, cx| text.show_problems(diagnostics, cx));
            }
            Event::Debugger(state) => {
                for text in self.files.iter().filter_map(OpenFile::text) {
                    text.show_debugger(state, cx);
                }
            }
            _ => {}
        }
    }

    fn with_text(&mut self, path: &Path, cx: &mut Context<Self>, act: impl FnOnce(&mut TextFile, &mut App)) {
        if let Some(text) = self.files.iter_mut().find(|file| file.path == path).and_then(OpenFile::text_mut) {
            act(text, cx);
            cx.notify();
        }
    }

    fn text(&self) -> Option<&TextFile> {
        self.files.get(self.active)?.text()
    }

    fn focus_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.text().filter(|text| !text.preview) {
            text.editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    fn take_edits(&mut self, path: &Path, edits: &Offered, window: &mut Window, cx: &mut Context<Self>) {
        self.with_text(path, cx, |text, cx| {
            if let Some(taken) = edits.borrow_mut().take() {
                text.editor.update(cx, |editor, cx| {
                    let rope = editor.text().clone();
                    let ranges: Vec<_> = taken
                        .into_iter()
                        .map(|edit| {
                            let place = |position| rope.position_to_offset(position);
                            (place(&edit.range.start)..place(&edit.range.end), edit.new_text)
                        })
                        .collect();
                    edits::change(editor, ranges, window, cx);
                });
                text.changed(cx);
            }
        });
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.files.get(self.active).map(|file| file.path.clone()) else { return };
        let mut failed = None;
        self.with_text(&path, cx, |text, cx| failed = text.save(cx).err());
        if let Some(error) = failed {
            use gpui_kit::component::WindowExt;
            let words = format!("{} is not saved: {error}", name(&path));
            window.push_notification(
                (gpui_kit::component::notification::NotificationType::Error, SharedString::from(words)),
                cx,
            );
        }
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Unsaved text is only thrown away on purpose.
        if self.files.get(index).is_some_and(OpenFile::is_dirty) {
            self.active = index;
            let answer = window.prompt(
                PromptLevel::Warning,
                &format!("Save the changes to {}?", name(&self.files[index].path)),
                None,
                &["Save", "Throw away", "Cancel"],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                let answer = answer.await.unwrap_or(2);
                let _ = this.update_in(cx, |this, window, cx| match answer {
                    0 => {
                        this.save(&Save, window, cx);
                        this.forget(index, cx);
                    }
                    1 => this.forget(index, cx),
                    _ => {}
                });
            })
            .detach();
            return;
        }
        self.forget(index, cx);
    }

    fn forget(&mut self, index: usize, cx: &mut Context<Self>) {
        let file = self.files.remove(index);
        self.watched.remove(&file.path);
        let request = Request::LspText { path: file.path, text: None, saved: false };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
        if self.files.is_empty() {
            let pane = Some(self.pane);
            return self.hub.update(cx, |hub, cx| hub.request(Request::Close { pane }, cx));
        }
        if self.active > index || self.active == self.files.len() {
            self.active -= 1;
        }
        self.tell_shown(cx);
        cx.notify();
    }

    /// Keeps the place the user is at, for going back to.
    fn remember(&mut self, cx: &App) {
        let Some(text) = self.text() else { return };
        let place = (text.intelligence.path.clone(), text.place(cx).0);
        if self.history.get(self.here) == Some(&place) {
            return;
        }
        self.history.truncate(self.here + 1);
        self.history.push(place);
        if self.history.len() > MOST_HISTORY {
            self.history.remove(0);
        }
        self.here = self.history.len() - 1;
    }

    fn go(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if by < 0 && self.here + 1 == self.history.len() {
            self.remember(cx);
        }
        let Some(to) = self.here.checked_add_signed(by).filter(|to| *to < self.history.len()) else { return };
        self.here = to;
        let (path, line) = self.history[to].clone();
        self.show(&path, window, cx);
        self.with_text(&path, cx, |text, cx| text.reveal(line, window, cx));
    }

    /// Goes to a place in any file, remembering this one.
    fn go_to(&mut self, path: &Path, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        self.show(path, window, cx);
        self.with_text(path, cx, |text, cx| text.reveal(line, window, cx));
        self.remember(cx);
    }

    fn cursor(editor: &Entity<EditorState>, cx: &App) -> (ropey::Rope, usize) {
        let editor = editor.read(cx);
        (editor.text().clone(), editor.cursor())
    }

    fn go_to_definition(&mut self, _: &GoToDefinition, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let (rope, offset) = Self::cursor(&text.editor, cx);
        let params = text.intelligence.at(&rope, offset);
        let asked = text.intelligence.ask::<lsp_types::GotoDefinitionResponse>("textDocument/definition", params, cx);
        let here = text.place(cx).0;
        let own = text.intelligence.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let places: Vec<Place> = match asked.await {
                Ok(Some(answer)) => places(answer),
                _ => Vec::new(),
            };
            let _ = this.update_in(cx, |this, window, cx| match places.as_slice() {
                [] => {}
                // On the definition itself, what the user wants is where it is used.
                [one] if one.path == own && one.line == here => this.find_usages(&FindUsages, window, cx),
                [one] => this.go_to(&one.path.clone(), one.line, window, cx),
                _ => this.hub.update(cx, |_, cx| cx.emit(HubEvent::Choose { title: "Definitions", places })),
            });
        })
        .detach();
    }

    fn find_usages(&mut self, _: &FindUsages, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let (rope, offset) = Self::cursor(&text.editor, cx);
        let mut params = text.intelligence.at(&rope, offset);
        params["context"] = json!({ "includeDeclaration": false });
        let asked = text.intelligence.ask::<Vec<Location>>("textDocument/references", params, cx);
        let hub = self.hub.clone();
        cx.spawn_in(window, async move |_, cx| {
            let places: Vec<Place> = asked.await.ok().flatten().unwrap_or_default().iter().filter_map(place).collect();
            let _ = cx.update(|_, cx| hub.update(cx, |_, cx| cx.emit(HubEvent::Choose { title: "Usages", places })));
        })
        .detach();
    }

    fn go_to_symbol(&mut self, _: &GoToSymbol, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let path = text.intelligence.path.clone();
        let asked = text.intelligence.ask::<DocumentSymbolResponse>("textDocument/documentSymbol", json!({}), cx);
        let hub = self.hub.clone();
        cx.spawn_in(window, async move |_, cx| {
            let mut places = Vec::new();
            match asked.await.ok().flatten() {
                Some(DocumentSymbolResponse::Nested(symbols)) => collect(&symbols, &path, "", &mut places),
                Some(DocumentSymbolResponse::Flat(symbols)) => places.extend(symbols.iter().map(|symbol| Place {
                    path: path.clone(),
                    line: symbol.location.range.start.line + 1,
                    text: symbol.name.clone(),
                })),
                None => {}
            }
            let _ = cx.update(|_, cx| hub.update(cx, |_, cx| cx.emit(HubEvent::Choose { title: "Symbols", places })));
        })
        .detach();
    }

    fn rename_symbol(&mut self, _: &RenameSymbol, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let (rope, offset) = Self::cursor(&text.editor, cx);
        let line = text.place(cx).0;
        let word = word_at(&rope, offset);
        if word.is_empty() {
            return;
        }
        let (intelligence, hub) = (text.intelligence.clone(), self.hub.clone());
        let title = format!("Rename {word} on line {line} to");
        crate::window::ask_for_text(title, word, window, cx, move |name, _, cx| {
            let mut params = intelligence.at(&rope, offset);
            params["newName"] = json!(name);
            let asked = intelligence.ask::<WorkspaceEdit>("textDocument/rename", params, cx);
            let hub = hub.clone();
            cx.spawn(async move |cx| {
                let done = match asked.await {
                    Ok(Some(edit)) => cx.update(|cx| edits::apply(&edit, &hub, cx)),
                    Ok(None) => Err(anyhow::anyhow!("the language server has no name for it")),
                    Err(error) => Err(error),
                };
                if let Err(error) = done {
                    let words = format!("It is not renamed: {error:#}");
                    cx.update(|cx| hub.update(cx, |_, cx| cx.emit(HubEvent::Failed(words))));
                }
            })
            .detach();
        });
    }

    fn format(&mut self, _: &Format, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let path = text.intelligence.path.clone();
        let rope = text.editor.read(cx).text().clone();
        text.intelligence.tell(&rope, false, cx);
        let asked = self.hub.update(cx, |hub, _| hub.ask(Request::Format { path: path.clone() }));
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(answer) => {
                    if let Some(formatted) = answer["text"].as_str() {
                        this.with_text(&path, cx, |text, cx| text.replace(formatted, window, cx));
                    }
                }
                Err(error) => this.hub.update(cx, |_, cx| cx.emit(HubEvent::Failed(format!("Not formatted: {error}")))),
            });
        })
        .detach();
    }

    fn toggle_comment(&mut self, _: &ToggleComment, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let ending = text.intelligence.path.extension().unwrap_or_default().to_string_lossy().into_owned();
        let mark = match ending.as_str() {
            "py" | "rb" | "sh" | "bash" | "zsh" | "yaml" | "yml" | "toml" | "tf" | "pl" | "r" | "" => "#",
            "lua" | "sql" | "hs" => "--",
            _ => "//",
        };
        text.editor.update(cx, |editor, cx| {
            let rope = editor.text().clone();
            let selected = editor.selected_range();
            let first = rope.offset_to_position(selected.start).line as usize;
            let last = rope.offset_to_position(selected.end).line as usize;
            let lines: Vec<(usize, String)> = (first..=last)
                .map(|row| (rope.line_start_offset(row), rope.slice_line(row).to_string()))
                .filter(|(_, line)| !line.trim().is_empty())
                .collect();
            let commented = lines.iter().all(|(_, line)| line.trim_start().starts_with(mark));
            let indent = lines.iter().map(|(_, line)| line.len() - line.trim_start().len()).min().unwrap_or(0);
            let changes: Vec<(std::ops::Range<usize>, String)> = lines
                .iter()
                .map(|(start, line)| {
                    let at = start + if commented { line.len() - line.trim_start().len() } else { indent };
                    if !commented {
                        return (at..at, format!("{mark} "));
                    }
                    let spaced = line.trim_start()[mark.len()..].starts_with(' ');
                    (at..at + mark.len() + usize::from(spaced), String::new())
                })
                .collect();
            edits::change(editor, changes, window, cx);
        });
    }

    fn next_problem(&mut self, _: &NextProblem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        text.editor.update(cx, |editor, cx| {
            let cursor = editor.cursor();
            let mut starts: Vec<usize> = editor
                .diagnostics()
                .into_iter()
                .flat_map(|all| all.iter().map(|problem| problem.range.start))
                .collect();
            starts.sort_unstable();
            if let Some(start) = starts.iter().find(|start| **start > cursor).or(starts.first()).copied() {
                let position = editor.text().offset_to_position(start);
                editor.set_cursor_position(position, window, cx);
            }
        });
    }

    /// Puts what is selected, or the line, with its place into the nearest agent's prompt, and goes there.
    fn send_to_agent(&mut self, _: &SendToAgent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let (line, selected) = text.place(cx);
        let path = text.intelligence.path.clone();
        let count = selected.lines().count() as u32;
        let state = &self.hub.read(cx).state;
        let near = state.place(self.pane).and_then(|(session, tab)| {
            let tab = state.tab(tab)?.layout.panes();
            tab.into_iter()
                .chain(state.session(session)?.panes())
                .find(|id| state.panes.get(id).is_some_and(|pane| pane.agent.is_some()))
        });
        let root = state.active().map(|session| session.root.clone()).unwrap_or_default();
        let shown = path.strip_prefix(&root).unwrap_or(&path).display().to_string();
        let words = if selected.trim().is_empty() {
            format!("{shown}:{line} ")
        } else {
            let last = line.max(1);
            let first = last.saturating_sub(count.saturating_sub(1)).max(1);
            format!("{shown}:{first}-{last}\n```\n{}\n```\n", selected.trim_end())
        };
        match near {
            Some(agent) => self.hub.update(cx, |hub, cx| {
                hub.request(Request::Send { pane: agent, text: words, enter: false }, cx);
                hub.request(Request::Focus { pane: agent }, cx);
            }),
            None => cx.emit_failure(&self.hub, "No agent is open in this session"),
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let hit = text.editor.read(cx).hit_test(event.position);
        if let Some(hit) = hit
            && let InputHitArea::Gutter { column: Some(GutterColumn::Icons | GutterColumn::LineNumbers), .. } = hit.area
            && let Some(row) = hit.row
        {
            text.toggle_breakpoint(row as u32 + 1, cx);
            cx.stop_propagation();
        }
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.files.iter().enumerate().map(|(index, file)| {
            let active = index == self.active;
            let dirty = file.is_dirty();
            h_flex()
                .id(("file", index))
                .group("file")
                .flex_none()
                .h_full()
                .px_2()
                .gap_1p5()
                .cursor_pointer()
                .text_color(if active { cx.theme().foreground } else { cx.theme().muted_foreground })
                .when(active, |tab| tab.border_b_2().border_color(cx.theme().primary))
                .child(name(&file.path))
                .child(
                    div()
                        .size(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(dirty, |mark| {
                            mark.child(
                                div()
                                    .size(px(7.0))
                                    .rounded_full()
                                    .bg(cx.theme().primary)
                                    .group_hover("file", |it| it.invisible()),
                            )
                        })
                        .child(div().absolute().invisible().group_hover("file", |it| it.visible()).child(
                            Button::new(("close-file", index)).ghost().xsmall().icon(Icon::new(IconName::X)).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close(index, window, cx);
                                }),
                            ),
                        )),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let path = this.files[index].path.clone();
                    this.show(&path, window, cx);
                    this.focus_text(window, cx);
                }))
        });
        let markdown = self.files.get(self.active).is_some_and(OpenFile::is_markdown);
        let preview = self.text().is_some_and(|text| text.preview);
        let (errors, warnings) = self.text().map_or((0, 0), |text| text.problems);
        let count = |icon: IconName, count: usize, color: Hsla| {
            (count > 0).then(|| {
                h_flex().gap_1().text_xs().text_color(color).child(Icon::new(icon).xsmall()).child(count.to_string())
            })
        };
        h_flex()
            .flex_none()
            .h(px(32.0))
            .px_1()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(h_flex().id("files").flex_1().min_w_0().h_full().overflow_x_scroll().children(tabs))
            .children(count(IconName::CircleX, errors, cx.theme().danger))
            .children(count(IconName::TriangleAlert, warnings, cx.theme().warning))
            .when(markdown, |bar| {
                let icon = if preview { IconName::Pencil } else { IconName::BookOpen };
                bar.child(
                    Button::new("preview")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(icon))
                        .tooltip("Document or text")
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(&TogglePreview, window, cx))),
                )
            })
    }

    fn toggle_preview(&mut self, _: &TogglePreview, window: &mut Window, cx: &mut Context<Self>) {
        let markdown = self.files.get(self.active).is_some_and(OpenFile::is_markdown);
        if let Some(text) = self.files.get_mut(self.active).and_then(OpenFile::text_mut).filter(|_| markdown) {
            text.preview = !text.preview;
            if text.preview {
                self.focus.focus(window, cx)
            } else {
                self.focus_text(window, cx)
            }
            cx.notify();
        }
    }

    fn render_conflict(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_2()
            .bg(cx.theme().warning.opacity(0.14))
            .text_sm()
            .child(Icon::new(IconName::TriangleAlert).small().text_color(cx.theme().warning))
            .child(div().flex_1().child("The file changed on disk, and your changes are not saved."))
            .child(Button::new("theirs").xsmall().label("Take the file's").on_click(cx.listener(
                |this, _, window, cx| {
                    if let Some(text) = this.files.get_mut(this.active).and_then(OpenFile::text_mut) {
                        text.take_disk(window, cx);
                    }
                    cx.notify();
                },
            )))
            .child(
                Button::new("mine")
                    .xsmall()
                    .label("Keep mine")
                    .on_click(cx.listener(|this, _, window, cx| this.save(&Save, window, cx))),
            )
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(file) = self.files.get(self.active) else { return div().into_any_element() };
        let config = &cx.global::<Config>().window;
        match &file.content {
            Content::Text(text) if text.preview => div()
                .id("document")
                .size_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .max_w(px(860.0))
                        .mx_auto()
                        .px_8()
                        .py_6()
                        .text_base()
                        .child(TextView::markdown("markdown", text.value(cx)).selectable(true)),
                )
                .into_any_element(),
            Content::Text(text) => div()
                .size_full()
                .capture_any_mouse_down(cx.listener(Self::mouse_down))
                .child(
                    Editor::new(&text.editor)
                        .h_full()
                        .appearance(false)
                        .bordered(false)
                        .font_family(config.font.clone())
                        .text_size(cx.global::<TextScale>().code(config)),
                )
                .into_any_element(),
            Content::Picture => div()
                .size_full()
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .child(img(file.path.clone()).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown))
                .into_any_element(),
            Content::Unreadable(why) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.tones().faint)
                .child(why.clone())
                .into_any_element(),
        }
    }
}

impl Focusable for EditorPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let conflict = self.text().is_some_and(|text| text.conflict);
        v_flex()
            .size_full()
            .key_context(EDITOR)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::find_usages))
            .on_action(cx.listener(Self::go_to_symbol))
            .on_action(cx.listener(Self::rename_symbol))
            .on_action(cx.listener(Self::format))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::next_problem))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::send_to_agent))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go(-1, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go(1, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleBreakpoint, _, cx| {
                if let Some(text) = this.text() {
                    text.toggle_breakpoint(text.place(cx).0, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &GoToLine, window, cx| {
                let this = cx.entity();
                crate::window::ask_for_text("Go to line".into(), String::new(), window, cx, move |line, window, cx| {
                    let Ok(line) = line.parse() else { return };
                    this.update(cx, |this, cx| {
                        let path = this.files[this.active].path.clone();
                        this.go_to(&path, line, window, cx);
                    });
                });
            }))
            // Closes the file, and the pane with the last one.
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| this.close(this.active, window, cx)))
            .child(self.render_tabs(cx))
            .children(conflict.then(|| self.render_conflict(cx)))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
    }
}

trait EmitFailure {
    fn emit_failure(&mut self, hub: &Entity<Hub>, words: &str);
}

impl EmitFailure for App {
    fn emit_failure(&mut self, hub: &Entity<Hub>, words: &str) {
        hub.update(self, |_, cx| cx.emit(HubEvent::Failed(words.to_owned())));
    }
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn word_at(text: &ropey::Rope, offset: usize) -> String {
    let text = text.to_string();
    let part = |c: &char| c.is_alphanumeric() || *c == '_';
    let before: String = text[..offset].chars().rev().take_while(part).collect();
    let after: String = text[offset..].chars().take_while(part).collect();
    before.chars().rev().chain(after.chars()).collect()
}

fn place(location: &Location) -> Option<Place> {
    let (path, line) = (path_of(&location.uri)?, location.range.start.line);
    let text = std::fs::read_to_string(&path).ok()?.lines().nth(line as usize).unwrap_or_default().trim().to_owned();
    Some(Place { path, line: line + 1, text })
}

fn places(answer: lsp_types::GotoDefinitionResponse) -> Vec<Place> {
    use lsp_types::GotoDefinitionResponse::{Array, Link, Scalar};
    let locations = match answer {
        Scalar(location) => vec![location],
        Array(locations) => locations,
        Link(links) => links
            .into_iter()
            .map(|link| Location { uri: link.target_uri, range: link.target_selection_range })
            .collect(),
    };
    locations.iter().filter_map(place).collect()
}

fn collect(symbols: &[DocumentSymbol], path: &Path, within: &str, found: &mut Vec<Place>) {
    for symbol in symbols {
        let name = if within.is_empty() { symbol.name.clone() } else { format!("{within} › {}", symbol.name) };
        found.push(Place { path: path.to_owned(), line: symbol.selection_range.start.line + 1, text: name.clone() });
        collect(symbol.children.as_deref().unwrap_or_default(), path, &name, found);
    }
}
