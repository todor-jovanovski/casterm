//! The files pane: the project's folders and files, with what git says changed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use casterm_git::{ChangeKind, Repo};
use casterm_proto::{PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::hub::Hub;
use crate::window::theme::ActiveTones;

pub struct FilesPane {
    pane: PaneId,
    hub: Entity<Hub>,
    root: PathBuf,
    open: BTreeSet<PathBuf>,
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
/// Folders no one opens, which are left out.
const HIDDEN: [&str; 3] = [".git", ".DS_Store", "node_modules"];

impl FilesPane {
    pub fn new(pane: PaneId, root: PathBuf, hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let this = cx.entity().downgrade();
        let watch = crate::watch::watch(vec![root.clone()], Duration::from_millis(400), cx, move |_, cx| {
            let _ = this.update(cx, |this, cx| this.refresh(cx));
        });
        let mut files = Self {
            pane,
            hub,
            root,
            open: BTreeSet::new(),
            rows: Vec::new(),
            changed: HashMap::new(),
            touched: HashSet::new(),
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _watch: watch,
            _status: Task::ready(()),
        };
        files.refresh(cx);
        files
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

    fn act(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.selected = Some(path.to_owned());
        if path.is_dir() {
            if !self.open.remove(path) {
                self.open.insert(path.to_owned());
            }
            return self.refresh(cx);
        }
        let target = path.to_string_lossy().into_owned();
        let request = Request::Open { target, line: None, pane: Some(self.pane), cwd: None };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.rows.iter().position(|row| Some(&row.path) == self.selected.as_ref());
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

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[index];
        let path = row.path.clone();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let change = self.changed.get(&path).copied();
        let color = match change {
            Some(ChangeKind::Added | ChangeKind::Untracked) => cx.theme().success,
            Some(ChangeKind::Deleted | ChangeKind::Conflicted) => cx.theme().danger,
            Some(_) => cx.theme().warning,
            None if self.touched.contains(&path) => cx.theme().warning.opacity(0.85),
            None => cx.theme().foreground,
        };
        let icon = match (row.folder, self.open.contains(&path)) {
            (true, true) => IconName::FolderOpen,
            (true, false) => IconName::Folder,
            _ => IconName::File,
        };
        let (hub, folder) =
            (self.hub.clone(), if row.folder { path.clone() } else { path.parent().unwrap_or(&path).into() });
        let copied = path.clone();
        h_flex()
            .id(index)
            .h(ROW)
            .w_full()
            .pl(px(10.0 + 14.0 * row.depth as f32))
            .pr_2()
            .gap_1p5()
            .cursor_pointer()
            .text_color(color)
            .when(self.selected.as_ref() == Some(&path), |it| it.bg(cx.theme().list_active))
            .hover(|it| it.bg(cx.tones().raised.opacity(0.6)))
            .child(Icon::new(icon).xsmall().text_color(if row.folder { cx.theme().primary } else { cx.tones().faint }))
            .child(div().flex_1().truncate().child(name))
            .children(change.map(|change| div().text_xs().child(change.letter())))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.act(&path, cx);
            }))
            .context_menu(move |menu, _, _| {
                let (hub, folder, copied) = (hub.clone(), folder.clone(), copied.clone());
                let shown = copied.clone();
                menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string_lossy().into_owned()));
                }))
                .item(PopupMenuItem::new("Terminal here").on_click(move |_, _, cx| {
                    let open = casterm_proto::request::Open { cwd: Some(folder.clone()), ..Default::default() };
                    let request = Request::NewTab { session: None, name: None, pane: None, open };
                    hub.update(cx, |hub, cx| hub.request(request, cx));
                }))
                .item(PopupMenuItem::new("Show in the Finder").on_click(move |_, _, cx| cx.reveal_path(&shown)))
            })
    }
}

impl Focusable for FilesPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FilesPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "files",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|index| this.render_row(index, cx)).collect::<Vec<_>>()
            }),
        );
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(list.size_full().py_2().track_scroll(&self.scroll))
    }
}
