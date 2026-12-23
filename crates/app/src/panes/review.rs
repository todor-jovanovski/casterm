//! The review pane: everything that changed since a commit, to look through in one go, and to revert by change, by line
//! or by file. An agent that asked for the review is told what the user reverted.

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use casterm_git::{Changed, FileDiff, Reverted, Review, parse_diff};
use casterm_proto::{PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::diff::{Diff, DiffFile, DiffLineRange, DiffMode, DiffSide};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use super::patch::{Patch, count, covered, these_lines};
use crate::ui::{icon_button, nothing};
use crate::window::commands::{NextChange, PreviousChange, RevertLines, SendToAgent, UndoRevert};
use crate::window::hub::{fail, request};
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct ReviewPane {
    pane: PaneId,
    review: Review,
    patch: Patch,
    /// Every change in the files, as file, hunk and lines, which its mark in the gutter counts.
    changes: Vec<(usize, usize, Range<usize>)>,
    /// How often they were read, so that a click on what was there before does nothing.
    reading: usize,
    left_out: Vec<(String, u64)>,
    /// What was reverted here, the last at the end.
    reverted: Vec<Done>,
    /// Why there is nothing to show.
    empty: Option<SharedString>,
    /// Whether files changed since they were read, which waits until somebody looks.
    stale: bool,
    width: Pixels,
    /// How the user wants the diff, which otherwise goes by the room there is.
    mode: Option<DiffMode>,
    focus: FocusHandle,
    _watch: Option<Task<()>>,
    _load: Task<()>,
    _run: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// Something that was reverted, which can be put back.
pub struct Done {
    /// The file, as its repository has it.
    path: String,
    /// The changes that went with it.
    changes: Vec<usize>,
    reverted: Reverted,
}

const SETTLES: Duration = Duration::from_millis(300);
/// Room for the files beside their diff, and for two versions of them side by side.
const WITH_FILES: Pixels = px(820.0);
const SIDE_BY_SIDE: Pixels = px(1400.0);

impl ReviewPane {
    /// A review in which some things were `reverted` before.
    pub fn new(pane: PaneId, review: Review, reverted: Vec<Done>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        // What lies between two commits stays as it is.
        let watch = review.to.is_none().then(|| {
            crate::watch::project(&review.repo.root, SETTLES, cx, move |cx| {
                let _ = this.update(cx, |this, cx| {
                    this.stale = true;
                    cx.notify();
                });
            })
        });
        let (patch, focus) = (Patch::new(cx), cx.focus_handle());
        let subscriptions = [
            // Its buttons follow what is selected in it.
            cx.observe(&patch.view, |_, _, cx| cx.notify()),
            // The keys that scroll are the diff's.
            cx.on_focus(&focus, window, |this, window, cx| this.patch.view.focus_handle(cx).focus(window, cx)),
        ];
        let mut pane = Self {
            pane,
            review,
            patch,
            changes: Vec::new(),
            reading: 0,
            left_out: Vec::new(),
            reverted,
            empty: Some("Reading what changed".into()),
            stale: false,
            width: px(0.0),
            mode: None,
            focus,
            _watch: watch,
            _load: Task::ready(()),
            _run: Task::ready(()),
            _subscriptions: subscriptions,
        };
        pane.load(cx);
        pane
    }

    /// Gives up what can still be put back.
    pub fn leave(&mut self) -> Vec<Done> {
        std::mem::take(&mut self.reverted)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let review = self.review.clone();
        let reading = cx.background_spawn(async move {
            let Changed { diff, left_out } = review.read()?;
            let (shown, files) = (DiffFile::parse(&diff)?, parse_diff(&diff));
            anyhow::ensure!(shown.len() == files.len(), "git's diff is not to be understood");
            anyhow::Ok((shown, files, diff, left_out))
        });
        self._load = cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((shown, files, diff, left_out)) => {
                        this.empty = files.is_empty().then(|| "Nothing is different".into());
                        this.changes = all_changes(&files);
                        this.reading += 1;
                        this.left_out = left_out;
                        this.patch.show(diff, files, shown, cx);
                    }
                    Err(error) => this.empty = Some(format!("{error:#}").into()),
                }
                cx.notify();
            });
        });
    }

    /// Reverts the lines of a file that `chosen` takes, beside the window, and tells the daemon. `changes` are those
    /// that are reverted as a whole.
    fn revert(
        &mut self,
        file: usize,
        changes: Vec<usize>,
        chosen: impl Fn(usize, usize) -> bool + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (review, file) = (self.review.clone(), self.patch.files[file].clone());
        let path = file.path.clone();
        let work = move || review.revert(&file, chosen);
        self.run(work, cx, move |this, reverted, cx| match reverted {
            Ok(reverted) => {
                if reverted.left > 0 {
                    let left = if reverted.left == 1 { "A change" } else { "Some changes" };
                    fail(format!("{left} in {path} could not be reverted: the lines changed since"), cx);
                }
                let changes = if reverted.left == 0 { changes } else { Vec::new() };
                let done = Done { path, changes, reverted };
                this.tell(&done, false, cx);
                this.reverted.push(done);
            }
            Err(error) => fail(format!("{path} is not reverted: {error:#}"), cx),
        });
    }

    fn revert_change(&mut self, index: usize, cx: &mut Context<Self>) {
        let (file, hunk, lines) = self.changes[index].clone();
        self.revert(file, vec![index], move |at, line| at == hunk && lines.contains(&line), cx);
    }

    fn revert_file(&mut self, file: usize, cx: &mut Context<Self>) {
        let of_file = self.changes.iter().enumerate().filter(|(_, (of, ..))| *of == file);
        self.revert(file, of_file.map(|(index, _)| index).collect(), |_, _| true, cx);
    }

    fn revert_lines(&mut self, cx: &mut Context<Self>) {
        let Some((file, range)) = self.patch.selected(cx) else { return };
        let of = self.patch.files[file].clone();
        if count(&of, &range) > 0 {
            self.revert(file, Vec::new(), move |hunk, line| covered(&of, &range)(hunk, line), cx);
        }
    }

    /// Puts back what was reverted last.
    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self.reverted.pop() else { return };
        let work = move || (done.reverted.undo.undo(), done);
        self.run(work, cx, move |this, (undone, done), cx| match undone {
            Ok(()) => this.tell(&done, true, cx),
            Err(error) => fail(format!("{} stays as it is: {error:#}", done.path), cx),
        });
    }

    fn tell(&self, done: &Done, undone: bool, cx: &mut Context<Self>) {
        let (path, changes) = (done.path.clone(), done.reverted.changes);
        request(Request::Reverts { pane: self.pane, path, changes, undone }, cx);
    }

    /// Does something with the files beside the window, after what is still being done, and reads them again.
    fn run<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let before = std::mem::replace(&mut self._run, Task::ready(()));
        self._run = cx.spawn(async move |this, cx| {
            before.await;
            let done = cx.background_spawn(async move { work() }).await;
            let _ = this.update(cx, |this, cx| {
                then(this, done, cx);
                this.load(cx);
                cx.notify();
            });
        });
    }

    /// Opens a file in the editor, at the selected line or at its first change.
    fn open(&self, file: usize, cx: &mut Context<Self>) {
        let of = &self.patch.files[file];
        let selected = self.patch.selected(cx).filter(|(at, range)| *at == file && range.side() == DiffSide::Modified);
        let first = || {
            let (_, hunk, lines) = self.changes.iter().find(|(at, ..)| *at == file)?;
            let before = of.hunks[*hunk].lines[..lines.start].iter().rev().find_map(|line| line.new);
            Some(before.unwrap_or(0) + 1)
        };
        let line = selected.map(|(_, range)| range.start()).or_else(first).map(|line| line as u32);
        let path = self.review.repo.root.join(&of.path);
        windows::open(Request::open(&path, line, Some(self.pane)), cx);
    }

    fn mode(&self) -> DiffMode {
        self.mode.unwrap_or(if self.width >= SIDE_BY_SIDE { DiffMode::Split } else { DiffMode::Unified })
    }

    fn follow_mode(&self, cx: &mut Context<Self>) {
        let mode = self.mode();
        self.patch.view.update(cx, |view, cx| view.set_mode(mode, cx));
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = self.patch.view.read(cx);
        let files = view.files();
        let (added, removed) =
            files.iter().fold((0, 0), |sum, file| (sum.0 + file.additions(), sum.1 + file.deletions()));
        let words = match files.len() {
            1 => "1 file".to_owned(),
            count => format!("{count} files"),
        };
        let left_out = self.left_out.iter().map(|(path, size)| format!("{path} ({} MB)", size >> 20));
        let left_out = left_out.collect::<Vec<_>>().join(", ");
        let split = self.mode() == DiffMode::Split;
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h(px(36.0))
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_none().child(words))
            .child(div().flex_none().text_color(theme.success).child(format!("+{added}")))
            .child(div().flex_none().text_color(theme.danger).child(format!("−{removed}")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.tones().ink.faint)
                    .children((!left_out.is_empty()).then(|| format!("Too large to show: {left_out}"))),
            )
            .child(
                Button::new("undo")
                    .ghost()
                    .small()
                    .icon(IconName::Undo2)
                    .label("Undo")
                    .tooltip("Put back what you reverted last")
                    .disabled(self.reverted.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
            )
            .child(
                icon_button("previous", IconName::ChevronUp, "Previous change")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.go(false, cx))),
            )
            .child(
                icon_button("next", IconName::ChevronDown, "Next change")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.go(true, cx))),
            )
            .child(
                icon_button(
                    "mode",
                    if split { IconName::Rows2 } else { IconName::Columns2 },
                    if split { "One version below the other" } else { "Both versions side by side" },
                )
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mode = Some(if split { DiffMode::Unified } else { DiffMode::Split });
                    this.follow_mode(cx);
                    cx.notify();
                })),
            )
    }

    fn go(&self, next: bool, cx: &mut Context<Self>) {
        let view = &self.patch.view;
        view.update(cx, |view, cx| if next { view.next_change(cx) } else { view.previous_change(cx) });
    }

    fn render_diff(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // A review that ends at a commit goes on showing what was reverted since.
        let done = self.reverted.iter().filter(|_| self.review.to.is_some()).flat_map(|done| &done.changes);
        let gone: HashSet<usize> = done.copied().collect();
        let changes = self.changes.iter().enumerate();
        let markers = changes.filter_map(|(index, (file, hunk, lines))| {
            let words = if gone.contains(&index) { "Reverted" } else { "Revert this change" };
            Some(self.patch.marker(index, *file, *hunk, lines.start, cx)?.with_label(words))
        });
        let selected: Option<(SharedString, DiffLineRange, usize)> =
            self.patch.selected(cx).and_then(|(file, range)| {
                let lines = count(&self.patch.files[file], &range);
                (lines > 0).then(|| (range.path().clone(), range, lines))
            });
        let (marked, headed, reading) = (cx.entity(), cx.entity(), self.reading);
        Diff::new(&self.patch.view)
            .size_full()
            .border_0()
            .gutter_markers(markers)
            .render_gutter_marker(move |marker, _, cx| {
                let ElementId::Integer(index) = *marker.id() else { return div().into_any_element() };
                let (index, this) = (index as usize, marked.clone());
                let is_gone = gone.contains(&index);
                let icon = if is_gone { IconName::Check } else { IconName::Undo2 };
                let color = if is_gone { cx.tones().ink.faint } else { cx.theme().primary };
                icon_button("revert", icon, marker.label().clone())
                    .text_color(color)
                    .disabled(is_gone)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| {
                            if this.reading == reading {
                                this.revert_change(index, cx);
                            }
                        });
                    })
                    .into_any_element()
            })
            .render_header_suffix(move |file, _, _| {
                let path = file.path().clone();
                let of_file = selected.as_ref().filter(|(of, ..)| *of == path).map(|(.., lines)| *lines);
                let act = |act: fn(&mut Self, usize, &mut Context<Self>)| {
                    let (this, path) = (headed.clone(), path.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| {
                            if let Some(file) = this.patch.index(&path, cx) {
                                act(this, file, cx);
                            }
                        });
                    }
                };
                h_flex()
                    .gap_1()
                    .children(of_file.map(|lines| {
                        let words = format!("Revert {}", these_lines(lines));
                        let revert = act(|this, _, cx| this.revert_lines(cx));
                        Button::new("lines").ghost().xsmall().label(words).on_click(revert)
                    }))
                    .child(icon_button("open", IconName::Pencil, "Open in the editor").on_click(act(
                        |this, file, cx| {
                            this.open(file, cx);
                        },
                    )))
                    .child(
                        icon_button("file", IconName::Undo2, "Revert the whole file").on_click(act(Self::revert_file)),
                    )
            })
    }
}

fn all_changes(files: &[FileDiff]) -> Vec<(usize, usize, Range<usize>)> {
    let of_file = |(at, file): (usize, &FileDiff)| {
        file.changes().into_iter().map(move |(hunk, lines)| (at, hunk, lines)).collect::<Vec<_>>()
    };
    files.iter().enumerate().flat_map(of_file).collect()
}

impl Focusable for ReviewPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ReviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.stale) {
            self.load(cx);
        }
        let this = cx.weak_entity();
        let several = self.patch.files.len() > 1 && self.width >= WITH_FILES;
        let files = several.then(|| {
            v_flex()
                .id("files")
                .flex_none()
                .w(px(250.0))
                .h_full()
                .py_1()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(cx.theme().border)
                .children(self.patch.file_rows(cx))
        });
        let content = match &self.empty {
            Some(why) => nothing(why.clone(), cx).into_any_element(),
            None => self.render_diff(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .key_context("Review")
            .track_focus(&self.focus)
            .text_sm()
            .on_action(cx.listener(|this, _: &UndoRevert, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &RevertLines, _, cx| this.revert_lines(cx)))
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.go(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.go(false, cx)))
            .on_action(cx.listener(|this, _: &SendToAgent, _, cx| this.patch.tell_agent(this.pane, cx)))
            .on_prepaint(move |bounds, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.width != bounds.size.width {
                        this.width = bounds.size.width;
                        this.follow_mode(cx);
                        cx.notify();
                    }
                });
            })
            .child(self.render_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .children(files)
                    .child(div().flex_1().min_w_0().h_full().child(content)),
            )
    }
}
