//! The editor pane: files as tabs in it, with what their language servers, the debugger and git know about them.

mod actions;
mod edits;
mod file;
mod intelligence;
mod marks;
mod places;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use casterm_lang::Language;
use casterm_proto::{Event, Location, PaneContent, PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, GutterColumn, InputHitArea};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use lsp_types::TextEdit;

use self::file::{Content, OpenFile, TextFile, Trouble};
pub use self::file::{editor_for, highlight_of, read, wraps};
use super::code::Picture;
use super::terminal::letters_at;
use crate::ui::{Pill, icon_button, nothing, pill};
use crate::window::closing::close_pane;
use crate::window::commands::*;
use crate::window::config::Config;
use crate::window::hub::{Hub, HubEvent, ServerState, request, state};
use crate::window::island::ask_which;
use crate::window::text_scale::TextScale;
use crate::window::theme::{self, ActiveTones};
use crate::window::windows;

pub struct EditorPane {
    pane: PaneId,
    files: Vec<OpenFile>,
    active: usize,
    focus: FocusHandle,
    /// Places to go back to, and where among them the user is.
    history: Vec<(PathBuf, u32)>,
    here: usize,
    /// Where the user is, as the daemon was told.
    location: Option<Location>,
    /// The lines that were in view when the user stepped back.
    picture: Option<Rc<Picture>>,
    _location: Task<()>,
    _subscriptions: [Subscription; 5],
}

/// What an editor has open, as it leaves it to the next one of its pane.
#[derive(Default)]
pub struct Left {
    files: Vec<file::Left>,
    history: Vec<(PathBuf, u32)>,
    here: usize,
}

const MOST_HISTORY: usize = 100;
const BAR: Pixels = px(32.0);
/// The space the kit's editor leaves before its line numbers and above its first line.
const EDGE: Point<Pixels> = point(px(6.0), px(8.0));
/// A cursor that moves on within this time was nowhere.
const STAYS: Duration = Duration::from_millis(100);

/// A user who pauses this long has written something worth keeping.
const PAUSE: Duration = Duration::from_secs(1);

/// Asks what becomes of text that could not be saved on its own: whether to write it whatever the file holds, or `None`
/// to leave everything as it is.
pub fn ask_to_save(files: &str, window: &mut Window, cx: &mut App) -> impl Future<Output = Option<bool>> + use<> {
    let question = format!("Your changes to {files} are not saved");
    let detail = "The file changed on disk too, is gone from there or cannot be written.";
    let answer = ask_which(question, detail, &["Save anyway", "Throw away"], window, cx);
    async move { answer.await.map(|choice| choice == 0) }
}

impl EditorPane {
    /// An editor on a file, beside what the pane's last one had open.
    pub fn new(pane: PaneId, path: &Path, left: Left, window: &mut Window, cx: &mut Context<Self>) -> Self {
        edits::register(cx.weak_entity(), cx);
        let focus = cx.focus_handle();
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let subscriptions = [
            cx.subscribe_in(&Hub::of(cx), window, Self::told),
            cx.on_focus(&focus, window, |this, window, cx| this.focus_text(window, cx)),
            cx.observe_global::<TextScale>(|_, cx| cx.notify()),
            theme::on_change(cx, |this, cx| {
                this.files.iter_mut().filter_map(OpenFile::text_mut).for_each(|text| text.refresh_changes(cx));
            }),
            // The Dock and a logout end the app without asking the window.
            App::on_app_quit(cx, move |cx| {
                let _ = handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.save_all(window, cx)));
                async {}
            }),
        ];
        // However the pane goes, its texts are no longer what the files are about.
        cx.on_release(|this, cx| {
            for OpenFile { path, .. } in std::mem::take(&mut this.files) {
                request(Request::LspText { path, text: None, saved: false }, cx);
            }
        })
        .detach();
        let mut editor = Self {
            pane,
            files: left.files.into_iter().map(|file| OpenFile::take_over(file, window, cx)).collect(),
            active: 0,
            focus,
            history: left.history,
            here: left.here,
            location: None,
            picture: None,
            _location: Task::ready(()),
            _subscriptions: subscriptions,
        };
        editor.show(path, window, cx);
        editor
    }

    /// Gives up what is open here. The files stay open for the daemon, as the next editor has them at once.
    pub fn leave(&mut self, cx: &App) -> Left {
        let files = std::mem::take(&mut self.files);
        let files = files.iter().map(|file| file.leave(cx)).collect();
        Left { files, history: std::mem::take(&mut self.history), here: self.here }
    }

    /// Shows a file, opening it when it is not open yet.
    pub fn show(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.active = self.position(path).unwrap_or_else(|| {
            let after = (self.active + 1).min(self.files.len());
            self.files.insert(after, OpenFile::open(path, window, cx));
            after
        });
        self.tell_shown(cx);
        let line = Hub::of(cx).update(cx, |hub, _| hub.reveal.take_if(|(wanted, _)| wanted == path));
        if let Some((_, line)) = line {
            self.with_text(path, cx, |text, cx| text.reveal(line, window, cx));
            self.remember(cx);
        }
        if self.focus.contains_focused(window, cx) {
            self.focus_text(window, cx);
        }
        cx.notify();
    }

    /// Shows a file the daemon has the pane show now.
    pub fn taken_to(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.position(path) != Some(self.active) {
            self.remember(cx);
        }
        self.show(path, window, cx);
    }

    /// Tells the daemon which file the pane is on, for its title and for whoever opens the same file again.
    fn tell_shown(&mut self, cx: &mut Context<Self>) {
        if let Some(OpenFile { path, .. }) = self.files.get(self.active) {
            let content = PaneContent::Editor { path: path.clone() };
            request(Request::Shows { pane: self.pane, content, title: name(path) }, cx);
        }
        self.tell_location(cx);
    }

    /// Tells the daemon where in the file the user is, for the agents beside the editor.
    fn tell_location(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(self.active) else { return };
        // A document or a picture has no lines.
        let location = match file.text().filter(|text| !text.preview) {
            Some(text) => text.location(cx),
            None => Location { path: file.path.clone(), ..Location::default() },
        };
        if self.location.as_ref() == Some(&location) {
            return;
        }
        self.location = Some(location.clone());
        let pane = self.pane;
        self._location = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(STAYS).await;
            cx.update(|cx| request(Request::Editing { pane, location }, cx));
        });
    }

    fn told(&mut self, _: &Entity<Hub>, event: &HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // Another editor that has the file open leaves it to the one it was opened in.
            HubEvent::Daemon(Event::Reveal { path, .. })
                if state(cx).panes.get(&self.pane).is_some_and(|pane| pane.content.path() == Some(path)) =>
            {
                self.remember(cx);
                self.show(path, window, cx);
            }
            HubEvent::Daemon(Event::Diagnostics { path, diagnostics }) => {
                self.with_text(path, cx, |text, cx| text.show_problems(diagnostics, cx));
                self.tell_location(cx);
            }
            HubEvent::Connected => {
                for text in self.files.iter().filter_map(OpenFile::text) {
                    text.intelligence.tell(&text.rope(cx), false, cx);
                }
                self.location = None;
                self.tell_location(cx);
            }
            HubEvent::Daemon(Event::Debugger(state)) => {
                for text in self.files.iter().filter_map(OpenFile::text) {
                    text.show_debugger(state, cx);
                }
            }
            _ => {}
        }
    }

    /// Keeps the lines that are in view, for when the pane is seen from above.
    pub fn take_picture(&mut self, cx: &App) {
        let config = &cx.global::<Config>().window;
        self.picture = self.text().and_then(|text| {
            let editor = text.editor.read(cx);
            let line_height = editor.line_height()?;
            let rows_above = -editor.scroll_y_f64() / f64::from(f32::from(line_height));
            let first = editor.display_map().display_row_to_buffer_line(rows_above as usize);
            let lines = Picture::of(editor.text(), highlight_of(&text.intelligence.path), first, cx);
            let at = EDGE + point(editor.text_origin_offset()?, line_height * -(rows_above.fract() as f32));
            let size = cx.global::<TextScale>().code(config);
            Some(Rc::new(Picture::new(lines, at, line_height, size, config.font.clone().into())))
        });
    }

    /// The lines that were in view, at a scale and below the bar.
    pub fn picture(&self, scale: f32) -> Option<AnyElement> {
        let picture = self.picture.clone()?;
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            picture.paint(bounds, scale, letters_at(scale), window, cx);
        };
        Some(div().size_full().pt(BAR * scale).child(canvas(|_, _, _| (), paint).size_full()).into_any_element())
    }

    fn position(&self, path: &Path) -> Option<usize> {
        self.files.iter().position(|file| file.path == path)
    }

    pub fn holds(&self, path: &Path) -> bool {
        self.position(path).is_some()
    }

    /// How many files are open besides the one that shows.
    pub fn other_files(&self) -> usize {
        self.files.len().saturating_sub(1)
    }

    fn with_text(&mut self, path: &Path, cx: &mut Context<Self>, act: impl FnOnce(&mut TextFile, &mut App)) {
        if let Some(text) = self.position(path).and_then(|at| self.files[at].text_mut()) {
            act(text, cx);
            cx.notify();
        }
    }

    /// The text that shows, unless a picture or something unreadable does.
    fn text(&self) -> Option<&TextFile> {
        self.files.get(self.active)?.text()
    }

    fn focus_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.text().filter(|text| !text.preview) {
            text.editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    /// Takes edits a language server made, which can be undone here.
    fn take_edits(&mut self, path: &Path, edits: Vec<TextEdit>, window: &mut Window, cx: &mut Context<Self>) {
        self.with_text(path, cx, |text, cx| {
            let ranges = edits::ranges(&text.rope(cx), edits);
            text.editor.update(cx, |editor, cx| edits::change(editor, ranges, window, cx));
            text.changed(cx);
        });
        self.save_soon(path, window, cx);
    }

    /// The files whose text is not saved.
    fn unsaved(&self) -> Vec<PathBuf> {
        self.files.iter().filter(|file| file.is_dirty()).map(|file| file.path.clone()).collect()
    }

    /// Saves every file that can be, and names the others.
    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<String> {
        self.unsaved().iter().for_each(|path| self.save(path, window, cx));
        self.unsaved().iter().map(|path| name(path)).collect()
    }

    /// Writes every file whatever it holds, and says whether that worked.
    pub fn save_anyway(&mut self, cx: &mut Context<Self>) -> bool {
        self.unsaved().iter().for_each(|path| self.with_text(path, cx, TextFile::save));
        self.unsaved().is_empty()
    }

    /// Saves a file once the user pauses.
    fn save_soon(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.position(path).filter(|at| self.files[*at].is_dirty()) else { return };
        let own = path.to_owned();
        self.files[at].saving = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let composing =
                    this.position(&own).and_then(|at| this.files[at].text()?.is_composing(cx).then_some(()));
                if composing.is_some() { this.save_soon(&own, window, cx) } else { this.save(&own, window, cx) }
            });
        });
    }

    /// Saves a file with what changed on disk since, unless that is the user's to sort out.
    fn save(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.with_text(path, cx, |text, cx| {
            text.follow_disk(window, cx);
            if text.dirty && !matches!(text.trouble, Some(Trouble::Conflict | Trouble::Gone)) {
                text.save(cx);
            }
        });
    }

    fn save_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.files.get(self.active).map(|file| file.path.clone()) else { return };
        self.save(&path, window, cx);
        self.with_text(&path, cx, |text, cx| {
            // Asked for, a file that is gone is written again.
            if text.trouble == Some(Trouble::Gone) {
                text.save(cx);
            }
        });
    }

    /// Does something about the trouble the shown file is in.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>, act: fn(&mut TextFile, &mut Window, &mut App)) {
        if let Some(path) = self.files.get(self.active).map(|file| file.path.clone()) {
            self.with_text(&path, cx, |text, cx| act(text, window, cx));
        }
    }

    /// Closes a file, once the user has said what becomes of text that cannot be saved. With the last one the pane closes,
    /// as any other does.
    fn close(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.len() == 1 {
            return close_pane(self.pane, cx);
        }
        self.save(path, window, cx);
        if !self.position(path).is_some_and(|at| self.files[at].is_dirty()) {
            return self.forget(path, cx);
        }
        self.show(path, window, cx);
        let (answer, path) = (ask_to_save(&name(path), window, cx), path.to_owned());
        cx.spawn(async move |this, cx| {
            let Some(save) = answer.await else { return };
            let _ = this.update(cx, |this, cx| {
                if save {
                    this.with_text(&path, cx, TextFile::save);
                }
                if !save || !this.unsaved().contains(&path) {
                    this.forget(&path, cx);
                }
            });
        })
        .detach();
    }

    fn forget(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(index) = self.position(path) else { return };
        self.files.remove(index);
        request(Request::LspText { path: path.to_owned(), text: None, saved: false }, cx);
        if self.files.is_empty() {
            return request(Request::Close { pane: Some(self.pane) }, cx);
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

    /// Sets a breakpoint by a click beside its line.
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

    fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(self.active).filter(|file| file.is_markdown()) else { return };
        let Some(text) = file.text_mut() else { return };
        text.preview = !text.preview;
        if text.preview {
            self.focus.focus(window, cx);
        } else {
            self.focus_text(window, cx);
        }
        self.tell_location(cx);
        cx.notify();
    }

    fn render_tab(&self, file: &OpenFile, active: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = SharedString::from(file.path.display().to_string());
        let (path, closed) = (file.path.clone(), file.path.clone());
        let unsaved = file.text().is_some_and(|text| text.trouble.is_some()).then(|| {
            let dot = div().size(px(7.0)).rounded_full().bg(cx.theme().primary);
            dot.group_hover("file", |it| it.invisible())
        });
        let close = icon_button("close", IconName::X, "Close").on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.close(&closed, window, cx);
        }));
        h_flex()
            .id(id)
            .group("file")
            .flex_none()
            .h_full()
            .px_2()
            .gap_1p5()
            .cursor_pointer()
            .text_color(if active { cx.tones().ink.text } else { cx.tones().ink.faint })
            .when(active, |tab| tab.font_weight(FontWeight::MEDIUM))
            .child(name(&file.path))
            .child(
                h_flex()
                    .size(px(16.0))
                    .justify_center()
                    .children(unsaved)
                    .child(div().absolute().invisible().group_hover("file", |it| it.visible()).child(close)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show(&path, window, cx);
                this.focus_text(window, cx);
            }))
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = h_flex().id("files").flex_1().min_w_0().h_full();
        let files = match self.files.as_slice() {
            // The pane's header or the tab has the name of one that is alone, but not where it is.
            [only] => {
                let place = div().px_2().truncate().text_color(cx.tones().ink.faint);
                files.child(place.child(only.folder.clone()))
            }
            files_of => {
                let tabs = files_of.iter().enumerate();
                let tabs = tabs.map(|(index, file)| self.render_tab(file, index == self.active, cx));
                files.overflow_x_scroll().children(tabs)
            }
        };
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
            .h(BAR)
            .px(px(7.0))
            .gap_2()
            .child(files)
            .children(self.render_servers(cx))
            .children(count(IconName::CircleX, errors, cx.theme().danger))
            .children(count(IconName::TriangleAlert, warnings, cx.theme().warning))
            .children(markdown.then(|| {
                icon_button("preview", if preview { IconName::Pencil } else { IconName::BookOpen }, "Document or text")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)))
            }))
    }

    /// What the language servers of the shown file do that are not ready, and how to get one that is missing.
    fn render_servers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let language = self.files.get(self.active).and_then(|file| Language::of(&file.path)).map(|(name, _)| name);
        let servers = &Hub::of(cx).read(cx).servers;
        let of_file =
            servers.iter().filter(|(_, server)| server.languages.iter().any(|it| Some(it.as_str()) == language));
        let of_file: Vec<_> = of_file.map(|(name, server)| (name.clone(), server.clone())).collect();
        let (pane, faint) = (self.pane, cx.tones().ink.faint);
        let render = |(name, server): (String, ServerState)| match server.install {
            Some(install) => pill(SharedString::from(name.clone()), format!("Install {name}"), Pill::Soft)
                .on_click(move |_, _, cx| windows::install(&install, Some(pane), cx))
                .into_any_element(),
            None => div()
                .max_w(px(300.0))
                .truncate()
                .text_xs()
                .text_color(faint)
                .child(format!("{name}: {}", server.status))
                .into_any_element(),
        };
        of_file.into_iter().map(render).collect()
    }

    /// Says why the shown file is not saved, with the ways out.
    fn render_trouble(&self, trouble: &Trouble, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let words = match trouble {
            Trouble::Conflict => "The file changed on disk where you changed it too.".to_owned(),
            Trouble::Gone => "The file is gone from the disk.".to_owned(),
            Trouble::Unwritten(why) => format!("Your changes are not saved: {why}."),
        };
        let button = |words: &'static str, act: fn(&mut TextFile, &mut Window, &mut App)| {
            let button = Button::new(words).xsmall().label(words);
            button.on_click(cx.listener(move |this, _, window, cx| this.settle(window, cx, act)))
        };
        let buttons = match trouble {
            Trouble::Conflict => {
                vec![button("Take the file's", TextFile::take_disk), button("Keep mine", |text, _, cx| text.save(cx))]
            }
            Trouble::Gone => vec![button("Write it again", |text, _, cx| text.save(cx))],
            Trouble::Unwritten(_) => vec![button("Try again", |text, _, cx| text.save(cx))],
        };
        h_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_2()
            .bg(cx.theme().warning.opacity(0.14))
            .text_sm()
            .child(Icon::new(IconName::TriangleAlert).small().text_color(cx.theme().warning))
            .child(div().flex_1().child(words))
            .children(buttons)
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(file) = self.files.get(self.active) else { return div().into_any_element() };
        let config = &cx.global::<Config>().window;
        match &file.content {
            Content::Text(text) if text.preview => document(text.value(cx)).into_any_element(),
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
            Content::Unreadable(why) => nothing(why.clone(), cx).into_any_element(),
        }
    }
}

#[cfg(test)]
impl EditorPane {
    /// Writes a text over the one that shows.
    pub fn write(&mut self, new: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.text().expect("a text").replace(new, window, cx);
    }

    /// The files that are open, with their texts and whether those are unsaved.
    pub fn texts(&self, cx: &App) -> Vec<(PathBuf, String, bool)> {
        let texts = self.files.iter().filter_map(|file| Some((file.path.clone(), file.text()?)));
        texts.map(|(path, text)| (path, text.value(cx), text.dirty)).collect()
    }
}

/// Markdown as a document to read.
pub fn document(markdown: String) -> impl IntoElement {
    let text = TextView::markdown("markdown", markdown).selectable(true);
    div()
        .id("document")
        .size_full()
        .overflow_y_scroll()
        .child(div().max_w(px(860.0)).mx_auto().px_8().py_6().text_base().child(text))
}

impl Focusable for EditorPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trouble = self.text().and_then(|text| text.trouble.as_ref());
        let trouble = trouble.map(|trouble| self.render_trouble(trouble, cx).into_any_element());
        v_flex()
            .size_full()
            .key_context(EDITOR)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::find_usages))
            .on_action(cx.listener(Self::go_to_symbol))
            .on_action(cx.listener(Self::rename_symbol))
            .on_action(cx.listener(Self::format))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::next_problem))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(Self::send_to_agent))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save_shown(window, cx)))
            .on_action(cx.listener(|this, _: &TogglePreview, window, cx| this.toggle_preview(window, cx)))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go(-1, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go(1, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleBreakpoint, _, cx| {
                if let Some(text) = this.text() {
                    text.toggle_breakpoint(text.place(cx).0, cx);
                }
            }))
            // Closes the file, and the pane with the last one.
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if let Some(path) = this.files.get(this.active).map(|file| file.path.clone()) {
                    this.close(&path, window, cx);
                }
            }))
            .child(self.render_bar(cx))
            .children(trouble)
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
    }
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
