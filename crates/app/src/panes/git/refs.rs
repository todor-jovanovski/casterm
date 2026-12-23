//! The branches, tags and stashes beside the changes and the history.

use casterm_git::{Branch, Stash};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{GitPane, View};
use crate::ui::{Looks, section};
use crate::window::theme::ActiveTones;

const TAGS: usize = 30;

impl GitPane {
    pub fn render_refs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let refs = &self.history.refs;
        let branches: Vec<_> = refs.branches.iter().map(|branch| self.render_branch(branch, false, cx)).collect();
        let remotes: Vec<_> = refs.remotes.iter().map(|branch| self.render_branch(branch, true, cx)).collect();
        let stashes: Vec<_> = refs.stashes.iter().map(|stash| render_stash(stash, cx)).collect();
        let tags = refs.tags.iter().take(TAGS).map(|tag| {
            let at = tag.clone();
            row(SharedString::from(format!("tag-{tag}")), IconName::Tag, tag.clone().into(), cx)
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_ref(&at, cx)))
        });
        let tags: Vec<_> = tags.collect();
        let title = |title: &'static str, empty: bool| (!empty).then(|| section(title, cx).mt_2());
        v_flex()
            .id("refs")
            .flex_none()
            .w(px(210.0))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .pb_3()
            .children(title("Branches", branches.is_empty()))
            .children(branches)
            .children(title("Remotes", remotes.is_empty()))
            .children(remotes)
            .children(title("Stashes", stashes.is_empty()))
            .children(stashes)
            .children(title("Tags", tags.is_empty()))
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
            .child(div().flex_none().text_xs().text_color(cx.tones().ink.faint).child(track))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 && !current {
                    this.check_out(&at, remote, cx);
                } else {
                    this.go_to_ref(&at, cx);
                }
            }))
            .context_menu(move |menu, _, _| {
                let run = |label: &'static str, command: &'static [&'static str]| {
                    let (this, name) = (this.clone(), chosen.clone());
                    PopupMenuItem::new(label).disabled(current).on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.git(label, &[command, &[&name]].concat(), cx));
                    })
                };
                let (check_out, name) = (this.clone(), chosen.clone());
                let (delete, doomed) = (this.clone(), chosen.clone());
                menu.item(PopupMenuItem::new("Check out").disabled(current).on_click(move |_, _, cx| {
                    check_out.update(cx, |this, cx| this.check_out(&name, remote, cx));
                }))
                .item(run("Merge into the current branch", &["merge", "--no-edit"]))
                .item(run("Rebase the current branch onto it", &["rebase"]))
                .separator()
                .item(PopupMenuItem::new("Delete").disabled(current || remote).on_click(
                    move |_, window, cx| {
                        let name = doomed.clone();
                        delete.update(cx, |this, cx| {
                            let question = format!("Delete the branch {name}?");
                            let detail = "Commits that are on no other branch go with it.";
                            this.run_if_sure(question, detail, &["Delete"], window, cx, move |repo| {
                                repo.run(&["branch", "-D", &name]).map(drop)
                            });
                        });
                    },
                ))
            })
    }

    fn check_out(&mut self, name: &str, remote: bool, cx: &mut Context<Self>) {
        // A remote's branch gets a local one that follows it.
        let local = name.split_once('/').filter(|_| remote).map_or(name, |(_, local)| local);
        self.git(format!("Checking out {local}"), &["switch", local], cx);
    }

    /// Shows the commit a branch or tag is on.
    fn go_to_ref(&mut self, name: &str, cx: &mut Context<Self>) {
        let on = |it: &String| {
            it == name || it.strip_prefix("tag: ") == Some(name) || it.strip_prefix("HEAD -> ") == Some(name)
        };
        let commits = &self.history.commits;
        if let Some(index) = commits.iter().position(|commit| commit.refs.iter().any(on)) {
            let commit = commits[index].clone();
            self.view = View::History;
            self.show_commit(commit, cx);
            self.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }
}

fn render_stash(stash: &Stash, cx: &mut Context<GitPane>) -> impl IntoElement + use<> {
    let (this, name) = (cx.entity(), stash.name.clone());
    let id = SharedString::from(format!("stash-{name}"));
    row(id, IconName::Archive, stash.message.clone().into(), cx).context_menu(move |menu, _, _| {
        let act = |label: &'static str, command: &'static str| {
            let (this, name) = (this.clone(), name.clone());
            PopupMenuItem::new(label).on_click(move |_, _, cx| {
                this.update(cx, |this, cx| this.git(label, &["stash", command, &name], cx));
            })
        };
        menu.item(act("Apply and drop", "pop")).item(act("Apply", "apply")).separator().item(act("Drop", "drop"))
    })
}

fn row(id: SharedString, icon: IconName, name: SharedString, cx: &App) -> Stateful<Div> {
    h_flex()
        .id(id)
        .mx_1()
        .px_2()
        .py(px(3.0))
        .gap_1p5()
        .rounded(cx.theme().radius)
        .choice(None, cx)
        .child(Icon::new(icon).xsmall())
        .child(div().flex_1().truncate().child(name))
}
