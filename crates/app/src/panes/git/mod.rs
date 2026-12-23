//! The git pane: changes to stage and commit by file, hunk or line, and the history as a graph.
//!
//! Every git command runs beside the window, one at a time, and the pane reads everything again after it.

mod changes;
mod diff;
mod history;
mod refs;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use casterm_git::{ChangeKind, Commit, GraphRow, Refs, Repo, Status, graph};
use casterm_proto::PaneId;
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use crate::panes::InLight;
use crate::panes::patch::Patch;
use crate::ui::{Looks, Pill, bar, icon_button, pill};
use crate::window::commands::SendToAgent;
use crate::window::hub::{ask_for_text, fail, tell};
use crate::window::island::{Note, ask_which};
use crate::window::theme::ActiveTones;

pub struct GitPane {
    pane: PaneId,
    repo: Repo,
    status: Status,
    /// How many lines each file has more and less than in the last commit.
    counts: HashMap<String, (usize, usize)>,
    history: History,
    view: View,
    patch: Patch,
    /// The selected change: its path, and whether it is the staged side.
    selected: Option<(String, bool)>,
    /// The commit that is looked at.
    commit: Option<Commit>,
    message: Entity<TextareaState>,
    amend: bool,
    search: Entity<InputState>,
    /// What git is doing now, for the toolbar.
    busy: Option<SharedString>,
    /// Whether something changed since everything was read, which waits until somebody looks.
    stale: bool,
    /// Whether there is no room for the branches beside everything else.
    narrow: bool,
    focus: FocusHandle,
    commit_scroll: UniformListScrollHandle,
    _watch: Task<()>,
    _load: Task<()>,
    _diff: Task<()>,
    _run: Task<()>,
    _subscriptions: [Subscription; 4],
}

/// A commit that is still being written.
#[derive(Default)]
pub struct Draft {
    message: String,
    amend: bool,
}

/// The commits and what points at them.
#[derive(Default)]
struct History {
    refs: Refs,
    commits: Vec<Commit>,
    graph: Vec<GraphRow>,
    /// What it was read for: where every ref stood, and what was searched. While that holds, so does the rest.
    read_for: (String, String, String),
}

impl History {
    fn read(repo: &Repo, read_for: (String, String, String)) -> Result<Self> {
        let (heads, _, search) = &read_for;
        let (refs, commits) = (repo.refs(heads)?, repo.log(COMMITS, search)?);
        Ok(Self { refs, graph: graph(&commits), commits, read_for })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Changes,
    History,
}

const COMMITS: usize = 2000;
const SETTLES: Duration = Duration::from_millis(500);
const NARROW: Pixels = px(860.0);

impl GitPane {
    pub fn new(
        pane: PaneId,
        root: PathBuf,
        draft: Draft,
        light: InLight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let watch = crate::watch::project(&root, SETTLES, cx, move |cx| {
            let _ = this.update(cx, |this, cx| {
                this.stale = true;
                cx.notify();
            });
        });
        let message = cx.new(|cx| {
            let message = TextareaState::new(window, cx).auto_grow(3, 10).default_value(draft.message);
            message.placeholder("What this commit does (⌘↩ commits)")
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search messages"));
        let patch = Patch::new(light, cx);
        let subscriptions = [
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.load(cx);
                }
            }),
            cx.subscribe_in(&message, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { secondary: true, .. }) {
                    this.commit(false, window, cx);
                }
            }),
            // Its buttons follow what is selected in it.
            cx.observe(&patch.view, |_, _, cx| cx.notify()),
            cx.subscribe(&patch.view, Self::diff_event),
        ];
        let mut pane = Self {
            pane,
            repo: Repo { root },
            status: Status::default(),
            counts: HashMap::new(),
            history: History::default(),
            view: View::Changes,
            patch,
            selected: None,
            commit: None,
            message,
            amend: draft.amend,
            search,
            busy: None,
            stale: false,
            narrow: false,
            focus: cx.focus_handle(),
            commit_scroll: UniformListScrollHandle::new(),
            _watch: watch,
            _load: Task::ready(()),
            _diff: Task::ready(()),
            _run: Task::ready(()),
            _subscriptions: subscriptions,
        };
        pane.load(cx);
        pane
    }

    /// The commit the user has begun to write.
    pub fn draft(&self, cx: &App) -> Option<Draft> {
        let message = self.message.read(cx).value().to_string();
        (!message.is_empty()).then_some(Draft { message, amend: self.amend })
    }

    /// Reads what changed, and the history when it moved.
    fn load(&mut self, cx: &mut Context<Self>) {
        let (repo, search) = (self.repo.clone(), self.search.read(cx).value().trim().to_owned());
        let known = self.history.read_for.clone();
        let loading = cx.background_spawn(async move {
            let status = repo.status()?;
            let read_for = (repo.heads()?, status.head.clone(), search);
            let history = (read_for != known).then(|| History::read(&repo, read_for)).transpose()?;
            anyhow::Ok((status, repo.counts(), history))
        });
        self._load = cx.spawn(async move |this, cx| {
            let loaded = loading.await;
            let _ = this.update(cx, |this, cx| match loaded {
                Ok((status, counts, history)) => {
                    (this.status, this.counts) = (status, counts);
                    this.history = history.unwrap_or(std::mem::take(&mut this.history));
                    this.keep_selection(cx);
                    cx.notify();
                }
                Err(error) => fail(format!("{error:#}"), cx),
            });
        });
    }

    /// Runs a git command beside the window and reads everything again.
    fn run(
        &mut self,
        doing: impl Into<SharedString>,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repo) -> Result<()> + Send + 'static,
    ) {
        self.run_then(doing, cx, work, |_, _| {});
    }

    /// Runs a git command as [`run`](Self::run) does, and goes on once it worked.
    fn run_then(
        &mut self,
        doing: impl Into<SharedString>,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repo) -> Result<()> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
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
                match done {
                    Ok(()) => then(this, cx),
                    Err(error) => fail(format!("{error:#}"), cx),
                }
                this.load(cx);
                cx.notify();
            });
        });
    }

    /// Runs git with some arguments, as [`run`](Self::run) does.
    fn git(&mut self, doing: impl Into<SharedString>, arguments: &[&str], cx: &mut Context<Self>) {
        let arguments: Vec<String> = arguments.iter().map(|&argument| argument.to_owned()).collect();
        self.run(doing, cx, move |repo| repo.run(&arguments.iter().map(String::as_str).collect::<Vec<_>>()).map(drop));
    }

    /// Runs a git command the user has to agree to first.
    fn run_if_sure(
        &mut self,
        question: String,
        detail: &'static str,
        yes: &'static [&'static str; 1],
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repo) -> Result<()> + Send + 'static,
    ) {
        let answer = ask_which(question, detail, yes, window, cx);
        cx.spawn(async move |this, cx| {
            if answer.await.is_some() {
                let _ = this.update(cx, |this, cx| this.run(yes[0], cx, work));
            }
        })
        .detach();
    }

    fn show_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.clear_diff(cx);
        self.keep_selection(cx);
        cx.notify();
    }

    fn new_branch(at: String, cx: &mut Context<Self>) {
        let this = cx.entity();
        ask_for_text("The new branch's name", "", cx, move |name, _, cx| {
            if !name.is_empty() {
                this.update(cx, |this, cx| this.git("Branching", &["switch", "-c", &name, &at], cx));
            }
        });
    }

    fn stash(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity();
        ask_for_text("What the stash holds", "", cx, move |message, _, cx| {
            this.update(cx, |this, cx| this.run("Stashing", cx, move |repo| repo.stash(&message)));
        });
    }

    fn push(&mut self, cx: &mut Context<Self>) {
        self.run_then(
            "Pushing",
            cx,
            |repo| repo.push(false),
            |this, cx| {
                let branch = this.status.branch.as_deref().unwrap_or("The commits");
                tell(Note::done(format!("Pushed {branch}")), cx);
            },
        );
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let tab = |name: &'static str, view: View, count: usize| {
            h_flex()
                .id(name)
                .h(px(26.0))
                .px(px(10.0))
                .gap(px(5.0))
                .rounded(px(7.0))
                .text_color(if self.view == view { tones.ink.text } else { tones.ink.soft })
                .choice(self.view == view, cx)
                .child(name)
                .children((count > 0).then(|| div().text_color(tones.ink.faint).child(count.to_string())))
                .on_click(cx.listener(move |this, _, _, cx| this.show_view(view, cx)))
        };
        let with = |name: &str, count: usize| if count > 0 { format!("{name} {count}") } else { name.to_owned() };
        bar()
            .child(tab("Changes", View::Changes, self.status.changes.len()))
            .child(tab("History", View::History, 0))
            .child(div().flex_1())
            .children(self.busy.clone().map(|doing| div().px_2().truncate().text_color(tones.ink.faint).child(doing)))
            .child(
                icon_button("branch", IconName::GitBranchPlus, "New branch")
                    .on_click(cx.listener(|_, _, _, cx| Self::new_branch("HEAD".into(), cx))),
            )
            .child(
                icon_button("stash", IconName::Archive, "Stash").on_click(cx.listener(|this, _, _, cx| this.stash(cx))),
            )
            .child(
                icon_button("fetch", IconName::RefreshCw, "Fetch")
                    .on_click(cx.listener(|this, _, _, cx| this.git("Fetching", &["fetch", "--all", "--prune"], cx))),
            )
            .child(
                pill("pull", with("Pull", self.status.behind), Pill::Soft)
                    .on_click(cx.listener(|this, _, _, cx| this.git("Pulling", &["pull"], cx))),
            )
            .child(
                pill("push", with("Push", self.status.ahead), Pill::Soft)
                    .on_click(cx.listener(|this, _, _, cx| this.push(cx))),
            )
    }

    /// What git is in the middle of, with the ways out of it.
    fn render_operation(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let operation = self.status.operation?;
        let conflicted = |change: &&casterm_git::Change| change.unstaged == Some(ChangeKind::Conflicted);
        let words = match self.status.changes.iter().filter(conflicted).count() {
            0 => format!("{operation:?}: ready to go on"),
            count => format!("{operation:?}: {count} conflicted, to be settled and staged"),
        };
        let finish = |name: &'static str, abort: bool| {
            Button::new(name).xsmall().label(name).on_click(cx.listener(move |this, _, _, cx| {
                this.run(name, cx, move |repo| repo.finish(operation, abort));
            }))
        };
        Some(
            h_flex()
                .flex_none()
                .px_3()
                .py_1()
                .gap_2()
                .bg(cx.theme().warning.opacity(0.14))
                .child(div().flex_1().child(words))
                .child(finish("Continue", false))
                .child(finish("Abort", true)),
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
        if std::mem::take(&mut self.stale) {
            self.load(cx);
        }
        let content = match self.view {
            View::Changes => self.render_changes(cx).into_any_element(),
            View::History => self.render_history(cx).into_any_element(),
        };
        let refs = (!self.narrow && self.view == View::History).then(|| self.render_refs(cx));
        let this = cx.weak_entity();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .text_sm()
            .on_action(cx.listener(|this, _: &SendToAgent, _, cx| this.patch.tell_agent(this.pane, cx)))
            .on_prepaint(move |bounds, _, cx| {
                let narrow = bounds.size.width < NARROW;
                let _ = this.update(cx, |this, cx| {
                    if this.narrow != narrow {
                        this.narrow = narrow;
                        cx.notify();
                    }
                });
            })
            .child(self.render_toolbar(cx))
            .children(self.render_operation(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .children(refs)
                    .child(div().flex_1().min_w_0().h_full().child(content)),
            )
    }
}
