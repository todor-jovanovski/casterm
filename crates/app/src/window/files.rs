//! The files in their sidebar: the folders and files of the project the user is in, with what git says changed. Each
//! project keeps the folders that were opened in it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::iter::once;
use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_git::{ChangeKind, Repo};
use casterm_proto::request::Open;
use casterm_proto::{PaneId, Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;

use super::hub::request;
use super::sidebar::ASIDE;
use super::theme::ActiveTones;
use super::windows;
use crate::search::is_project;
use crate::ui::{Looks, icon_button, rows};

/// What the files are of, as the window has it.
#[derive(PartialEq)]
pub struct Shown {
    pub root: PathBuf,
    /// The pane the user is in, beside which files open.
    pub beside: PaneId,
    /// The file in that pane.
    pub file: Option<PathBuf>,
}

pub struct Files {
    /// Nothing while nobody sees them.
    shown: Option<Shown>,
    /// The project they were of last, and the folders that are open in it and in others.
    root: PathBuf,
    open: BTreeSet<PathBuf>,
    others: HashMap<PathBuf, BTreeSet<PathBuf>>,
    /// A folder to show once its project is there.
    wanted: Option<PathBuf>,
    rows: Vec<Row>,
    changed: HashMap<PathBuf, ChangeKind>,
    /// Folders that hold something changed.
    touched: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _watch: Task<()>,
    _status: Task<()>,
}

struct Row {
    path: PathBuf,
    depth: usize,
    folder: bool,
}

const ROW: Pixels = px(26.0);
const SETTLES: Duration = Duration::from_millis(400);
/// Folders no one opens, which are left out.
const HIDDEN: [&str; 3] = [".git", ".DS_Store", "node_modules"];

impl Files {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: None,
            root: PathBuf::new(),
            open: BTreeSet::new(),
            others: HashMap::new(),
            wanted: None,
            rows: Vec::new(),
            changed: HashMap::new(),
            touched: HashSet::new(),
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _watch: Task::ready(()),
            _status: Task::ready(()),
        }
    }

    /// Shows the files of the project the user is in now, or rests while nobody sees any.
    pub fn show(&mut self, shown: Option<Shown>, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        let before = std::mem::replace(&mut self.shown, shown);
        let Some(shown) = &self.shown else {
            self._watch = Task::ready(());
            return;
        };
        let file = |shown: &Shown| shown.file.clone().filter(|file| file.starts_with(&shown.root));
        // The one the user goes to is the one they are at here too.
        if let Some(file) =
            file(shown).filter(|file| before.as_ref().and_then(|before| before.file.as_ref()) != Some(file))
        {
            self.selected = Some(file);
        }
        if before.is_some_and(|before| before.root == shown.root) {
            return cx.notify();
        }
        if self.root != shown.root {
            let open = self.others.remove(&shown.root).unwrap_or_default();
            let root = std::mem::replace(&mut self.root, shown.root.clone());
            self.others.insert(root, std::mem::replace(&mut self.open, open));
            (self.changed, self.touched) = (HashMap::new(), HashSet::new());
        }
        self.watch(cx);
        self.refresh(cx);
        self.go_to_wanted(cx);
    }

    /// Opens the way to a folder and shows it, once its project is the one that shows.
    pub fn reveal(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.wanted = Some(folder);
        if self.shown.is_some() {
            self.go_to_wanted(cx);
        }
    }

    fn go_to_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.wanted.take_if(|folder| folder.starts_with(&self.root)) else { return };
        self.open.extend(folder.ancestors().take_while(|it| *it != self.root).map(Path::to_owned));
        self.selected = Some(folder);
        self.open_changed(cx);
        if let Some(at) = self.at() {
            self.scroll.scroll_to_item(at, ScrollStrategy::Center);
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let changed = move |cx: &mut App| drop(this.update(cx, |this, cx| this.refresh(cx)));
        self._watch = if is_project(&self.root) {
            crate::watch::project(&self.root, SETTLES, cx, changed)
        } else {
            // In all of the user's home something changes all the time.
            crate::watch::listings(once(&self.root).chain(&self.open), SETTLES, cx, changed)
        };
    }

    /// Lists the folders again after one was opened or closed.
    fn open_changed(&mut self, cx: &mut Context<Self>) {
        if !is_project(&self.root) {
            self.watch(cx);
        }
        self.refresh(cx);
    }

    /// The row the user is at.
    fn at(&self) -> Option<usize> {
        self.rows.iter().position(|row| Some(&row.path) == self.selected.as_ref())
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        let root = self.root.clone();
        self.list(&root, 0);
        cx.notify();
        let status = cx.background_spawn(async move {
            let repo = Repo::at(&root).ok()?;
            let changes = repo.status().ok()?.changes;
            Some(
                changes
                    .into_iter()
                    .filter_map(|it| Some((repo.root.join(&it.path), it.unstaged.or(it.staged)?)))
                    .collect(),
            )
        });
        self._status = cx.spawn(async move |this, cx| {
            let changed: HashMap<PathBuf, ChangeKind> = status.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.touched = changed.keys().flat_map(|path| path.ancestors().skip(1)).map(Into::into).collect();
                this.changed = changed;
                cx.notify();
            });
        });
    }

    fn list(&mut self, folder: &Path, depth: usize) {
        let mut entries: Vec<(bool, PathBuf)> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !HIDDEN.contains(&entry.file_name().to_string_lossy().as_ref()))
            .map(|entry| (!entry.path().is_dir(), entry.path()))
            .collect();
        entries.sort_by_key(|(file, path)| (*file, path.file_name().map(|name| name.to_string_lossy().to_lowercase())));
        for (file, path) in entries {
            let open = !file && self.open.contains(&path);
            self.rows.push(Row { path: path.clone(), depth, folder: !file });
            if open {
                self.list(&path, depth + 1);
            }
        }
    }

    fn beside(&self) -> Option<PaneId> {
        self.shown.as_ref().map(|shown| shown.beside)
    }

    fn act(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.selected = Some(path.to_owned());
        if path.is_dir() {
            if !self.open.remove(path) {
                self.open.insert(path.to_owned());
            }
            return self.open_changed(cx);
        }
        windows::open(Request::open(path, None, self.beside()), cx);
        // It may open in the pane the user is in already.
        cx.emit(DismissEvent);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.at();
        let step = |by: isize| {
            let next = at.map_or(0, |at| at.saturating_add_signed(by).min(self.rows.len().saturating_sub(1)));
            self.rows.get(next).map(|row| (next, row.path.clone()))
        };
        let folder = at.map(|at| &self.rows[at]).filter(|row| row.folder);
        match event.keystroke.key.as_str() {
            "down" | "up" => {
                if let Some((next, path)) = step(if event.keystroke.key == "down" { 1 } else { -1 }) {
                    self.selected = Some(path);
                    self.scroll.scroll_to_item(next, ScrollStrategy::Center);
                }
            }
            "right" if folder.is_some_and(|row| !self.open.contains(&row.path)) => self.act_on_selected(cx),
            "left" if folder.is_some_and(|row| self.open.contains(&row.path)) => self.act_on_selected(cx),
            "left" => {
                let parent = self.selected.as_ref().and_then(|path| path.parent()).map(Path::to_owned);
                self.selected = parent.filter(|parent| *parent != self.root).or(self.selected.take());
            }
            "enter" => self.act_on_selected(cx),
            "escape" => cx.emit(DismissEvent),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn act_on_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.selected.clone() {
            self.act(&path, cx);
        }
    }

    /// The words over the files, and what can be done with all of them.
    pub fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = cx.tones();
        let folder = paths::short(&self.root);
        let folder = folder.rsplit('/').next().unwrap_or(&folder).to_owned();
        let close = icon_button("fold", IconName::ListChevronsDownUp, "Close every folder");
        let close = close.disabled(self.open.is_empty()).on_click(cx.listener(|this, _, _, cx| {
            this.open.clear();
            this.open_changed(cx);
        }));
        h_flex()
            .h(px(28.0))
            .pl(px(9.0))
            .gap_2()
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(tones.ink.text).child("Files"))
            .child(div().flex_1().min_w_0().truncate().text_color(tones.cool.faint).child(folder))
            .child(close)
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[index];
        let path = row.path.clone();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let change = self.changed.get(&path).copied();
        let color = match change {
            Some(ChangeKind::Added | ChangeKind::Untracked) => cx.theme().success,
            Some(ChangeKind::Deleted | ChangeKind::Conflicted) => cx.theme().danger,
            Some(_) => cx.theme().blue,
            None if self.touched.contains(&path) => cx.theme().blue.opacity(0.85),
            None => cx.tones().cool.text,
        };
        let faint = cx.tones().cool.faint;
        let fold = if self.open.contains(&path) { IconName::ChevronDown } else { IconName::ChevronRight };
        let icon = match (row.folder, self.open.contains(&path)) {
            (true, true) => IconName::FolderOpen,
            (true, false) => IconName::Folder,
            _ => IconName::File,
        };
        let folder = if row.folder { path.clone() } else { path.parent().unwrap_or(&path).into() };
        let is_chosen = self.selected.as_ref() == Some(&path);
        let (own, beside) = (path.clone(), self.beside());
        h_flex()
            .id(index)
            .h(ROW)
            .w_full()
            .rounded(px(8.0))
            .pl(px(6.0 + 14.0 * row.depth as f32))
            .pr_2()
            .gap_1p5()
            .choice(is_chosen, cx)
            .text_color(color)
            .child(
                div()
                    .flex_none()
                    .w(px(11.0))
                    .children(row.folder.then(|| Icon::new(fold).size(px(11.0)).text_color(faint))),
            )
            .child(Icon::new(icon).xsmall().text_color(faint))
            .child(div().flex_1().truncate().child(name))
            .children(change.map(|change| div().text_xs().child(change.letter())))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.act(&path, cx);
            }))
            .context_menu(move |menu, _, _| {
                let (folder, copied, shown) = (folder.clone(), own.clone(), own.clone());
                menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string_lossy().into_owned()));
                }))
                .item(PopupMenuItem::new("Terminal here").on_click(move |_, _, cx| {
                    request(Request::new_tab(beside, Open { cwd: Some(folder.clone()), ..Open::default() }), cx);
                }))
                .item(PopupMenuItem::new("Show in the Finder").on_click(move |_, _, cx| cx.reveal_path(&shown)))
            })
    }
}

/// The keyboard goes back to the pane the user is in.
impl EventEmitter<DismissEvent> for Files {}

impl Focusable for Files {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = rows("files", self.rows.len(), cx, |this, index, cx| this.render_row(index, cx));
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(list.size_full().px(px(ASIDE)).py(px(ASIDE)).track_scroll(&self.scroll))
    }
}
