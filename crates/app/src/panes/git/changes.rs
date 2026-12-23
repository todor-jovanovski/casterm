//! The changes: what is staged and what is not, and the commit they become.

use casterm_git::{Change, ChangeKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::GitPane;
use crate::window::theme::ActiveTones;

pub(super) fn kind_color(kind: ChangeKind, cx: &App) -> Hsla {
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
    pub(super) fn keep_selection(&mut self, cx: &mut Context<Self>) {
        if self.view == super::View::History {
            if self.commit.is_none() && !self.commits.is_empty() {
                self.show_commit(0, cx);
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
                self.diff.clear();
            }
        }
    }

    fn select(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        let untracked =
            self.status.changes.iter().any(|it| it.path == path && it.unstaged == Some(ChangeKind::Untracked));
        self.selected = Some((path.clone(), staged));
        self.show_diff(
            cx,
            move |repo| {
                if untracked && !staged { repo.diff_untracked(&path) } else { repo.diff(&path, staged) }
            },
        );
        cx.notify();
    }

    fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            return;
        }
        let (amend, all) = (self.amend, self.on_side(true).next().is_none());
        self.amend = false;
        self.message.update(cx, |input, cx| input.set_value("", window, cx));
        self.run("Committing", cx, move |repo| {
            // With nothing staged, everything is meant.
            if all && !amend {
                repo.stage(&["."])?;
            }
            repo.commit(&message, amend)?;
            if push { repo.push(false) } else { Ok(()) }
        });
    }

    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        if amend && self.message.read(cx).value().is_empty() {
            let last = self.repo.last_message().unwrap_or_default();
            self.message.update(cx, |input, cx| input.set_value(last, window, cx));
        }
        cx.notify();
    }

    pub(super) fn render_changes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
                    .w(px(290.0))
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
                                        Button::new("commit-push")
                                            .small()
                                            .ghost()
                                            .icon(Icon::new(IconName::ArrowUpFromLine))
                                            .tooltip("Commit and push")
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
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(cx.tones().faint)
                    .child("Nothing has changed since the last commit")
                    .into_any_element()
            } else {
                self.render_diff(self.selected.as_ref().map(|(_, staged)| *staged), cx).into_any_element()
            }))
    }

    fn render_side(&self, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<_> = self.on_side(staged).map(|change| self.render_change(change, staged, cx)).collect();
        let (title, all) = if staged { ("Staged", "Unstage all") } else { ("Not staged", "Stage all") };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{title} {}", rows.len()))
                    .child(div().flex_1())
                    .children((!rows.is_empty()).then(|| {
                        Button::new(all).ghost().xsmall().label(all).on_click(cx.listener(move |this, _, _, cx| {
                            this.run(
                                all,
                                cx,
                                move |repo| if staged { repo.unstage(&["."]) } else { repo.stage(&["."]) },
                            );
                        }))
                    })),
            )
            .child(v_flex().id(title).flex_1().min_h_0().overflow_y_scroll().children(rows))
    }

    fn render_change(&self, change: &Change, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kind = if staged { change.staged } else { change.unstaged }.unwrap_or(ChangeKind::Modified);
        let (folder, name) = change.path.rsplit_once('/').unwrap_or(("", &change.path));
        let active = self.selected.as_ref().is_some_and(|(path, side)| *path == change.path && *side == staged);
        let group = SharedString::from(format!("change-{staged}-{}", change.path));
        let (path, moved, doomed) = (change.path.clone(), change.path.clone(), change.path.clone());
        let icon = if staged { IconName::Minus } else { IconName::Plus };
        h_flex()
            .id(group.clone())
            .group(group.clone())
            .mx_1()
            .px_2()
            .h(px(26.0))
            .gap_2()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .when(active, |row| row.bg(cx.theme().list_active))
            .when(!active, |row| row.hover(|row| row.bg(cx.tones().raised.opacity(0.6))))
            .child(div().flex_none().w(px(12.0)).text_xs().text_color(kind_color(kind, cx)).child(kind.letter()))
            .child(div().flex_none().max_w(relative(0.7)).truncate().child(name.to_owned()))
            .child(div().flex_1().truncate().text_xs().text_color(cx.tones().faint).child(folder.to_owned()))
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover(group, |buttons| buttons.visible())
                    .when(!staged, |buttons| {
                        buttons.child(
                            Button::new("discard")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Undo2))
                                .tooltip("Discard")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    let (path, untracked) = (doomed.clone(), kind == ChangeKind::Untracked);
                                    let question = format!("Discard the changes to {path}?");
                                    let detail = "They are not in a commit, so they cannot be brought back.";
                                    this.run_if_sure(question, detail, "Discard", window, cx, move |repo| {
                                        if untracked {
                                            repo.discard(&[], &[&path])
                                        } else {
                                            repo.discard(&[&path], &[])
                                        }
                                    });
                                })),
                        )
                    })
                    .child(Button::new("move").ghost().xsmall().icon(Icon::new(icon)).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            let path = moved.clone();
                            this.run(
                                "Staging",
                                cx,
                                move |repo| {
                                    if staged { repo.unstage(&[&path]) } else { repo.stage(&[&path]) }
                                },
                            );
                        },
                    ))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(path.clone(), staged, cx)))
    }
}
