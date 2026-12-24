//! One box to find and do anything: agents, commands, sessions, files, text, runs and themes, with a look at what is
//! behind the chosen one.

mod glimpse;
mod items;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use casterm_proto::request::Debugging;
use casterm_proto::{PaneId, Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use self::glimpse::Glimpse;
use self::items::{Act, Item};
use super::{Island, Opened};
use crate::search::{self, Named, Place};
use crate::ui::{keys, rows};
use crate::window::commands::{COMMANDS, ISLAND};
use crate::window::config::{self, Config};
use crate::window::hub::{TakesText, ask, fail, request, state};
use crate::window::theme::{self, ActiveTones};
use crate::window::{agents, windows};

#[derive(Clone)]
pub enum Mode {
    Everything,
    Files,
    /// Finds lines in the project's files.
    Lines,
    /// Some places to choose from.
    Places {
        title: &'static str,
        places: Vec<Place>,
    },
    /// Asks for a line of text.
    Text {
        title: String,
        text: String,
        act: TakesText,
    },
    Folders,
    Runs {
        debug: bool,
    },
    Themes,
}

pub struct Find {
    island: WeakEntity<Island>,
    window: AnyWindowHandle,
    mode: Mode,
    input: Entity<InputState>,
    items: Arc<Vec<Item>>,
    /// How many of them are offered before anything is typed.
    offered: usize,
    /// The items that match, the best first, and what the list shows of them: with titles between groups.
    shown: Vec<usize>,
    list: Vec<Row>,
    /// The chosen one's place among those that match.
    chosen: usize,
    glimpse: Option<Glimpse>,
    /// What the glimpse is of.
    looks_at: Option<Act>,
    scroll: UniformListScrollHandle,
    /// The project's folder.
    root: PathBuf,
    /// The pane the user came from.
    beside: Option<PaneId>,
    loading: bool,
    _load: Task<()>,
    _filter: Task<()>,
    _look: Task<()>,
    _events: Subscription,
}

#[derive(Clone, Copy)]
enum Row {
    Title(&'static str),
    Item(usize),
}

const WIDTH: f32 = 780.0;
const BOX: Pixels = px(52.0);
const HEIGHT: Pixels = px(392.0);
const ROW: Pixels = px(34.0);
/// In less than this there is only room for what is found.
const WITH_GLIMPSE: Pixels = px(640.0);
/// Matches to show at most; the rest only grows the list nobody scrolls.
const MOST_SHOWN: usize = 200;
const SEARCH_AFTER: Duration = Duration::from_millis(120);
/// Rows someone only passes are not looked at.
const LOOKS_AFTER: Duration = Duration::from_millis(60);

impl Island {
    /// Finds something for the project at a root, for the pane the user is in, or stops when it is finding that already.
    pub fn find(
        &mut self,
        mode: Mode,
        root: PathBuf,
        beside: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Opened::Find(find)) = &self.opened
            && std::mem::discriminant(&find.read(cx).mode) == std::mem::discriminant(&mode)
        {
            return self.close(window, cx);
        }
        let island = cx.weak_entity();
        // Before the box is there, which takes the keyboard then.
        self.remember_focus(window, cx);
        let find = cx.new(|cx| Find::new(island, mode, root, beside, window, cx));
        self.opened = Some(Opened::Find(find));
        cx.notify();
    }
}

impl Find {
    fn new(
        island: WeakEntity<Island>,
        mode: Mode,
        root: PathBuf,
        beside: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let given = if let Mode::Text { text, .. } = &mode { text.clone() } else { String::new() };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(mode.prompt()).default_value(given));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.typed(cx),
            InputEvent::PressEnter { secondary: true, .. } => this.let_go_on(window, cx),
            InputEvent::PressEnter { .. } => this.choose(window, cx),
            _ => {}
        });
        let mut find = Self {
            island,
            window: window.window_handle(),
            mode,
            input,
            items: Arc::default(),
            offered: 0,
            shown: Vec::new(),
            list: Vec::new(),
            chosen: 0,
            glimpse: None,
            looks_at: None,
            scroll: UniformListScrollHandle::new(),
            root,
            beside,
            loading: false,
            _load: Task::ready(()),
            _filter: Task::ready(()),
            _look: Task::ready(()),
            _events: events,
        };
        find.load(cx);
        find
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (state, root) = (state(cx), self.root.clone());
        match &self.mode {
            Mode::Everything => {
                let ((agents, panes), (first, others)) =
                    (items::places_to_go(&state, self.beside), items::commands(cx));
                let offered = agents.into_iter().chain(first).chain(panes).collect::<Vec<_>>();
                self.offered = offered.len();
                let known: Vec<Item> = offered.into_iter().chain(others).collect();
                self.set_items(known.clone(), cx);
                if search::is_project(&root) {
                    self.load_with(cx, move || known.into_iter().chain(items::files(&root)).collect());
                }
            }
            Mode::Files => self.load_with(cx, move || items::files(&root)),
            Mode::Folders => {
                self.set_items(vec![items::home()], cx);
                let projects = items::projects(&state);
                self.load_with(cx, move || std::iter::once(items::home()).chain(projects()).collect());
            }
            Mode::Themes => self.set_items(items::themes(cx.global::<Config>()), cx),
            Mode::Places { places, title } => self.set_items(items::places(places, title, &root), cx),
            Mode::Runs { .. } => {
                let runs = ask(Request::Runs { cwd: self.folder(cx) }, cx);
                self.load_from(cx, async move { runs.await.map(|answer| items::runs(&answer)).unwrap_or_default() });
            }
            Mode::Lines | Mode::Text { .. } => {}
        }
    }

    /// The folder of the pane the user came from.
    fn folder(&self, cx: &App) -> Option<PathBuf> {
        state(cx).panes.get(&self.beside?).map(|pane| pane.cwd.clone())
    }

    fn load_with(&mut self, cx: &mut Context<Self>, work: impl FnOnce() -> Vec<Item> + Send + 'static) {
        let items = cx.background_spawn(async move { work() });
        self.load_from(cx, items);
    }

    fn load_from(&mut self, cx: &mut Context<Self>, items: impl Future<Output = Vec<Item>> + 'static) {
        self.loading = true;
        self._load = cx.spawn(async move |this, cx| {
            let items = items.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.set_items(items, cx);
            });
        });
    }

    /// Forgets what is still looked for, or it would take the place of what is shown since.
    fn stop_loading(&mut self) {
        self._load = Task::ready(());
        self.loading = false;
    }

    fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = Arc::new(items);
        self.filter(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.chosen = 0;
        match self.mode {
            Mode::Lines => self.find_lines(query, cx),
            Mode::Folders if is_path(&query) => {
                self.stop_loading();
                self.set_items(items::typed_folders(&query), cx);
            }
            Mode::Folders if !items::are_projects(&self.items) => self.load(cx),
            _ => self.filter(cx),
        }
    }

    fn find_lines(&mut self, query: String, cx: &mut Context<Self>) {
        if query.chars().count() < 2 {
            self.stop_loading();
            return self.set_items(Vec::new(), cx);
        }
        let (root, executor) = (self.root.clone(), cx.background_executor().clone());
        self.load_from(cx, async move {
            executor.timer(SEARCH_AFTER).await;
            executor.spawn(async move { items::lines(&root, &query) }).await
        });
    }

    /// Whether the items are what was typed already, as lines and folders by their path are, or nothing was.
    fn is_found(&self, query: &str) -> bool {
        match self.mode {
            Mode::Lines => true,
            Mode::Folders => is_path(query) || query.is_empty(),
            _ => query.is_empty(),
        }
    }

    /// Shows the items that match the query.
    fn filter(&mut self, cx: &mut Context<Self>) {
        let (query, items) = (self.query(cx), self.items.clone());
        if self.is_found(&query) {
            self._filter = Task::ready(());
            let offered = if matches!(self.mode, Mode::Everything) { self.offered } else { items.len() };
            return self.show((0..offered).collect(), cx);
        }
        let matching = cx.background_spawn(async move {
            let named = items.iter().map(|item| Named {
                name: &item.title,
                place: &item.detail,
                // What a command or a session is called counts before what a file is.
                first: !matches!(item.act, Act::OpenFile(..)),
            });
            search::matching(&query, named)
        });
        self._filter = cx.spawn(async move |this, cx| {
            let matching = matching.await;
            let _ = this.update(cx, |this, cx| this.show(matching, cx));
        });
    }

    fn show(&mut self, mut items: Vec<usize>, cx: &mut Context<Self>) {
        items.truncate(MOST_SHOWN);
        // What was found is in the order of how well it matches, and no longer of its kind.
        let is_found = self.is_found(&self.query(cx));
        let mut last = None;
        self.list = Vec::new();
        for (place, item) in items.iter().enumerate() {
            let group = if is_found { self.items[*item].group } else { "Best matches" };
            if last.replace(group) != Some(group) {
                self.list.push(Row::Title(group));
            }
            self.list.push(Row::Item(place));
        }
        self.shown = items;
        self.go_to(self.chosen.min(self.shown.len().saturating_sub(1)), cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            self.go_to((self.chosen as isize + by).rem_euclid(self.shown.len() as isize) as usize, cx);
        }
    }

    /// Chooses a row and brings it into view, the first one with the title over it.
    fn go_to(&mut self, chosen: usize, cx: &mut Context<Self>) {
        self.chosen = chosen;
        let row = self.list.iter().position(|row| matches!(row, Row::Item(place) if *place == chosen)).unwrap_or(0);
        self.scroll.scroll_to_item(if chosen == 0 { 0 } else { row }, ScrollStrategy::Nearest);
        self.look_soon(cx);
        cx.notify();
    }

    /// Looks at what is behind the chosen row, once it stays chosen.
    fn look_soon(&mut self, cx: &mut Context<Self>) {
        let act = self.chosen().map(|item| item.act.clone());
        if act == self.looks_at {
            return;
        }
        let window = self.window;
        self._look = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOKS_AFTER).await;
            let Some(looked_at) = act.clone() else { return };
            let looking =
                window.update(cx, |_, window, cx| this.update(cx, |_, cx| Glimpse::at(&looked_at, window, cx)));
            let Ok(Ok(looking)) = looking else { return };
            let glimpse = looking.await;
            let _ = this.update(cx, |this, cx| {
                (this.glimpse, this.looks_at) = (glimpse, act);
                cx.notify();
            });
        });
    }

    fn chosen(&self) -> Option<&Item> {
        self.shown.get(self.chosen).and_then(|index| self.items.get(*index))
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.island.update(cx, |island, cx| island.close(window, cx));
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Mode::Text { act, .. } = &self.mode {
            let (act, text) = (act.clone(), self.query(cx));
            self.close(window, cx);
            return window.defer(cx, move |window, cx| act(text, window, cx));
        }
        if let Some(act) = self.chosen().map(|item| item.act.clone()) {
            self.act(act, window, cx);
        }
    }

    /// Gives the chosen agent its first answer if that lets it go on, and goes to anything else.
    fn let_go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.asks_yes_or_no(cx) {
            Some(pane) => {
                self.close(window, cx);
                request(Request::Reply { pane, answer: 1 }, cx);
            }
            None => self.choose(window, cx),
        }
    }

    /// The chosen agent, if it asks whether to go on.
    fn asks_yes_or_no(&self, cx: &App) -> Option<PaneId> {
        let Some(Act::Pane(pane)) = self.chosen().map(|item| &item.act) else { return None };
        agents::ask_of(state(cx).panes.get(pane)?).filter(|ask| ask.is_yes_or_no()).map(|_| *pane)
    }

    /// Goes on from the chosen folder in a path that is being typed, as Tab does in a shell.
    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = match self.chosen().map(|item| &item.act) {
            Some(Act::OpenSession(folder)) if is_path(&self.query(cx)) => folder,
            _ => return,
        };
        let path = format!("{}/", paths::short(folder).trim_end_matches('/'));
        self.input.update(cx, |input, cx| input.set_value(path, window, cx));
        self.typed(cx);
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        // First, so a command finds the keyboard where the user had it.
        self.close(window, cx);
        let pane = self.beside;
        match act {
            Act::Command(index) => {
                window.defer(cx, move |window, cx| window.dispatch_action((COMMANDS[index].action)(), cx));
            }
            Act::Theme(name) => choose_theme(&name, cx),
            Act::Pane(pane) => windows::go_to(pane, cx),
            Act::Session(session) => windows::go_to_session(session, cx),
            Act::OpenFile(path, line) => windows::open(Request::open(&path, line, pane), cx),
            Act::OpenSession(path) => windows::open(Request::open_session(path), cx),
            Act::Run(name) => {
                let cwd = self.folder(cx);
                let run = match self.mode {
                    Mode::Runs { debug: true } => {
                        let action = Debugging::Start { name: Some(name), command: Vec::new() };
                        Request::Debug { cwd, pane: None, action }
                    }
                    _ => Request::Run { name, cwd },
                };
                request(run, cx);
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match (event.keystroke.key.as_str(), event.keystroke.modifiers.control) {
            ("down", _) | ("n", true) => self.step(1, cx),
            ("up", _) | ("p", true) => self.step(-1, cx),
            ("tab", false) => self.complete(window, cx),
            ("escape", _) if self.query(cx).is_empty() || matches!(self.mode, Mode::Text { .. }) => {
                self.close(window, cx)
            }
            ("escape", _) => {
                self.input.update(cx, |input, cx| input.set_value("", window, cx));
                self.typed(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tones = *cx.tones();
        let place = match self.list[index] {
            Row::Item(place) => place,
            Row::Title(title) => {
                let title =
                    div().h(ROW).px(px(12.0)).pt(px(11.0)).text_size(px(12.0)).text_color(tones.ink.faint).child(title);
                return title.font_weight(FontWeight::MEDIUM).into_any_element();
            }
        };
        let item = &self.items[self.shown[place]];
        // Choosing a folder that is a session goes there.
        let is_session =
            matches!(&item.act, Act::OpenSession(folder) if state(cx).sessions.iter().any(|it| it.root == *folder));
        let note = item.note.clone().or_else(|| is_session.then(|| "open".into()));
        let mark = match item.state {
            Some(state) => div().px(px(3.5)).child(agents::light(state, cx)).into_any_element(),
            None => Icon::new(item.icon).size(px(15.0)).into_any_element(),
        };
        let letters = HighlightStyle {
            color: Some(tones.asks.ink),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let title = StyledText::new(item.title.clone());
        let title = title.with_highlights(self.letters(&item.title, cx).into_iter().map(|range| (range, letters)));
        let chosen = tones.shine.opacity(if tones.dark { 0.2 } else { 0.0 });
        let light = linear_gradient(90.0, linear_color_stop(chosen, 0.0), linear_color_stop(chosen.opacity(0.3), 1.0));
        h_flex()
            .id(index)
            .h(ROW)
            .w_full()
            .px(px(12.0))
            .gap(px(11.0))
            .rounded(px(10.0))
            .text_color(tones.ink.soft)
            .when(place == self.chosen, |row| if tones.dark { row.bg(light) } else { row.bg(tones.select) })
            .child(mark)
            .child(
                div()
                    .flex_none()
                    .max_w(relative(if item.detail.is_empty() { 0.8 } else { 0.62 }))
                    .truncate()
                    .text_color(tones.ink.text)
                    .child(title),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(tones.ink.faint).child(item.detail.clone()))
            .children(note.map(|note| div().flex_none().text_color(tones.ink.faint).child(note)))
            .children(item.chord.as_ref().map(|chord| keys(chord, cx)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.chosen != place {
                    this.chosen = place;
                    this.look_soon(cx);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.chosen = place;
                this.choose(window, cx);
            }))
            .into_any_element()
    }

    /// The letters of a title that make it match.
    fn letters(&self, title: &str, cx: &App) -> Vec<std::ops::Range<usize>> {
        let query = self.query(cx);
        if self.is_found(&query) {
            return Vec::new();
        }
        let mut letters: Vec<_> = query.split_whitespace().flat_map(|word| search::letters_of(word, title)).collect();
        letters.sort_by_key(|letter| letter.start);
        letters.dedup();
        letters
    }

    /// What is said where nothing is found.
    fn nothing(&self, cx: &App) -> &'static str {
        match (self.loading, &self.mode) {
            (true, _) => "Looking…",
            (false, Mode::Lines) if self.query(cx).chars().count() < 2 => "Type what to find",
            (false, Mode::Runs { .. }) => "Nothing to run was found in this project",
            _ => "Nothing is called that",
        }
    }
}

impl Mode {
    fn prompt(&self) -> SharedString {
        let words = match self {
            Self::Everything => "Find an agent, a command or a file",
            Self::Files => "Go to a file",
            Self::Lines => "Find in files, as text or a pattern",
            Self::Places { title, .. } => title,
            Self::Text { title, .. } => title,
            Self::Folders => "New session: a project's name, or a path",
            Self::Runs { debug: false } => "Run",
            Self::Runs { debug: true } => "Debug",
            Self::Themes => "Choose a theme",
        };
        words.to_owned().into()
    }
}

impl Render for Find {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tones = *cx.tones();
        let asks = matches!(self.mode, Mode::Text { .. });
        let view = window.viewport_size();
        let width = px(WIDTH).min(view.width - px(80.0));
        let height = HEIGHT.min(view.height - BOX - px(30.0));
        let icon = if asks { IconName::Pencil } else { IconName::Search };
        let first = h_flex()
            .h(BOX)
            .px(px(19.0))
            .gap(px(6.0))
            .text_color(tones.ink.faint)
            .child(Icon::new(icon).size(px(16.0)))
            .child(Input::new(&self.input).appearance(false).text_size(px(16.0)).text_color(tones.ink.text));
        let glimpse = (width >= WITH_GLIMPSE).then(|| self.chosen().cloned()).flatten();
        let found = (!asks).then(|| {
            let list = if self.list.is_empty() {
                div()
                    .flex_1()
                    .p_6()
                    .text_center()
                    .text_color(tones.ink.faint)
                    .child(self.nothing(cx))
                    .into_any_element()
            } else {
                let list = rows("found", self.list.len(), cx, |this, index, cx| this.render_row(index, cx));
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(7.0))
                    .pb(px(7.0))
                    .child(list.size_full().track_scroll(&self.scroll))
                    .into_any_element()
            };
            h_flex()
                .h(height)
                .items_start()
                .border_t_1()
                .border_color(tones.line)
                .child(list)
                .children(glimpse.map(|item| self.render_glimpse(&item, cx)))
        });
        v_flex().key_context(ISLAND).capture_key_down(cx.listener(Self::key)).w(width).child(first).children(found)
    }
}

fn is_path(query: &str) -> bool {
    query.starts_with(['/', '~'])
}

/// Writes the chosen theme into `config.toml`, whose change puts it on.
fn choose_theme(name: &str, cx: &mut App) {
    let path = paths::config();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| config::TEMPLATE.to_owned());
    let light = theme::is_light(cx.global::<Config>(), name);
    let saved = text.parse::<toml_edit::DocumentMut>().map_err(anyhow::Error::from).and_then(|mut document| {
        document["window"][if light { "light-theme" } else { "theme" }] = toml_edit::value(name);
        document["window"]["appearance"] = toml_edit::value(if light { "light" } else { "dark" });
        Ok(paths::write(&path, document.to_string())?)
    });
    if let Err(error) = saved {
        fail(format!("The theme is not saved: {error:#}"), cx);
    }
}
