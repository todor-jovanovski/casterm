//! What can be found: agents, commands, panes, files, folders, runs and themes, each with what choosing it does.

use std::path::{Path, PathBuf};

use casterm_proto::request::Kind;
use casterm_proto::{AgentState, PaneId, SessionId, State, paths};
use gpui_kit::assets::IconName;
use gpui_kit::*;
use serde_json::Value;

use crate::panes::{self, TOOLS};
use crate::search::{self, Place};
use crate::ui::elapsed;
use crate::window::agents;
use crate::window::commands::{self, COMMANDS};
use crate::window::config::Config;
use crate::window::theme;

/// What choosing an item does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Command(usize),
    Pane(PaneId),
    Session(SessionId),
    OpenFile(PathBuf, Option<u32>),
    OpenSession(PathBuf),
    Run(String),
    Theme(String),
}

#[derive(Clone)]
pub struct Item {
    /// What it is one of, as the title over its kind says.
    pub group: &'static str,
    pub icon: IconName,
    /// What its agent does, for which it has a light in place of the icon.
    pub state: Option<AgentState>,
    pub title: SharedString,
    pub detail: SharedString,
    pub chord: Option<Keystroke>,
    /// A word at the row's end.
    pub note: Option<SharedString>,
    pub act: Act,
}

impl Item {
    fn new(group: &'static str, icon: IconName, title: impl Into<SharedString>, act: Act) -> Self {
        let detail = SharedString::default();
        Self { group, icon, state: None, title: title.into(), detail, chord: None, note: None, act }
    }

    fn detail(self, detail: impl Into<SharedString>) -> Self {
        Self { detail: detail.into(), ..self }
    }
}

/// The commands that are shown before anything is typed.
const FIRST: [&str; 7] =
    ["new-terminal", "new-agent", "open-folder", "split-right", "split-down", "open-review", "zoom-pane"];

/// The commands, those that are offered first in a group of their own.
pub fn commands(cx: &App) -> (Vec<Item>, Vec<Item>) {
    let item = |(index, command): (usize, &commands::Command)| {
        let item = Item::new("Do", icon_of(command), command.title, Act::Command(index));
        Item { chord: commands::chord(command, cx), ..item }
    };
    let found = COMMANDS.iter().enumerate().filter(|(_, command)| command.name != "palette");
    let (first, others): (Vec<_>, Vec<_>) = found.partition(|(_, command)| FIRST.contains(&command.name));
    (first.into_iter().map(item).collect(), others.into_iter().map(item).collect())
}

/// A sign for a command: its tool's, or one for what it is about.
fn icon_of(command: &commands::Command) -> IconName {
    let action = (command.action)();
    if let Some(tool) = TOOLS.iter().find(|tool| (tool.command)().partial_eq(&*action) && tool.kind != Kind::Terminal) {
        return tool.icon;
    }
    match command.name {
        "new-terminal" => IconName::SquareTerminal,
        "new-agent" | "next-waiting" | "send-to-agent" => IconName::Bot,
        "open-folder" => IconName::Folder,
        "split-right" | "balance-panes" => IconName::Columns2,
        "split-down" => IconName::Rows2,
        "zoom-pane" => IconName::Maximize2,
        "toggle-sidebar" => IconName::PanelLeft,
        "find" | "find-in-files" => IconName::Search,
        "run" => IconName::Play,
        "debug-run" => IconName::Bug,
        "choose-theme" => IconName::Palette,
        "toggle-remote" => IconName::Smartphone,
        "settings" => IconName::Settings,
        name if name.starts_with("close-") => IconName::X,
        _ => IconName::Command,
    }
}

/// The agents of every session, those that wait for the user first, and what else there is to go to.
pub fn places_to_go(state: &State, here: Option<PaneId>) -> (Vec<Item>, Vec<Item>) {
    let waiting = state.waiting();
    let all = state.sessions.iter().flat_map(|session| session.panes().into_iter().map(move |pane| (pane, session)));
    let others = all.filter(|(pane, _)| Some(*pane) != here);
    let (mut agents, mut panes) = (Vec::new(), Vec::new());
    for (id, session) in others {
        let pane = &state.panes[&id];
        let icon = panes::icon(&pane.content);
        match &pane.agent {
            Some(agent) => {
                let place = waiting.iter().position(|it| *it == id);
                let group = if place.is_some() { "Waiting for you" } else { "Agents" };
                let detail = format!("{} · {}", session.name, agents::words(agent));
                let item = Item::new(group, icon, agents::name(agent), Act::Pane(id)).detail(detail);
                let note = Some(elapsed(agent.since).into());
                agents.push((place.unwrap_or(usize::MAX), Item { state: Some(agent.state), note, ..item }));
            }
            None => {
                panes.push(Item::new("Go to", icon, pane.title.clone(), Act::Pane(id)).detail(session.name.clone()))
            }
        }
    }
    agents.sort_by_key(|(place, _)| *place);
    let own = here.and_then(|pane| state.place(pane)).map(|(session, _)| session);
    let sessions = state.sessions.iter().filter(|session| Some(session.id) != own).map(|session| {
        let item = Item::new("Go to", IconName::Folder, session.name.clone(), Act::Session(session.id));
        item.detail(session.branch.clone().unwrap_or_default())
    });
    panes.extend(sessions);
    (agents.into_iter().map(|(_, item)| item).collect(), panes)
}

pub fn files(root: &Path) -> Vec<Item> {
    let files = search::files(root).into_iter().map(|path| {
        let folder = path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
        Item::new("Files", IconName::File, name(&path), Act::OpenFile(root.join(path), None)).detail(folder)
    });
    files.collect()
}

pub fn lines(root: &Path, query: &str) -> Vec<Item> {
    places(&search::lines(root, query), "Lines", root)
}

pub fn places(places: &[Place], group: &'static str, root: &Path) -> Vec<Item> {
    let item = |Place { path, line, text }: &Place| {
        let shown = path.strip_prefix(root).unwrap_or(path).display();
        let act = Act::OpenFile(path.clone(), Some(*line));
        Item::new(group, IconName::TextSearch, text.clone(), act).detail(format!("{shown}:{line}"))
    };
    places.iter().map(item).collect()
}

/// Whether a folder may be a project's. One that has the user's home in it, or is that, is none: it holds all there is,
/// and the system asks the user before it lets anyone look into some of that.
pub fn is_project(folder: &Path) -> bool {
    !paths::user_home().starts_with(folder)
}

const WITHOUT_PROJECT: &str = "Without a project";

/// The user's home, for who only wants a terminal and has no folder to choose. It comes before the projects.
pub fn home() -> Item {
    let act = Act::OpenSession(paths::user_home());
    Item::new(WITHOUT_PROJECT, IconName::House, "Your home folder", act).detail("~")
}

/// Whether these are the projects with the home before them, and not the folders of a path.
pub fn are_projects(items: &[Item]) -> bool {
    items.first().is_some_and(|item| item.group == WITHOUT_PROJECT)
}

/// Projects beside those of the open sessions, and those in the usual places for them.
pub fn projects(open: &State) -> impl FnOnce() -> Vec<Item> + use<> {
    let roots = open.sessions.iter().map(|session| &session.root).filter(|root| is_project(root));
    let beside = roots.filter_map(|root| root.parent().map(Path::to_owned));
    let usual = ["projects", "Projects", "code", "dev", "src"].map(|name| paths::user_home().join(name));
    let places: Vec<PathBuf> = beside.chain(usual).collect();
    move || {
        // Two of them may be one, where names differ only by case or one links to the other.
        let mut places: Vec<PathBuf> = places.iter().filter_map(|place| place.canonicalize().ok()).collect();
        places.sort();
        places.dedup();
        let mut folders: Vec<PathBuf> = places.iter().flat_map(|place| repositories(place, 3)).collect();
        folders.sort();
        folders.dedup();
        folders.into_iter().map(folder).collect()
    }
}

/// The git repositories in a folder, some levels down, or the folders that far down.
fn repositories(place: &Path, depth: usize) -> Vec<PathBuf> {
    let folders = subfolders(place).filter(|path| !name(path).starts_with('.') && name(path) != "node_modules");
    folders
        .flat_map(|folder| {
            if folder.join(".git").exists() || depth == 1 { vec![folder] } else { repositories(&folder, depth - 1) }
        })
        .collect()
}

/// The folders a path that is being typed may become.
pub fn typed_folders(typed: &str) -> Vec<Item> {
    let path = paths::expand(typed);
    let (within, start) = match path.parent() {
        Some(parent) if !typed.ends_with('/') => (parent, name(&path).to_lowercase()),
        _ => (path.as_path(), String::new()),
    };
    let mut folders: Vec<PathBuf> =
        subfolders(within).filter(|folder| name(folder).to_lowercase().starts_with(&start)).collect();
    folders.sort();
    if path.is_dir() {
        folders.retain(|folder| *folder != path);
        folders.insert(0, path);
    }
    folders.into_iter().map(|path| Item { group: "Folders", ..folder(path) }).collect()
}

fn subfolders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(|path| path.is_dir())
}

fn folder(folder: PathBuf) -> Item {
    let title = folder.file_name().map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned());
    let within = folder.parent().map(paths::short).unwrap_or_default();
    Item::new("Projects", IconName::FolderOpen, title, Act::OpenSession(folder)).detail(within)
}

/// The run configurations the daemon answered with.
pub fn runs(answer: &Value) -> Vec<Item> {
    let runs = answer["runs"].as_array().into_iter().flatten().filter_map(|run| {
        let (name, command) = (run["name"].as_str()?.to_owned(), run["command"].as_str().unwrap_or_default());
        let running = run["pane"].is_u64();
        let icon = if running { IconName::RotateCcw } else { IconName::Play };
        let item = Item::new("Runs", icon, name.clone(), Act::Run(name)).detail(command.to_owned());
        Some(Item { note: running.then(|| "running".into()), ..item })
    });
    runs.collect()
}

pub fn themes(config: &Config) -> Vec<Item> {
    let themes = theme::all(config).into_iter();
    themes
        .map(|theme| {
            let detail = if theme.is_dark() { "dark" } else { "light" };
            Item::new("Themes", IconName::Palette, theme.name.clone(), Act::Theme(theme.name)).detail(detail)
        })
        .collect()
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use casterm_proto::paths;

    use super::{is_project, typed_folders};

    #[test]
    fn a_typed_path_is_there_once_and_first() {
        let place = tempfile::tempdir().unwrap();
        for folder in ["app", "app-Two", "App-one", "other"] {
            std::fs::create_dir(place.path().join(folder)).unwrap();
        }
        let typed = |path: &str| {
            let found = typed_folders(&format!("{}/{path}", place.path().display()));
            found.iter().map(|item| item.title.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(typed("app"), ["app", "App-one", "app-Two"]);
        assert_eq!(typed("ap"), ["App-one", "app", "app-Two"]);
        assert_eq!(typed("app/"), ["app"]);
    }

    #[test]
    fn what_holds_everything_is_no_project() {
        let home = paths::user_home();
        assert!(![&home, home.parent().unwrap(), Path::new("/")].into_iter().any(is_project));
        assert!(is_project(&home.join("projects")) && is_project(Path::new("/elsewhere")));
    }
}
