//! One box to find and do anything: commands, sessions, files, text, runs and themes.

mod items;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use casterm_proto::request::Open;
use casterm_proto::{PaneId, Request, Side, paths};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, kbd::Kbd};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use self::items::{Act, Item};
use super::commands::{COMMANDS, PALETTE};
use super::config::{self, Config};
use super::hub::{TakesText, ask, fail, request, state};
use super::theme::{self, ActiveTones};
use super::windows;
use crate::panes::TOOLS;
use crate::search::{self, Named, Place};
use crate::ui::{backdrop, card, rows};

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
    /// Opens something beside the pane by one letter.
    Cast,
    Folders,
    Runs {
        debug: bool,
    },
    Themes,
}

pub struct Palette {
    mode: Mode,
    input: Entity<InputState>,
    items: Arc<Vec<Item>>,
    /// The items that match, the best first.
    shown: Vec<usize>,
    selected: usize,
    scroll: UniformListScrollHandle,
    /// The project's folder.
    root: PathBuf,
    /// The pane the user came from.
    beside: Option<PaneId>,
    loading: bool,
    _load: Task<()>,
    _filter: Task<()>,
    _events: Subscription,
}

impl EventEmitter<DismissEvent> for Palette {}

const WIDTH: Pixels = px(680.0);
const ROW: Pixels = px(34.0);
const ROWS: usize = 12;
/// Matches to show at most; the rest only grows the list nobody scrolls.
const MOST_SHOWN: usize = 200;
const SEARCH_AFTER: Duration = Duration::from_millis(120);

impl Palette {
    /// A palette for the project at a root, over the pane the user is in.
    pub fn new(mode: Mode, root: PathBuf, beside: Option<PaneId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let given = match &mode {
            Mode::Text { text, .. } => text.clone(),
            _ => String::new(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(mode.prompt()).default_value(given));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.typed(window, cx),
            InputEvent::PressEnter { .. } => this.choose(window, cx),
            _ => {}
        });
        let mut palette = Self {
            mode,
            input,
            items: Arc::default(),
            shown: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            root,
            beside,
            loading: false,
            _load: Task::ready(()),
            _filter: Task::ready(()),
            _events: events,
        };
        palette.load(cx);
        palette
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (state, root) = (state(cx), self.root.clone());
        match &self.mode {
            Mode::Everything => {
                let panes = items::panes(&state, self.beside).into_iter();
                let known: Vec<Item> = panes.chain(items::commands(cx)).collect();
                self.set_items(known.clone(), cx);
                self.load_with(cx, move || known.into_iter().chain(items::files(&root)).collect());
            }
            Mode::Files => self.load_with(cx, move || items::files(&root)),
            Mode::Folders => self.load_with(cx, items::projects(&state)),
            Mode::Cast => self.set_items(items::tools(), cx),
            Mode::Themes => self.set_items(items::themes(cx.global::<Config>()), cx),
            Mode::Places { places, .. } => self.set_items(items::places(places, &root), cx),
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

    fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = Arc::new(items);
        self.filter(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        match self.mode {
            Mode::Lines => self.find_lines(query, cx),
            Mode::Cast => {
                let tool = TOOLS.iter().find(|tool| query.eq_ignore_ascii_case(&tool.letter.to_string()));
                match tool {
                    Some(tool) => self.act(Act::Cast(tool.kind), window, cx),
                    None => self.filter(cx),
                }
            }
            Mode::Folders if is_path(&query) => self.set_items(items::typed_folders(&query), cx),
            Mode::Folders if query.is_empty() => self.load(cx),
            _ => self.filter(cx),
        }
    }

    fn find_lines(&mut self, query: String, cx: &mut Context<Self>) {
        if query.chars().count() < 2 {
            self._load = Task::ready(());
            self.loading = false;
            return self.set_items(Vec::new(), cx);
        }
        let (root, executor) = (self.root.clone(), cx.background_executor().clone());
        self.load_from(cx, async move {
            executor.timer(SEARCH_AFTER).await;
            executor.spawn(async move { items::lines(&root, &query) }).await
        });
    }

    /// Shows the items that match the query, which lines and typed folders were found by in the first place.
    fn filter(&mut self, cx: &mut Context<Self>) {
        let (query, items) = (self.query(cx), self.items.clone());
        let found = match self.mode {
            Mode::Lines => true,
            Mode::Folders => is_path(&query) || query.is_empty(),
            _ => query.is_empty(),
        };
        if found {
            self._filter = Task::ready(());
            return self.show((0..items.len()).collect(), cx);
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
        self.shown = items;
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            self.selected = (self.selected as isize + by).rem_euclid(self.shown.len() as isize) as usize;
            self.scroll.scroll_to_item(self.selected, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Mode::Text { act, .. } = &self.mode {
            let (act, text) = (act.clone(), self.query(cx));
            cx.emit(DismissEvent);
            return window.defer(cx, move |window, cx| act(text, window, cx));
        }
        if let Some(act) = self.chosen() {
            self.act(act, window, cx);
        }
    }

    fn chosen(&self) -> Option<Act> {
        let item = self.shown.get(self.selected).and_then(|index| self.items.get(*index))?;
        Some(item.act.clone())
    }

    /// Goes on from the chosen folder in a path that is being typed, as Tab does in a shell.
    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Act::OpenSession(folder)) = self.chosen().filter(|_| is_path(&self.query(cx))) {
            let path = format!("{}/", paths::short(&folder).trim_end_matches('/'));
            self.input.update(cx, |input, cx| input.set_value(path, window, cx));
            self.typed(window, cx);
        }
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        // First, so a command finds the focus where the user had it.
        cx.emit(DismissEvent);
        let pane = self.beside;
        let wanted = match act {
            Act::Command(index) => {
                return window.defer(cx, move |window, cx| window.dispatch_action((COMMANDS[index].action)(), cx));
            }
            Act::Theme(name) => return choose_theme(&name, cx),
            Act::Focus(pane) => return windows::go_to(pane, cx),
            Act::OpenFile(path, line) => return windows::open(Request::open(&path, line, pane), cx),
            Act::OpenSession(path) => return windows::open(Request::open_session(path), cx),
            Act::Cast(kind) => {
                Request::Split { pane, side: Side::Right, open: Open { kind: Some(kind), ..Open::default() } }
            }
            Act::Run(name) => {
                Request::Run { name, cwd: self.folder(cx), debug: matches!(self.mode, Mode::Runs { debug: true }) }
            }
        };
        request(wanted, cx);
    }

    fn render_row(&self, place: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = &self.items[self.shown[place]];
        h_flex()
            .id(place)
            .h(ROW)
            .w(WIDTH - px(18.0))
            .mx_2()
            .px_2()
            .gap_2()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .when(place == self.selected, |row| row.bg(cx.theme().list_active))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != place {
                    this.selected = place;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = place;
                this.choose(window, cx);
            }))
            .child(Icon::new(item.icon).small().text_color(cx.theme().muted_foreground))
            .child(div().flex_none().max_w(relative(0.7)).truncate().child(item.title.clone()))
            .child(div().flex_1().truncate().text_xs().text_color(cx.tones().ink.faint).child(item.detail.clone()))
            .children(item.note.map(|note| div().text_xs().text_color(cx.theme().muted_foreground).child(note)))
            .children(item.chord.clone().map(Kbd::new))
    }

    /// What is said where nothing is found.
    fn nothing(&self, cx: &App) -> &'static str {
        match (self.loading, &self.mode) {
            (true, _) => "Looking…",
            (false, Mode::Lines) if self.query(cx).chars().count() < 2 => "Type what to find",
            (false, Mode::Runs { .. }) => "Nothing to run was found in this project",
            _ => "Nothing matches",
        }
    }
}

impl Mode {
    fn prompt(&self) -> SharedString {
        let words = match self {
            Self::Everything => "Find a command, a session or a file",
            Self::Files => "Go to file",
            Self::Lines => "Find in files, as text or a pattern",
            Self::Places { title, .. } => title,
            Self::Text { title, .. } => title,
            Self::Cast => "Open beside this pane: press a letter",
            Self::Folders => "Open a folder as a session: a project's name, or a path",
            Self::Runs { debug: false } => "Run",
            Self::Runs { debug: true } => "Debug",
            Self::Themes => "Choose a theme",
        };
        words.to_owned().into()
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.shown.len();
        let asks = matches!(self.mode, Mode::Text { .. });
        let nothing = (count == 0 && !asks)
            .then(|| div().px_4().py_3().text_color(cx.theme().muted_foreground).child(self.nothing(cx)));
        let list = rows("found", count, cx, |this, place, cx| this.render_row(place, cx));
        backdrop("palette", cx)
            .key_context(PALETTE)
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match (event.keystroke.key.as_str(), event.keystroke.modifiers.control) {
                    ("down", _) | ("n", true) => this.step(1, cx),
                    ("up", _) | ("p", true) => this.step(-1, cx),
                    ("tab", false) => this.complete(window, cx),
                    ("escape", _) => cx.emit(DismissEvent),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                card(cx)
                    .absolute()
                    .top(px(96.0))
                    .left(relative(0.5))
                    .ml(-WIDTH / 2.0)
                    .w(WIDTH)
                    .child(div().px_3().py_2().child(Input::new(&self.input).large().appearance(false)))
                    .when(!asks, |panel| panel.child(div().h(px(1.0)).bg(cx.theme().border)))
                    .children(nothing)
                    .when(count > 0, |panel| {
                        let list = list.h(ROW * count.min(ROWS) as f32).track_scroll(&self.scroll);
                        panel.child(div().py_2().child(list))
                    }),
            )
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
