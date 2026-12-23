//! The changes as one list, each ticked as far as it is staged, and the commit they become.

use casterm_git::{Change, ChangeKind, Repo};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{Disableable, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use super::{GitPane, View};
use crate::panes::patch::{file_name, kind_letter};
use crate::ui::{Looks, Tick, icon_button, line_counts, nothing, rows, tick};
use crate::window::hub::tell;
use crate::window::island::Note;
use crate::window::theme::ActiveTones;

impl GitPane {
    /// Keeps the selected change selected after everything was read again, or selects the next best.
    pub fn keep_selection(&mut self, cx: &mut Context<Self>) {
        if self.view == View::History {
            if let Some(commit) = self.commit.as_ref().or(self.history.commits.first()) {
                self.show_commit(commit.clone(), cx);
            }
            return;
        }
        let selected = self.selected.as_ref();
        let still = selected.and_then(|(path, _)| self.status.changes.iter().find(|change| change.path == *path));
        let next = still.or(self.status.changes.first()).map(|change| {
            // The side that was looked at, if there is anything on it still.
            let staged =
                selected.is_some_and(|(path, staged)| *staged && *path == change.path) && change.staged.is_some();
            (change.path.clone(), staged || change.unstaged.is_none())
        });
        match next {
            Some((path, staged)) => self.select(path, staged, cx),
            None => {
                self.selected = None;
                self.clear_diff(cx);
            }
        }
    }

    /// Shows what is staged of a file, or what is not.
    fn select(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        let change = self.status.changes.iter().find(|it| it.path == path);
        let kind = change.and_then(|change| change.unstaged).filter(|_| !staged);
        self.selected = Some((path.clone(), staged));
        match kind {
            Some(ChangeKind::Conflicted) => self.show_conflicts(path, cx),
            Some(ChangeKind::Untracked) => self.show_diff(cx, move |repo| repo.diff_untracked(&path)),
            _ => self.show_diff(cx, move |repo| repo.diff(&path, staged)),
        }
        cx.notify();
    }

    fn staged(&self) -> usize {
        self.status.changes.iter().filter(|change| change.staged.is_some()).count()
    }

    pub fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            return;
        }
        let (amend, staged) = (self.amend, self.staged());
        let count = if staged == 0 { self.status.changes.len() } else { staged };
        let window = window.window_handle();
        let commit = move |repo: &Repo| {
            // With nothing staged, everything is meant.
            if staged == 0 && !amend {
                repo.stage(&["."])?;
            }
            repo.commit(&message, amend)
        };
        // A hook that refuses the commit leaves its message where it is.
        self.run_then("Committing", cx, commit, move |this, cx| {
            this.amend = false;
            let _ = window.update(cx, |_, window, cx| {
                this.message.update(cx, |input, cx| input.set_value("", window, cx));
            });
            let note = if amend { "Amended the last commit".to_owned() } else { format!("Committed {}", files(count)) };
            let pane = cx.weak_entity();
            let show = move |_: &mut Window, cx: &mut App| {
                let _ = pane.update(cx, |this, cx| {
                    this.commit = None;
                    this.show_view(View::History, cx);
                });
            };
            tell(Note::done(note).offering("Show", show), cx);
            if push {
                this.push(cx);
            }
        });
    }

    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        cx.notify();
        if !amend || !self.message.read(cx).value().is_empty() {
            return;
        }
        let (repo, message) = (self.repo.clone(), self.message.clone());
        let last = cx.background_spawn(async move { repo.message("HEAD").unwrap_or_default() });
        cx.spawn_in(window, async move |_, cx| {
            let last = last.await;
            let _ = message.update_in(cx, |input, window, cx| input.set_value(last, window, cx));
        })
        .detach();
    }

    pub fn render_changes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.status.changes.len();
        let list = rows("changes", count, cx, |this, index, cx| this.render_change(index, cx));
        let diff = if count == 0 {
            nothing("Nothing has changed since the last commit", cx).into_any_element()
        } else {
            let staged = self.selected.as_ref().map(|(_, staged)| *staged);
            v_flex()
                .size_full()
                .children(self.render_sides(cx))
                .child(div().flex_1().min_h_0().child(self.render_diff(staged, cx)))
                .into_any_element()
        };
        h_flex()
            .size_full()
            .items_start()
            .child(
                v_flex()
                    .flex_none()
                    .w(relative(0.34))
                    .min_w(px(210.0))
                    .max_w(px(300.0))
                    .h_full()
                    .child(self.render_all(cx))
                    .child(list.flex_1().min_h_0().px(px(5.0)))
                    .child(self.render_commit_box(cx)),
            )
            .child(div().flex_1().min_w_0().h_full().child(diff))
    }

    /// How much of everything is staged, to stage it all or nothing.
    fn render_all(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (staged, count) = (self.staged(), self.status.changes.len());
        let is_all = count > 0 && self.status.changes.iter().all(|change| change.unstaged.is_none());
        let ticked = if is_all {
            Tick::All
        } else if staged > 0 {
            Tick::Some
        } else {
            Tick::None
        };
        let words = if staged == 0 { "Nothing staged".to_owned() } else { format!("{staged} of {count} staged") };
        h_flex()
            .id("all")
            .flex_none()
            .h(px(34.0))
            .px(px(12.0))
            .gap(px(9.0))
            .text_color(cx.tones().ink.soft)
            .child(tick("stage-all", ticked, "Stage everything", cx))
            .child(words)
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_all {
                    this.run("Unstaging", cx, |repo| repo.unstage(&["."]));
                } else {
                    this.run("Staging", cx, |repo| repo.stage(&["."]));
                }
            }))
    }

    fn render_change(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(change) = self.status.changes.get(index) else { return div().into_any_element() };
        let kind = change.unstaged.or(change.staged).unwrap_or(ChangeKind::Modified);
        let is_chosen = self.selected.as_ref().is_some_and(|(path, _)| *path == change.path);
        let group = SharedString::from(format!("change-{}", change.path));
        let (added, removed) = self.counts.get(&change.path).copied().unwrap_or_default();
        let ticked = match (change.staged, change.unstaged) {
            (Some(_), None) => Tick::All,
            (Some(_), Some(_)) => Tick::Some,
            _ => Tick::None,
        };
        let (path, moved, is_unstaged) = (change.path.clone(), change.path.clone(), change.unstaged.is_some());
        let tick =
            tick("stage", ticked, format!("Stage {}", change.path), cx).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let path = moved.clone();
                if is_unstaged {
                    this.run("Staging", cx, move |repo| repo.stage(&[&path]));
                } else {
                    this.run("Unstaging", cx, move |repo| repo.unstage(&[&path]));
                }
            }));
        let discard = is_unstaged.then(|| self.render_discard(change, kind, group.clone(), cx));
        h_flex()
            .id(group.clone())
            .group(group)
            .relative()
            .w_full()
            .h(px(30.0))
            .px(px(7.0))
            .gap(px(9.0))
            .rounded(px(7.0))
            .text_size(px(12.5))
            .choice(is_chosen, cx)
            .child(tick)
            .child(file_name(&change.path, cx))
            .child(line_counts(added, removed, cx))
            .children((added + removed == 0).then(|| kind_letter(kind, cx)))
            .children(discard)
            .on_click(cx.listener(move |this, _, _, cx| this.select(path.clone(), !is_unstaged, cx)))
            .into_any_element()
    }

    fn render_discard(
        &self,
        change: &Change,
        kind: ChangeKind,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let path = change.path.clone();
        let button = icon_button("discard", IconName::Undo2, "Discard").size(px(22.0)).on_click(cx.listener(
            move |this, _, window, cx| {
                cx.stop_propagation();
                let (path, untracked) = (path.clone(), kind == ChangeKind::Untracked);
                let question = format!("Discard the changes to {path}?");
                let detail = "They are not in a commit, so they cannot be brought back.";
                this.run_if_sure(question, detail, &["Discard"], window, cx, move |repo| {
                    if untracked { repo.discard(&[], &[&path]) } else { repo.discard(&[&path], &[]) }
                });
            },
        ));
        // Over the counts, which matter less while the row is pointed at.
        let button = div().absolute().right(px(4.0)).rounded(px(7.0)).bg(cx.tones().raised).child(button);
        button.invisible().group_hover(group, |button| button.visible())
    }

    /// For a file that is staged in part: that part, and the rest.
    fn render_sides(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (path, staged) = self.selected.clone()?;
        let change = self.status.changes.iter().find(|change| change.path == path)?;
        change.staged.and(change.unstaged)?;
        let side = |words: &'static str, side: bool| {
            let path = path.clone();
            h_flex()
                .id(words)
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .choice(side == staged, cx)
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.select(path.clone(), side, cx)))
        };
        Some(
            h_flex()
                .flex_none()
                .h(px(34.0))
                .px(px(9.0))
                .gap(px(2.0))
                .child(side("Not staged", false))
                .child(side("Staged", true)),
        )
    }

    fn render_commit_box(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let has_message = !self.message.read(cx).value().trim().is_empty();
        let label = match (self.amend, self.staged()) {
            (true, _) => "Amend".to_owned(),
            (false, 0) => "Commit everything".to_owned(),
            (false, count) => format!("Commit {}", files(count)),
        };
        let can_commit = has_message && (self.amend || !self.status.changes.is_empty());
        v_flex()
            .flex_none()
            .p(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .rounded(px(10.0))
                    .bg(cx.tones().hover)
                    .px(px(3.0))
                    .child(Textarea::new(&self.message).appearance(false)),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        Checkbox::new("amend")
                            .label("Amend")
                            .checked(self.amend)
                            .on_click(cx.listener(|this, amend: &bool, window, cx| this.set_amend(*amend, window, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        icon_button("commit-push", IconName::ArrowUpFromLine, "Commit and push")
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                    )
                    .child(
                        Button::new("commit")
                            .small()
                            .primary()
                            .rounded(px(14.0))
                            .label(label)
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(false, window, cx))),
                    ),
            )
    }
}

fn files(count: usize) -> String {
    if count == 1 { "1 file".to_owned() } else { format!("{count} files") }
}
