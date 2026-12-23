//! The branches, tags and stashes beside the changes and the history.

use casterm_git::Branch;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{GitPane, View};
use crate::window::theme::ActiveTones;

const TAGS: usize = 30;

impl GitPane {
    pub(super) fn render_refs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let branches: Vec<_> = self.refs.branches.iter().map(|branch| self.render_branch(branch, false, cx)).collect();
        let remotes: Vec<_> = self.refs.remotes.iter().map(|branch| self.render_branch(branch, true, cx)).collect();
        let stashes: Vec<_> =
            self.refs
                .stashes
                .iter()
                .map(|stash| {
                    let (name, message) = (stash.name.clone(), stash.message.clone());
                    let this = cx.entity();
                    row(SharedString::from(format!("stash-{name}")), IconName::Archive, message.into(), cx)
                        .context_menu(move |menu, _, _| {
                            let act = |label: &'static str, command: &'static str| {
                                let (this, name) = (this.clone(), name.clone());
                                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                    let name = name.clone();
                                    this.update(cx, |this, cx| {
                                        this.run(label, cx, move |repo| repo.run(&["stash", command, &name]).map(drop));
                                    });
                                })
                            };
                            menu.item(act("Apply and drop", "pop"))
                                .item(act("Apply", "apply"))
                                .separator()
                                .item(act("Drop", "drop"))
                        })
                })
                .collect();
        let tags: Vec<_> = self
            .refs
            .tags
            .iter()
            .take(TAGS)
            .map(|tag| {
                let at = tag.clone();
                row(SharedString::from(format!("tag-{tag}")), IconName::Tag, tag.clone().into(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to_ref(&at, cx)))
            })
            .collect();
        let section = |title: &'static str, empty: bool| {
            (!empty).then(|| div().px_3().pt_3().pb_1().text_xs().text_color(cx.tones().faint).child(title))
        };
        v_flex()
            .id("refs")
            .flex_none()
            .w(px(210.0))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .pb_3()
            .children(section("Branches", branches.is_empty()))
            .children(branches)
            .children(section("Remotes", remotes.is_empty()))
            .children(remotes)
            .children(section("Stashes", stashes.is_empty()))
            .children(stashes)
            .children(section("Tags", tags.is_empty()))
            .children(tags)
    }

    fn render_branch(&self, branch: &Branch, remote: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = branch.name.clone();
        let icon = match (branch.current, remote, &branch.worktree) {
            (true, ..) => IconName::CircleCheck,
            (_, true, _) => IconName::Cloud,
            (.., Some(_)) => IconName::FolderGit2,
            _ => IconName::GitBranch,
        };
        // "ahead 1, behind 2" as arrows.
        let track = branch.track.replace("ahead ", "↑").replace("behind ", "↓").replace(", ", " ");
        let (at, chosen, this) = (name.clone(), name.clone(), cx.entity());
        let current = branch.current;
        row(SharedString::from(format!("branch-{name}")), icon, name.into(), cx)
            .when(current, |row| row.text_color(cx.theme().primary))
            .child(div().flex_none().text_xs().text_color(cx.tones().faint).child(track))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 && !current {
                    this.check_out(at.clone(), remote, cx);
                } else {
                    this.go_to_ref(&at, cx);
                }
            }))
            .context_menu(move |menu, _, _| {
                let run = |label: &'static str, arguments: Vec<String>| {
                    let this = this.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let arguments = arguments.clone();
                        this.update(cx, |this, cx| {
                            this.run(label, cx, move |repo| {
                                repo.run(&arguments.iter().map(String::as_str).collect::<Vec<_>>()).map(drop)
                            });
                        });
                    })
                };
                let (check_out, name) = (this.clone(), chosen.clone());
                let (delete, doomed) = (this.clone(), chosen.clone());
                menu.item(PopupMenuItem::new("Check out").disabled(current).on_click(move |_, _, cx| {
                    let name = name.clone();
                    check_out.update(cx, |this, cx| this.check_out(name, remote, cx));
                }))
                .item(
                    run("Merge into the current branch", vec!["merge".into(), "--no-edit".into(), chosen.clone()])
                        .disabled(current),
                )
                .item(run("Rebase the current branch onto it", vec!["rebase".into(), chosen.clone()]).disabled(current))
                .separator()
                .item(PopupMenuItem::new("Delete").disabled(current || remote).on_click(
                    move |_, window, cx| {
                        let name = doomed.clone();
                        delete.update(cx, |this, cx| {
                            let question = format!("Delete the branch {name}?");
                            let detail = "Commits that are on no other branch go with it.";
                            this.run_if_sure(question, detail, "Delete", window, cx, move |repo| {
                                repo.run(&["branch", "-D", &name]).map(drop)
                            });
                        });
                    },
                ))
            })
    }

    pub(super) fn check_out(&mut self, name: String, remote: bool, cx: &mut Context<Self>) {
        self.run(format!("Checking out {name}"), cx, move |repo| {
            // A remote's branch gets a local one that follows it.
            let local = name.split_once('/').map_or(name.as_str(), |(_, local)| local);
            let arguments = if remote { ["switch", local] } else { ["switch", &name] };
            repo.run(&arguments).map(drop)
        });
    }

    /// Shows the commit a branch or tag is on.
    fn go_to_ref(&mut self, name: &str, cx: &mut Context<Self>) {
        let on = |it: &String| {
            it == name || it.strip_prefix("tag: ") == Some(name) || it.strip_prefix("HEAD -> ") == Some(name)
        };
        if let Some(index) = self.commits.iter().position(|commit| commit.refs.iter().any(on)) {
            self.view = View::History;
            self.show_commit(index, cx);
            self.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }
}

fn row(id: SharedString, icon: IconName, name: SharedString, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(id)
        .mx_1()
        .px_2()
        .py(px(3.0))
        .gap_1p5()
        .rounded(cx.theme().radius)
        .cursor_pointer()
        .hover(|row| row.bg(cx.tones().raised.opacity(0.7)))
        .child(Icon::new(icon).xsmall())
        .child(div().flex_1().truncate().child(name))
}
