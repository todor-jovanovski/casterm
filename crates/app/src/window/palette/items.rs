//! What the palette can find: commands, panes, files, folders, runs and themes, each with what choosing it does.

use std::path::{Path, PathBuf};

use casterm_proto::request::Kind;
use casterm_proto::{PaneId, State, paths};
use gpui_kit::assets::IconName;
use gpui_kit::*;
use serde_json::Value;

use super::super::commands::{self, COMMANDS};
use super::super::config::Config;
use super::super::theme;
use crate::panes::{self, TOOLS};
use crate::search::{self, Place};

/// What choosing an item does.
#[derive(Clone, Debug)]
pub enum Act {
    Command(usize),
    Focus(PaneId),
    OpenFile(PathBuf, Option<u32>),
    OpenSession(PathBuf),
    Cast(Kind),
    Run(String),
    Theme(String),
}

#[derive(Clone)]
pub struct Item {
    pub icon: IconName,
    pub title: SharedString,
    pub detail: SharedString,
    pub chord: Option<Keystroke>,
    /// A word at the row's end.
    pub note: Option<&'static str>,
    pub act: Act,
}

impl Item {
    fn new(icon: IconName, title: impl Into<SharedString>, act: Act) -> Self {
        Self { icon, title: title.into(), detail: SharedString::default(), chord: None, note: None, act }
    }

    fn detail(self, detail: impl Into<SharedString>) -> Self {
        Self { detail: detail.into(), ..self }
    }

    fn chord(self, chord: Option<Keystroke>) -> Self {
        Self { chord, ..self }
    }
}

pub fn commands(window: &Window) -> impl Iterator<Item = Item> + '_ {
    COMMANDS.iter().enumerate().filter(|(_, command)| command.name != "palette").map(|(index, command)| {
        Item::new(IconName::Command, command.title, Act::Command(index)).chord(commands::chord(command, window))
    })
}

/// The panes of every session but one, those that wait for the user first.
pub fn panes(state: &State, but: Option<PaneId>) -> Vec<Item> {
    let waiting = state.waiting();
    let of_sessions = state.sessions.iter().flat_map(|session| {
        session.panes().into_iter().filter(|id| Some(*id) != but).map(move |id| (id, &session.name))
    });
    let mut found: Vec<_> = of_sessions
        .map(|(id, session)| {
            let pane = &state.panes[&id];
            let title = match &pane.agent {
                Some(agent) => format!("{} · {}", agent.name, pane.title),
                None => pane.title.clone(),
            };
            let item = Item::new(panes::icon(&pane.content), title, Act::Focus(id)).detail(session.clone());
            (waiting.iter().position(|waiting| *waiting == id).unwrap_or(usize::MAX), item)
        })
        .collect();
    found.sort_by_key(|(place, _)| *place);
    found.into_iter().map(|(_, item)| item).collect()
}

pub fn tools() -> Vec<Item> {
    let letter = |tool: &panes::Tool| Keystroke { key: tool.letter.to_string(), ..Keystroke::default() };
    TOOLS.iter().map(|tool| Item::new(tool.icon, tool.name, Act::Cast(tool.kind)).chord(Some(letter(tool)))).collect()
}

pub fn files(root: &Path) -> Vec<Item> {
    let files = search::files(root).into_iter().map(|path| {
        let folder = path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
        Item::new(IconName::File, name(&path), Act::OpenFile(root.join(path), None)).detail(folder)
    });
    files.collect()
}

pub fn lines(root: &Path, query: &str) -> Vec<Item> {
    places(&search::lines(root, query), root)
}

pub fn places(places: &[Place], root: &Path) -> Vec<Item> {
    let item = |Place { path, line, text }: &Place| {
        let shown = path.strip_prefix(root).unwrap_or(path).display();
        let act = Act::OpenFile(path.clone(), Some(*line));
        Item::new(IconName::TextSearch, text.clone(), act).detail(format!("{shown}:{line}"))
    };
    places.iter().map(item).collect()
}

/// Projects beside those of the open sessions, and those in the usual places for them.
pub fn projects(open: &State) -> impl FnOnce() -> Vec<Item> + use<> {
    let beside = open.sessions.iter().filter_map(|session| session.root.parent().map(Path::to_owned));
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
        folders.insert(0, path);
    }
    folders.into_iter().map(folder).collect()
}

fn subfolders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(|path| path.is_dir())
}

fn folder(folder: PathBuf) -> Item {
    let title = folder.file_name().map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned());
    let within = folder.parent().map(paths::short).unwrap_or_default();
    Item::new(IconName::FolderOpen, title, Act::OpenSession(folder)).detail(within)
}

/// The run configurations the daemon answered with.
pub fn runs(answer: &Value) -> Vec<Item> {
    let runs = answer["runs"].as_array().into_iter().flatten().filter_map(|run| {
        let (name, command) = (run["name"].as_str()?.to_owned(), run["command"].as_str().unwrap_or_default());
        let running = run["pane"].is_u64();
        let icon = if running { IconName::RotateCcw } else { IconName::Play };
        let item = Item::new(icon, name.clone(), Act::Run(name)).detail(command.to_owned());
        Some(Item { note: running.then_some("running"), ..item })
    });
    runs.collect()
}

pub fn themes(config: &Config) -> Vec<Item> {
    let themes = theme::all(config).into_iter();
    themes.map(|theme| Item::new(IconName::Palette, theme.name.clone(), Act::Theme(theme.name))).collect()
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
