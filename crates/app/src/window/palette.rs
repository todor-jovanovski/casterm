//! One box to find and do anything: commands, sessions, files, text, runs and themes.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use casterm_proto::request::{Kind, Open};
use casterm_proto::{PaneId, Request, Side, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, kbd::Kbd, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::commands::COMMANDS;
use super::config::Config;
use super::hub::Hub;
use super::theme::{self, ActiveTones};
use crate::{fuzzy, panes, search};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Everything,
    Files,
    Text,
    /// Opens something beside the pane by one letter.
    Cast,
    Folders,
    Runs { debug: bool },
    Themes,
    RenameTab,
    RenameSession,
}

/// What choosing an item does.
#[derive(Clone, Debug)]
enum Act {
    Command(usize),
    Focus(PaneId),
    OpenFile(PathBuf, Option<u32>),
    OpenSession(PathBuf),
    Cast(Kind),
    Run(String),
    Theme(String),
}

#[derive(Clone)]
struct Item {
    icon: IconName,
    title: SharedString,
    detail: SharedString,
    chord: Option<Keystroke>,
    /// A word at the row's end.
    note: Option<&'static str>,
    act: Act,
}

pub struct Palette {
    mode: Mode,
    hub: Entity<Hub>,
    input: Entity<InputState>,
    items: Arc<Vec<Item>>,
    /// The items that match, the best first.
    shown: Vec<usize>,
    selected: usize,
    scroll: UniformListScrollHandle,
    root: PathBuf,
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

const CASTS: [(char, Kind, IconName, &str); 8] = [
    ('t', Kind::Terminal, IconName::SquareTerminal, "Terminal"),
    ('f', Kind::Files, IconName::Folder, "Files"),
    ('g', Kind::Git, IconName::GitBranch, "Git"),
    ('b', Kind::Board, IconName::SquareKanban, "Board"),
    ('n', Kind::Notes, IconName::NotebookPen, "Notes"),
    ('c', Kind::Canvas, IconName::PencilRuler, "Canvas"),
    ('w', Kind::Browser, IconName::Globe, "Web browser"),
    ('d', Kind::Debug, IconName::Bug, "Debugger"),
];

impl Palette {
    pub fn new(mode: Mode, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = &hub.read(cx).state;
        let beside = state.focused();
        let session = state.active();
        let root = session.map_or_else(paths::user_home, |session| session.root.clone());
        let tab = session.and_then(|session| session.tab(session.active_tab));
        let named = match mode {
            Mode::RenameTab => tab.and_then(|tab| tab.name.clone()).unwrap_or_default(),
            Mode::RenameSession => session.map(|session| session.name.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(mode.prompt()).default_value(named));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.typed(window, cx),
            InputEvent::PressEnter { .. } => this.choose(window, cx),
            _ => {}
        });
        let mut palette = Self {
            mode,
            hub,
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
        palette.load(window, cx);
        palette
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        match &self.mode {
            Mode::Everything => {
                items.extend(self.panes(cx));
                items.extend(commands(window));
                self.load_files(items.clone(), cx);
            }
            Mode::Files => self.load_files(Vec::new(), cx),
            Mode::Cast => items.extend(CASTS.map(|(letter, kind, icon, name)| Item {
                icon,
                title: name.into(),
                detail: SharedString::default(),
                chord: Some(Keystroke { key: letter.to_string(), ..Keystroke::default() }),
                note: None,
                act: Act::Cast(kind),
            })),
            Mode::Folders => self.load_folders(cx),
            Mode::Runs { .. } => self.load_runs(cx),
            Mode::Themes => {
                let config = cx.global::<Config>();
                items.extend(theme::all(config).into_iter().map(|theme| Item {
                    icon: IconName::Palette,
                    title: theme.name.clone().into(),
                    detail: SharedString::default(),
                    chord: None,
                    note: None,
                    act: Act::Theme(theme.name),
                }));
            }
            Mode::Text | Mode::RenameTab | Mode::RenameSession => {}
        }
        self.set_items(items, cx);
    }

    /// The sessions and their panes, the ones that wait for the user first.
    fn panes(&self, cx: &App) -> Vec<Item> {
        let state = &self.hub.read(cx).state;
        let waiting = state.waiting();
        let mut found = Vec::new();
        for session in &state.sessions {
            for id in session.panes().into_iter().filter(|id| Some(*id) != self.beside) {
                let Some(pane) = state.panes.get(&id) else { continue };
                let agent = pane.agent.as_ref().map(|agent| format!("{} · ", agent.name)).unwrap_or_default();
                let place = waiting.iter().position(|waiting| *waiting == id).unwrap_or(usize::MAX);
                let item = Item {
                    icon: panes::icon(&pane.content),
                    title: format!("{agent}{}", pane.title).into(),
                    detail: session.name.clone().into(),
                    chord: None,
                    note: None,
                    act: Act::Focus(id),
                };
                found.push((place, item));
            }
        }
        found.sort_by_key(|(place, _)| *place);
        found.into_iter().map(|(_, item)| item).collect()
    }

    fn load_files(&mut self, before: Vec<Item>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.load_with(cx, move || {
            let files = search::files(&root).into_iter().map(|path| Item {
                icon: IconName::File,
                title: path.file_name().unwrap_or_default().to_string_lossy().into_owned().into(),
                detail: path.parent().map(|folder| folder.display().to_string()).unwrap_or_default().into(),
                chord: None,
                note: None,
                act: Act::OpenFile(root.join(path), None),
            });
            before.into_iter().chain(files).collect()
        });
    }

    /// Projects near the open ones, and those in the usual place for them.
    fn load_folders(&mut self, cx: &mut Context<Self>) {
        let mut places: Vec<PathBuf> =
            self.hub.read(cx).state.sessions.iter().filter_map(|it| it.root.parent().map(Into::into)).collect();
        places.extend(["projects", "Projects", "code", "dev", "src"].map(|name| paths::user_home().join(name)));
        places.sort();
        places.dedup();
        self.load_with(cx, move || {
            let mut folders: Vec<PathBuf> = places.iter().flat_map(|place| repositories(place, 3)).collect();
            folders.sort();
            folders.dedup();
            folders.into_iter().map(|folder| folder_item(&folder)).collect()
        });
    }

    fn load_with(&mut self, cx: &mut Context<Self>, work: impl FnOnce() -> Vec<Item> + Send + 'static) {
        self.loading = true;
        let items = cx.background_spawn(async move { work() });
        self._load = cx.spawn(async move |this, cx| {
            let items = items.await;
            let _ = this.update(cx, |this, cx| this.set_items(items, cx));
        });
    }

    fn load_runs(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let runs = self.hub.update(cx, |hub, _| hub.ask(Request::Runs { cwd: None }));
        self._load = cx.spawn(async move |this, cx| {
            let runs = runs.await.unwrap_or_default();
            let items = runs["runs"].as_array().into_iter().flatten().filter_map(|run| {
                let name = run["name"].as_str()?.to_owned();
                let running = run["pane"].is_u64();
                Some(Item {
                    icon: if running { IconName::RotateCcw } else { IconName::Play },
                    title: name.clone().into(),
                    detail: run["command"].as_str().unwrap_or_default().to_owned().into(),
                    chord: None,
                    note: running.then_some("running"),
                    act: Act::Run(name),
                })
            });
            let items = items.collect();
            let _ = this.update(cx, |this, cx| this.set_items(items, cx));
        });
    }

    fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.loading = false;
        self.items = Arc::new(items);
        self.filter(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        match self.mode {
            Mode::Text => self.search_text(query, cx),
            Mode::Cast => {
                let cast = CASTS.iter().find(|(letter, ..)| query.eq_ignore_ascii_case(&letter.to_string()));
                match cast {
                    Some((_, kind, ..)) => self.act(Act::Cast(*kind), window, cx),
                    None => self.filter(cx),
                }
            }
            Mode::Folders if query.starts_with(['/', '~']) => self.list_typed_folder(&query, cx),
            _ => self.filter(cx),
        }
    }

    fn search_text(&mut self, query: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if query.chars().count() < 2 {
            return self.set_items(Vec::new(), cx);
        }
        self.loading = true;
        self._load = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let search = cx.background_spawn(async move {
                let found = search::lines(&root, &query).into_iter().map(|found| {
                    let path = found.path.strip_prefix(&root).unwrap_or(&found.path).display().to_string();
                    Item {
                        icon: IconName::TextSearch,
                        title: found.text.into(),
                        detail: format!("{path}:{}", found.line).into(),
                        chord: None,
                        note: None,
                        act: Act::OpenFile(found.path, Some(found.line)),
                    }
                });
                found.collect::<Vec<_>>()
            });
            let items = search.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.shown = (0..items.len()).collect();
                this.items = Arc::new(items);
                this.selected = 0;
                cx.notify();
            });
        });
    }

    /// The folders in the folder a typed path is in.
    fn list_typed_folder(&mut self, query: &str, cx: &mut Context<Self>) {
        let typed = paths::expand(query);
        let (folder, start) = if query.ends_with('/') {
            (typed.clone(), String::new())
        } else {
            let start = typed.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
            (typed.parent().map_or_else(|| typed.clone(), Into::into), start)
        };
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut folders: Vec<PathBuf> = entries
            .filter(|path| path.is_dir())
            .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().to_lowercase().starts_with(&start)))
            .collect();
        folders.sort();
        if typed.is_dir() {
            folders.insert(0, typed);
        }
        self.items = Arc::new(folders.iter().map(|folder| folder_item(folder)).collect());
        self.shown = (0..self.items.len()).collect();
        self.selected = 0;
        cx.notify();
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let (query, items) = (self.query(cx), self.items.clone());
        let matching = cx.background_spawn(async move {
            if query.is_empty() {
                return (0..items.len().min(MOST_SHOWN)).collect();
            }
            let mut scored: Vec<(i32, usize)> = items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    let name = fuzzy::score(&query, &item.title);
                    let whole = || fuzzy::score(&query, &format!("{}/{}", item.detail, item.title));
                    // What a command or session is called counts before what a file is.
                    let kind = if matches!(item.act, Act::OpenFile(..)) { 0 } else { 6 };
                    Some((name.map(|name| name + 20 + kind).or_else(whole)?, index))
                })
                .collect();
            scored.sort_by_key(|(score, index)| (std::cmp::Reverse(*score), *index));
            scored.truncate(MOST_SHOWN);
            scored.into_iter().map(|(_, index)| index).collect::<Vec<_>>()
        });
        self._filter = cx.spawn(async move |this, cx| {
            let shown = matching.await;
            let _ = this.update(cx, |this, cx| {
                this.shown = shown;
                this.selected = 0;
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
        });
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            self.selected = (self.selected as isize + by).rem_euclid(self.shown.len() as isize) as usize;
            self.scroll.scroll_to_item(self.selected, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let state = &self.hub.read(cx).state;
        let request = match (&self.mode, state.active()) {
            (Mode::RenameTab, Some(session)) => {
                Some(Request::RenameTab { tab: session.active_tab, name: Some(query) })
            }
            (Mode::RenameSession, Some(session)) if !query.is_empty() => {
                Some(Request::RenameSession { session: session.id, name: query })
            }
            _ => None,
        };
        if let Some(request) = request {
            self.hub.update(cx, |hub, cx| hub.request(request, cx));
            return cx.emit(DismissEvent);
        }
        if let Some(item) = self.shown.get(self.selected).and_then(|index| self.items.get(*index)) {
            self.act(item.act.clone(), window, cx);
        }
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        // First, so a command finds the focus where the user had it.
        cx.emit(DismissEvent);
        let pane = self.beside;
        let request = match act {
            Act::Command(index) => {
                window.defer(cx, move |window, cx| window.dispatch_action((COMMANDS[index].action)(), cx));
                return;
            }
            Act::Theme(name) => return choose_theme(&name),
            Act::Focus(pane) => Request::Focus { pane },
            Act::OpenFile(path, line) => {
                Request::Open { target: path.to_string_lossy().into_owned(), line, pane, cwd: None }
            }
            Act::OpenSession(path) => Request::OpenSession { path, name: None },
            Act::Cast(kind) => {
                Request::Split { pane, side: Side::Right, open: Open { kind: Some(kind), ..Open::default() } }
            }
            Act::Run(name) => Request::Run { name, cwd: None, debug: self.mode == Mode::Runs { debug: true } },
        };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
    }

    fn render_row(&self, place: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = &self.items[self.shown[place]];
        let selected = place == self.selected;
        h_flex()
            .id(place)
            .h(ROW)
            .w(WIDTH - px(18.0))
            .mx_2()
            .px_2()
            .gap_2()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().list_active))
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
            .child(Icon::new(item.icon.clone()).small().text_color(cx.theme().muted_foreground))
            .child(div().flex_none().max_w(relative(0.7)).truncate().child(item.title.clone()))
            .child(div().flex_1().truncate().text_xs().text_color(cx.tones().faint).child(item.detail.clone()))
            .children(item.note.map(|note| div().text_xs().text_color(cx.theme().muted_foreground).child(note)))
            .children(item.chord.clone().map(Kbd::new))
    }
}

impl Mode {
    fn prompt(&self) -> &'static str {
        match self {
            Self::Everything => "Find a command, a session or a file",
            Self::Files => "Go to file",
            Self::Text => "Find in files, as text or a pattern",
            Self::Cast => "Open beside this pane: press a letter",
            Self::Folders => "Open a folder as a session: a project's name, or a path",
            Self::Runs { debug: false } => "Run",
            Self::Runs { debug: true } => "Debug",
            Self::Themes => "Choose a theme",
            Self::RenameTab => "The tab's name; empty to name it after its pane",
            Self::RenameSession => "The session's name",
        }
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.shown.len();
        let height = ROW * count.min(ROWS) as f32;
        let renames = matches!(self.mode, Mode::RenameTab | Mode::RenameSession);
        let nothing = (count == 0 && !renames).then(|| {
            let words = match (self.loading, &self.mode) {
                (true, _) => "Looking…",
                (false, Mode::Text) if self.query(cx).chars().count() < 2 => "Type what to find",
                (false, Mode::Runs { .. }) => "Nothing to run was found in this project",
                _ => "Nothing matches",
            };
            div().px_4().py_3().text_color(cx.theme().muted_foreground).child(words)
        });
        let list = uniform_list("found", count, cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
            range.map(|place| this.render_row(place, cx)).collect::<Vec<_>>()
        }));
        div()
            .id("palette")
            .absolute()
            .inset_0()
            .occlude()
            .bg(cx.theme().overlay)
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match (event.keystroke.key.as_str(), event.keystroke.modifiers.control) {
                    ("down", _) | ("n", true) => this.step(1, cx),
                    ("up", _) | ("p", true) => this.step(-1, cx),
                    ("escape", _) => cx.emit(DismissEvent),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                v_flex()
                    .absolute()
                    .top(px(96.0))
                    .left(relative(0.5))
                    .ml(-WIDTH / 2.0)
                    .w(WIDTH)
                    .rounded(px(14.0))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .shadow_xl()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div().px_3().py_2().child(Input::new(&self.input).large().appearance(false)),
                    )
                    .when(!renames, |panel| panel.child(div().h(px(1.0)).bg(cx.theme().border)))
                    .children(nothing)
                    .when(count > 0, |panel| panel.child(div().py_2().child(list.h(height).track_scroll(&self.scroll)))),
            )
    }
}

fn commands(window: &Window) -> impl Iterator<Item = Item> + '_ {
    COMMANDS.iter().enumerate().filter(|(_, command)| command.name != "palette").map(|(index, command)| Item {
        icon: IconName::Command,
        title: command.title.into(),
        detail: SharedString::default(),
        chord: super::commands::chord(command, window),
        note: None,
        act: Act::Command(index),
    })
}

fn folder_item(folder: &std::path::Path) -> Item {
    Item {
        icon: IconName::FolderOpen,
        title: folder.file_name().map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned()).into(),
        detail: folder.parent().map(paths::short).unwrap_or_default().into(),
        chord: None,
        note: None,
        act: Act::OpenSession(folder.to_owned()),
    }
}

/// The git repositories in a folder, some levels down.
fn repositories(place: &std::path::Path, depth: usize) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(place).into_iter().flatten().flatten().map(|entry| entry.path());
    let folders = entries.filter(|path| path.is_dir()).filter(|path| {
        path.file_name().is_some_and(|name| !name.to_string_lossy().starts_with('.') && name != "node_modules")
    });
    folders
        .flat_map(|folder| {
            if folder.join(".git").exists() || depth == 1 { vec![folder] } else { repositories(&folder, depth - 1) }
        })
        .collect()
}

/// Writes the chosen theme into `config.toml`, whose change puts it on.
fn choose_theme(name: &str) {
    let path = paths::config();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| super::config::TEMPLATE.to_owned());
    let light = Config::load().is_ok_and(|config| theme::is_light(&config, name));
    let mut document: toml_edit::DocumentMut = text.parse().unwrap_or_default();
    document["window"][if light { "light-theme" } else { "theme" }] = toml_edit::value(name);
    document["window"]["appearance"] = toml_edit::value(if light { "light" } else { "dark" });
    if let Err(error) = std::fs::write(&path, document.to_string()) {
        eprintln!("the theme is not saved: {error}");
    }
}
