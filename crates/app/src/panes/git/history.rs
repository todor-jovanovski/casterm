//! The history: its commits beside the graph of their branches, and the one that is looked at.

use casterm_git::{ChangeKind, Commit, GraphRow};
use gpui_kit::component::diff::DiffFileStatus;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::*;

use super::GitPane;
use super::changes::kind_color;
use crate::ui::{Looks, elapsed, rows};
use crate::window::theme::ActiveTones;

const ROW: Pixels = px(28.0);
const LANE: Pixels = px(14.0);
/// Lanes drawn at most, so a wide graph leaves room for the messages.
const LANES: usize = 12;

fn lane_color(index: usize, cx: &App) -> Hsla {
    let theme = cx.theme();
    [theme.primary, theme.blue, theme.green, theme.magenta, theme.yellow, theme.cyan, theme.red][index % 7]
}

impl GitPane {
    pub fn show_commit(&mut self, commit: Commit, cx: &mut Context<Self>) {
        let hash = commit.hash.clone();
        self.commit = Some(commit);
        self.show_diff(cx, move |repo| repo.commit_diff(&hash));
        cx.notify();
    }

    pub fn render_history(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let list = rows("commits", self.history.commits.len(), cx, |this, index, cx| this.render_commit(index, cx));
        v_flex()
            .size_full()
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Input::new(&self.search).small().appearance(false).cleanable(true)),
            )
            .child(div().flex_1().min_h_0().child(list.size_full().track_scroll(&self.commit_scroll)))
            .children(self.commit.as_ref().map(|commit| self.render_shown(commit, cx)))
    }

    fn render_commit(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let commit = &self.history.commits[index];
        let active = self.commit.as_ref().is_some_and(|shown| shown.hash == commit.hash);
        let refs = commit.refs.iter().filter(|name| !name.ends_with("/HEAD")).take(4).map(|name| {
            let (name, color) = match (name.strip_prefix("HEAD -> "), name.strip_prefix("tag: ")) {
                (Some(branch), _) => (branch, cx.theme().primary),
                (_, Some(tag)) => (tag, cx.theme().warning),
                _ if name.contains('/') => (name.as_str(), cx.theme().muted_foreground),
                _ => (name.as_str(), cx.theme().info),
            };
            div()
                .flex_none()
                .px_1p5()
                .rounded_full()
                .text_xs()
                .bg(color.opacity(0.16))
                .text_color(color)
                .child(name.to_owned())
        });
        let row = h_flex()
            .id(index)
            .h(ROW)
            .w_full()
            .pr_3()
            .gap_2()
            .choice(active.then(|| cx.theme().list_active), cx)
            .child(self.render_graph(index, cx))
            .children(refs)
            .child(div().flex_1().truncate().child(commit.subject().to_owned()))
            .child(
                div()
                    .flex_none()
                    .max_w(px(130.0))
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(commit.author.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(34.0))
                    .text_right()
                    .text_xs()
                    .text_color(cx.tones().faint)
                    .child(elapsed(commit.time as u64)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.show_commit(this.history.commits[index].clone(), cx)));
        with_commit_menu(row, commit, cx).into_any_element()
    }

    /// Draws a commit's part of the graph: its dot, the lines that pass it, and those that leave it.
    fn render_graph(&self, index: usize, cx: &App) -> impl IntoElement + use<> {
        let row = self.history.graph[index].clone();
        let above = index.checked_sub(1).map(|above| self.history.graph[above].clone()).unwrap_or_default();
        let widest =
            |row: &GraphRow| row.links.iter().map(|link| link.from.max(link.to)).max().unwrap_or(0).max(row.lane);
        let lanes = (widest(&row).max(widest(&above)) + 1).min(LANES);
        let theme: Vec<Hsla> = (0..7).map(|color| lane_color(color, cx)).collect();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let x = |lane: usize| bounds.left() + LANE * (lane as f32 + 0.75);
                let (top, middle, bottom) = (bounds.top(), bounds.center().y, bounds.bottom());
                let mut line = |from: Point<Pixels>, to: Point<Pixels>, color: usize| {
                    let mut path = PathBuilder::stroke(px(1.6));
                    path.move_to(from);
                    if from.x == to.x {
                        path.line_to(to);
                    } else {
                        let half = (from.y + to.y) / 2.0;
                        path.cubic_bezier_to(to, point(from.x, half), point(to.x, half));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, theme[color % theme.len()]);
                    }
                };
                // Lines bend in the lower half of a row and come straight into the next one.
                for link in above.links.iter().filter(|link| link.to < LANES) {
                    line(point(x(link.to), top), point(x(link.to), middle), link.color);
                }
                for link in row.links.iter().filter(|link| link.from.max(link.to) < LANES) {
                    line(point(x(link.from), middle), point(x(link.to), bottom), link.color);
                }
                if row.lane < LANES {
                    let radius = px(4.0);
                    let dot =
                        Bounds::new(point(x(row.lane) - radius, middle - radius), size(radius * 2.0, radius * 2.0));
                    window.paint_quad(fill(dot, theme[row.color % theme.len()]).corner_radii(radius));
                }
            },
        )
        .flex_none()
        .w(LANE * (lanes as f32 + 0.6))
        .h_full()
    }

    /// The chosen commit: what it says, the files it changed, and how.
    fn render_shown(&self, commit: &Commit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = self.patch.view.read(cx).files().to_vec();
        let files = files.into_iter().enumerate().map(|(index, file)| {
            let kind = match file.status() {
                DiffFileStatus::Added => ChangeKind::Added,
                DiffFileStatus::Deleted => ChangeKind::Deleted,
                DiffFileStatus::Renamed | DiffFileStatus::Copied => ChangeKind::Renamed,
                _ => ChangeKind::Modified,
            };
            let (view, path) = (self.patch.view.clone(), file.path().clone());
            h_flex()
                .id(("commit-file", index))
                .px_2()
                .py(px(2.0))
                .gap_2()
                .choice(None, cx)
                .child(div().flex_none().text_xs().text_color(kind_color(kind, cx)).child(kind.letter()))
                .child(div().truncate().child(path.clone()))
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.scroll_to_file(&path, cx)))
        });
        let files: Vec<_> = files.collect();
        let hash = &commit.hash[..commit.hash.len().min(10)];
        let who = format!("{} <{}> · {hash}", commit.author, commit.email);
        h_flex()
            .flex_none()
            .h(relative(0.55))
            .items_start()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .id("commit")
                    .flex_none()
                    .w(relative(0.36))
                    .max_w(px(290.0))
                    .h_full()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .p_3()
                            .gap_1()
                            .child(div().child(commit.message.clone()))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(who)),
                    )
                    .children(files),
            )
            .child(div().flex_1().min_w_0().h_full().child(self.render_diff(None, cx)))
    }
}

fn with_commit_menu(row: Stateful<Div>, commit: &Commit, cx: &mut Context<GitPane>) -> impl IntoElement + use<> {
    let (this, hash) = (cx.entity(), commit.hash.clone());
    row.context_menu(move |menu, _, _| {
        let run = |label: &'static str, command: &'static [&'static str]| {
            let (this, hash) = (this.clone(), hash.clone());
            PopupMenuItem::new(label).on_click(move |_, _, cx| {
                this.update(cx, |this, cx| this.git(label, &[command, &[&hash]].concat(), cx));
            })
        };
        let (branch, at) = (this.clone(), hash.clone());
        let (reset, to) = (this.clone(), hash.clone());
        let copied = hash.clone();
        menu.item(PopupMenuItem::new("Branch from here").on_click(move |_, _, cx| {
            branch.update(cx, |_, cx| GitPane::new_branch(at.clone(), cx));
        }))
        .item(run("Cherry-pick", &["cherry-pick"]))
        .item(run("Revert", &["revert", "--no-edit"]))
        .item(run("Check out", &["switch", "--detach"]))
        .separator()
        .item(run("Reset the branch here, keeping changes", &["reset", "--mixed"]))
        .item(PopupMenuItem::new("Reset the branch here, discarding changes").on_click(move |_, window, cx| {
            let (question, to) = ("Reset the branch and the files?".to_owned(), to.clone());
            let detail = "Changes that are not committed are lost, and later commits leave the branch.";
            reset.update(cx, |this, cx| {
                this.run_if_sure(question, detail, &["Reset"], window, cx, move |repo| {
                    repo.run(&["reset", "--hard", &to]).map(drop)
                });
            });
        }))
        .separator()
        .item(PopupMenuItem::new("Copy hash").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
        }))
    })
}
