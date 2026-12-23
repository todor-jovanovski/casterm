//! The changes: what is staged and what is not, and the commit they become.

use casterm_git::{Change, ChangeKind, Repo};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{GitPane, View};
use crate::ui::{Looks, icon_button, nothing, rows};
use crate::window::theme::ActiveTones;

pub fn kind_color(kind: ChangeKind, cx: &App) -> Hsla {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => cx.theme().success,
        ChangeKind::Deleted | ChangeKind::Conflicted => cx.theme().danger,
        ChangeKind::Modified => cx.theme().warning,
        ChangeKind::Renamed => cx.theme().info,
    }
}

impl GitPane {
    fn on_side(&self, staged: bool) -> impl Iterator<Item = &Change> {
        self.status.changes.iter().filter(move |it| if staged { it.staged.is_some() } else { it.unstaged.is_some() })
    }

    /// Keeps the selected change selected after everything was read again, or selects the next best.
    pub fn keep_selection(&mut self, cx: &mut Context<Self>) {
        if self.view == View::History {
            if let Some(commit) = self.commit.as_ref().or(self.history.commits.first()) {
                self.show_commit(commit.clone(), cx);
            }
            return;
        }
        let still = self.selected.clone().filter(|(path, staged)| self.on_side(*staged).any(|it| it.path == *path));
        let next = still.or_else(|| {
            let first = |staged| self.on_side(staged).next().map(|change| (change.path.clone(), staged));
            first(false).or_else(|| first(true))
        });
        match next {
            Some((path, staged)) => self.select(path, staged, cx),
            None => {
                self.selected = None;
                self.clear_diff(cx);
            }
        }
    }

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

    pub fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            return;
        }
        let (amend, all) = (self.amend, self.on_side(true).next().is_none());
        let window = window.window_handle();
        let commit = move |repo: &Repo| {
            // With nothing staged, everything is meant.
            if all && !amend {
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
            if push {
                this.run("Pushing", cx, |repo| repo.push(false));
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
        let empty = self.status.changes.is_empty();
        let has_message = !self.message.read(cx).value().trim().is_empty();
        let staged = self.on_side(true).count();
        let label = match (self.amend, staged) {
            (true, _) => "Amend".to_owned(),
            (false, 0) => "Commit everything".to_owned(),
            (false, count) => format!("Commit {count}"),
        };
        h_flex()
            .size_full()
            .items_start()
            .child(
                v_flex()
                    .flex_none()
                    .w(relative(0.36))
                    .max_w(px(290.0))
                    .h_full()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(self.render_side(false, cx))
                    .child(div().h(px(1.0)).bg(cx.theme().border))
                    .child(self.render_side(true, cx))
                    .child(
                        v_flex()
                            .flex_none()
                            .p_2()
                            .gap_2()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(Textarea::new(&self.message))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(Checkbox::new("amend").label("Amend").checked(self.amend).on_click(
                                        cx.listener(|this, amend: &bool, window, cx| {
                                            this.set_amend(*amend, window, cx)
                                        }),
                                    ))
                                    .child(div().flex_1())
                                    .child(
                                        icon_button("commit-push", IconName::ArrowUpFromLine, "Commit and push")
                                            .small()
                                            .disabled(!has_message)
                                            .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                                    )
                                    .child(
                                        Button::new("commit")
                                            .small()
                                            .primary()
                                            .label(label)
                                            .disabled(!has_message || empty && !self.amend)
                                            .on_click(
                                                cx.listener(|this, _, window, cx| this.commit(false, window, cx)),
                                            ),
                                    ),
                            ),
                    ),
            )
            .child(div().flex_1().min_w_0().h_full().child(if empty {
                nothing("Nothing has changed since the last commit", cx).into_any_element()
            } else {
                self.render_diff(self.selected.as_ref().map(|(_, staged)| *staged), cx).into_any_element()
            }))
    }

    fn render_side(&self, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.on_side(staged).count();
        let (title, all) = if staged { ("Staged", "Unstage all") } else { ("Not staged", "Stage all") };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{title} {count}"))
                    .child(div().flex_1())
                    .children((count > 0).then(|| {
                        Button::new(all).ghost().xsmall().label(all).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(
                                all,
                                cx,
                                move |repo| if staged { repo.unstage(&["."]) } else { repo.stage(&["."]) },
                            );
                        }))
                    })),
            )
            .child(
                rows(title, count, cx, move |this, index, cx| {
                    div().children(this.on_side(staged).nth(index).map(|change| this.render_change(change, staged, cx)))
                })
                .flex_1()
                .min_h_0(),
            )
    }

    fn render_change(&self, change: &Change, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kind = if staged { change.staged } else { change.unstaged }.unwrap_or(ChangeKind::Modified);
        let (folder, name) = change.path.rsplit_once('/').unwrap_or(("", &change.path));
        let active = self.selected.as_ref().is_some_and(|(path, side)| *path == change.path && *side == staged);
        let group = SharedString::from(format!("change-{staged}-{}", change.path));
        let (path, moved, doomed) = (change.path.clone(), change.path.clone(), change.path.clone());
        let (icon, act) = if staged { (IconName::Minus, "Unstage") } else { (IconName::Plus, "Stage") };
        h_flex()
            .id(group.clone())
            .group(group.clone())
            .mx_1()
            .px_2()
            .h(px(26.0))
            .gap_2()
            .rounded(cx.theme().radius)
            .choice(active.then(|| cx.theme().list_active), cx)
            .child(div().flex_none().w(px(12.0)).text_xs().text_color(kind_color(kind, cx)).child(kind.letter()))
            .child(div().flex_none().max_w(relative(0.7)).truncate().child(name.to_owned()))
            .child(div().flex_1().truncate().text_xs().text_color(cx.tones().faint).child(folder.to_owned()))
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover(group, |buttons| buttons.visible())
                    .when(!staged, |buttons| {
                        buttons.child(icon_button("discard", IconName::Undo2, "Discard").on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                let (path, untracked) = (doomed.clone(), kind == ChangeKind::Untracked);
                                let question = format!("Discard the changes to {path}?");
                                let detail = "They are not in a commit, so they cannot be brought back.";
                                this.run_if_sure(question, detail, &["Discard"], window, cx, move |repo| {
                                    if untracked { repo.discard(&[], &[&path]) } else { repo.discard(&[&path], &[]) }
                                });
                            },
                        )))
                    })
                    .child(icon_button("move", icon, act).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let path = moved.clone();
                        this.run(
                            act,
                            cx,
                            move |repo| {
                                if staged { repo.unstage(&[&path]) } else { repo.stage(&[&path]) }
                            },
                        );
                    }))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(path.clone(), staged, cx)))
    }
}
