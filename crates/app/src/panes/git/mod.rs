//! The git pane: changes to stage and commit by file, hunk or line, and the history as a graph.
//!
//! Every git command runs beside the window, one at a time, and the pane reads everything again after it.

mod changes;
mod diff;
mod history;
mod refs;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use casterm_git::{Commit, CommitFile, FileDiff, GraphRow, Refs, Repo, Status, graph, parse_diff};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::hub::{Hub, HubEvent};

pub struct GitPane {
    hub: Entity<Hub>,
    repo: Repo,
    status: Status,
    refs: Refs,
    commits: Vec<Commit>,
    graph: Vec<GraphRow>,
    view: View,
    /// The files the diff is of, the selected one first where only one is shown.
    diff: Vec<FileDiff>,
    /// The selected change: its path, and whether it is the staged side.
    selected: Option<(String, bool)>,
    /// Lines chosen to stage alone, as hunk and line.
    lines: std::collections::BTreeSet<(usize, usize)>,
    commit: Option<Shown>,
    message: Entity<TextareaState>,
    amend: bool,
    search: Entity<InputState>,
    /// What git is doing now, for the toolbar.
    busy: Option<SharedString>,
    focus: FocusHandle,
    commit_scroll: UniformListScrollHandle,
    _watch: Task<()>,
    _load: Task<()>,
    _diff: Task<()>,
    _run: Task<()>,
    _search: Subscription,
}

/// The commit that is looked at.
struct Shown {
    commit: Commit,
    message: String,
    files: Vec<CommitFile>,
    file: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Changes,
    History,
}

const COMMITS: usize = 2000;

struct Loaded {
    status: Status,
    refs: Refs,
    commits: Vec<Commit>,
}

impl GitPane {
    pub fn new(root: PathBuf, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.entity().downgrade();
        let watch = crate::watch::watch(vec![root.clone()], Duration::from_millis(500), cx, move |changed, cx| {
            // Git's own lock files come and go with every command, this pane's too.
            if changed.iter().any(|path| path.extension().is_none_or(|ending| ending != "lock")) {
                let _ = this.update(cx, |this, cx| this.load(cx));
            }
        });
        let message = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).placeholder("What this commit does"));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search messages"));
        let searched = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.load(cx);
            }
        });
        let mut pane = Self {
            hub,
            repo: Repo { root },
            status: Status::default(),
            refs: Refs::default(),
            commits: Vec::new(),
            graph: Vec::new(),
            view: View::Changes,
            diff: Vec::new(),
            selected: None,
            lines: Default::default(),
            commit: None,
            message,
            amend: false,
            search,
            busy: None,
            focus: cx.focus_handle(),
            commit_scroll: UniformListScrollHandle::new(),
            _watch: watch,
            _load: Task::ready(()),
            _diff: Task::ready(()),
            _run: Task::ready(()),
            _search: searched,
        };
        pane.load(cx);
        pane
    }

    /// Reads everything again.
    fn load(&mut self, cx: &mut Context<Self>) {
        let (repo, search) = (self.repo.clone(), self.search.read(cx).value().trim().to_owned());
        let loading = cx.background_spawn(async move {
            Ok::<_, anyhow::Error>(Loaded {
                status: repo.status()?,
                refs: repo.refs()?,
                commits: repo.log(COMMITS, None, &search)?,
            })
        });
        self._load = cx.spawn(async move |this, cx| {
            let loaded = loading.await;
            let _ = this.update(cx, |this, cx| match loaded {
                Ok(loaded) => {
                    this.graph = graph(&loaded.commits);
                    (this.status, this.refs, this.commits) = (loaded.status, loaded.refs, loaded.commits);
                    this.keep_selection(cx);
                    cx.notify();
                }
                Err(error) => this.fail(&error, cx),
            });
        });
    }

    fn fail(&self, error: &anyhow::Error, cx: &mut Context<Self>) {
        let words = format!("{error:#}");
        self.hub.update(cx, |_, cx| cx.emit(HubEvent::Failed(words)));
    }

    /// Runs a git command beside the window and reads everything again.
    fn run(
        &mut self,
        doing: impl Into<SharedString>,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repo) -> Result<()> + Send + 'static,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(doing.into());
        cx.notify();
        let repo = self.repo.clone();
        let running = cx.background_spawn(async move { work(&repo) });
        self._run = cx.spawn(async move |this, cx| {
            let done = running.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if let Err(error) = done {
                    this.fail(&error, cx);
                }
                this.load(cx);
                cx.notify();
            });
        });
    }

    /// Runs a git command the user has to agree to first.
    fn run_if_sure(
        &mut self,
        question: String,
        detail: &str,
        yes: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repo) -> Result<()> + Send + 'static,
    ) {
        let answer = window.prompt(PromptLevel::Warning, &question, Some(detail), &[yes, "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.run("Working", cx, work));
            }
        })
        .detach();
    }

    fn show_diff(&mut self, cx: &mut Context<Self>, read: impl FnOnce(&Repo) -> Result<String> + Send + 'static) {
        let repo = self.repo.clone();
        let reading = cx.background_spawn(async move { read(&repo).map(|diff| parse_diff(&diff)) });
        self._diff = cx.spawn(async move |this, cx| {
            let diff = reading.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.lines.clear();
                this.diff = diff;
                cx.notify();
            });
        });
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = |count: usize| if count > 0 { format!(" {count}") } else { String::new() };
        let button = |name: &'static str, icon: IconName, label: String| {
            Button::new(name).ghost().small().icon(Icon::new(icon)).label(label)
        };
        let tab = |name: &'static str, view: View, label: String| {
            Button::new(name)
                .small()
                .map(|it| if self.view == view { it.secondary() } else { it.ghost() })
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view = view;
                    this.diff.clear();
                    this.keep_selection(cx);
                    cx.notify();
                }))
        };
        h_flex()
            .flex_none()
            .h(px(40.0))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(tab("changes", View::Changes, format!("Changes{}", count(self.status.changes.len()))))
            .child(tab("history", View::History, "History".into()))
            .child(div().flex_1())
            .children(
                self.busy
                    .clone()
                    .map(|doing| div().px_2().text_xs().text_color(cx.theme().muted_foreground).child(doing)),
            )
            .child(button("fetch", IconName::RefreshCw, "Fetch".into()).on_click(cx.listener(|this, _, _, cx| {
                this.run("Fetching", cx, |repo| repo.run(&["fetch", "--all", "--prune"]).map(drop));
            })))
            .child(
                button("pull", IconName::ArrowDownToLine, format!("Pull{}", count(self.status.behind))).on_click(
                    cx.listener(|this, _, _, cx| this.run("Pulling", cx, |repo| repo.run(&["pull"]).map(drop))),
                ),
            )
            .child(
                button("push", IconName::ArrowUpFromLine, format!("Push{}", count(self.status.ahead)))
                    .on_click(cx.listener(|this, _, _, cx| this.run("Pushing", cx, |repo| repo.push(false)))),
            )
            .child(button("stash", IconName::Archive, "Stash".into()).on_click(cx.listener(|_, _, window, cx| {
                let this = cx.entity();
                crate::window::ask_for_text(
                    "What the stash holds".into(),
                    String::new(),
                    window,
                    cx,
                    move |message, _, cx| {
                        this.update(cx, |this, cx| this.run("Stashing", cx, move |repo| repo.stash(&message)));
                    },
                );
            })))
            .child(button("branch", IconName::GitBranchPlus, "Branch".into()).on_click(cx.listener(
                |this, _, window, cx| {
                    this.new_branch("HEAD".into(), window, cx);
                },
            )))
    }

    fn new_branch(&mut self, at: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        crate::window::ask_for_text("The new branch's name".into(), String::new(), window, cx, move |name, _, cx| {
            if !name.is_empty() {
                let at = at.clone();
                this.update(cx, |this, cx| {
                    this.run("Branching", cx, move |repo| repo.run(&["switch", "-c", &name, &at]).map(drop));
                });
            }
        });
    }

    /// What git is in the middle of, with the ways out of it.
    fn render_operation(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let operation = self.status.operation?;
        let conflicts =
            self.status.changes.iter().filter(|it| it.unstaged == Some(casterm_git::ChangeKind::Conflicted)).count();
        let words = match conflicts {
            0 => format!("{operation:?}: ready to go on"),
            count => format!("{operation:?}: {count} conflicted, to be settled in the editor and staged"),
        };
        Some(
            h_flex()
                .flex_none()
                .px_3()
                .py_1()
                .gap_2()
                .bg(cx.theme().warning.opacity(0.14))
                .child(div().flex_1().child(words))
                .child(Button::new("go-on").xsmall().label("Continue").on_click(cx.listener(move |this, _, _, cx| {
                    this.run("Continuing", cx, move |repo| repo.finish(operation, false));
                })))
                .child(Button::new("abort").xsmall().label("Abort").on_click(cx.listener(move |this, _, _, cx| {
                    this.run("Aborting", cx, move |repo| repo.finish(operation, true));
                }))),
        )
    }
}

impl Focusable for GitPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GitPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.view {
            View::Changes => self.render_changes(cx).into_any_element(),
            View::History => self.render_history(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .text_sm()
            .child(self.render_toolbar(cx))
            .children(self.render_operation(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.render_refs(cx))
                    .child(div().flex_1().min_w_0().h_full().child(content)),
            )
    }
}
