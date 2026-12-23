//! A diff, whose hunks and lines can be staged on their own.

use casterm_git::{DiffLine, FileDiff, Origin};
use gpui_kit::component::{ActiveTheme, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::GitPane;
use crate::window::config::Config;
use crate::window::theme::ActiveTones;

const LINE: Pixels = px(20.0);

/// A row of the drawn diff.
#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Hunk(usize, usize),
    Line(usize, usize, usize),
}

impl GitPane {
    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (file, diff) in self.diff.iter().enumerate() {
            rows.push(Row::File(file));
            for (hunk, content) in diff.hunks.iter().enumerate() {
                rows.push(Row::Hunk(file, hunk));
                rows.extend((0..content.lines.len()).map(|line| Row::Line(file, hunk, line)));
            }
        }
        rows
    }

    /// Draws the diff. `staged` says which side it is of, for a change in the checkout, and is `None` for a commit's.
    pub(super) fn render_diff(&self, staged: Option<bool>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = self.rows();
        let font = cx.global::<Config>().window.font.clone();
        let list = uniform_list(
            "diff",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.map(|index| this.render_diff_row(index, rows[index], staged, cx)).collect::<Vec<_>>()
            }),
        );
        v_flex().size_full().font_family(font).text_size(px(12.5)).child(list.size_full())
    }

    fn render_diff_row(&self, index: usize, row: Row, staged: Option<bool>, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::File(file) => {
                let diff = &self.diff[file];
                let (added, removed) = diff.counts();
                h_flex()
                    .h(LINE)
                    .w_full()
                    .px_3()
                    .gap_3()
                    .bg(cx.tones().raised)
                    .child(div().truncate().child(diff.path.clone()))
                    .child(div().text_color(cx.theme().success).child(format!("+{added}")))
                    .child(div().text_color(cx.theme().danger).child(format!("-{removed}")))
                    .when(diff.binary, |row| row.child("binary"))
                    .into_any_element()
            }
            Row::Hunk(file, hunk) => self.render_hunk(index, file, hunk, staged, cx),
            Row::Line(file, hunk, line) => {
                self.render_line(index, (hunk, line), &self.diff[file].hunks[hunk].lines[line], staged.is_some(), cx)
            }
        }
    }

    fn render_hunk(
        &self,
        index: usize,
        file: usize,
        hunk: usize,
        staged: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = &self.diff[file].hunks[hunk];
        let chosen = self.lines.iter().filter(|(of, _)| *of == hunk).count();
        let what = if chosen > 0 { format!("{chosen} lines") } else { "hunk".into() };
        let button = |id: &'static str, label: String, to_index: bool, reverse: bool| {
            Button::new((id, index)).ghost().xsmall().label(label).on_click(cx.listener(move |this, _, _, cx| {
                this.apply(file, hunk, to_index, reverse, cx);
            }))
        };
        h_flex()
            .h(LINE)
            .w_full()
            .px_3()
            .gap_2()
            .bg(cx.theme().info.opacity(0.08))
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_none().child(format!("@@ {} ", content.new_start)))
            .child(div().flex_1().truncate().child(content.section.clone()))
            .children(match staged {
                Some(true) => vec![button("unstage", format!("Unstage {what}"), true, true)],
                Some(false) => vec![
                    button("discard", format!("Discard {what}"), false, true),
                    button("stage", format!("Stage {what}"), true, false),
                ],
                None => Vec::new(),
            })
            .into_any_element()
    }

    fn render_line(
        &self,
        index: usize,
        place: (usize, usize),
        line: &DiffLine,
        choosable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (sign, color) = match line.origin {
            Origin::Added => ("+", Some(cx.theme().success)),
            Origin::Removed => ("-", Some(cx.theme().danger)),
            Origin::Context => (" ", None),
        };
        let chosen = self.lines.contains(&place);
        let number = |number: Option<usize>| {
            div()
                .flex_none()
                .w(px(44.0))
                .text_right()
                .text_color(cx.tones().faint)
                .child(number.map(|number| number.to_string()).unwrap_or_default())
        };
        h_flex()
            .id(("line", index))
            .h(LINE)
            .w_full()
            .gap_2()
            .when_some(color, |row, color| row.bg(color.opacity(if chosen { 0.3 } else { 0.11 })))
            .child(number(line.old))
            .child(number(line.new))
            .child(div().flex_none().w(px(10.0)).when_some(color, |it, color| it.text_color(color)).child(sign))
            .child(div().whitespace_nowrap().child(line.text.replace('\t', "    ")))
            .when(choosable && color.is_some(), |row| {
                row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if !this.lines.remove(&place) {
                        this.lines.insert(place);
                    }
                    cx.notify();
                }))
            })
            .into_any_element()
    }

    /// Stages, unstages or discards a hunk, or the lines chosen in it.
    fn apply(&mut self, file: usize, hunk: usize, to_index: bool, reverse: bool, cx: &mut Context<Self>) {
        let chosen: Vec<usize> = self.lines.iter().filter(|(of, _)| *of == hunk).map(|(_, line)| *line).collect();
        let only = (!chosen.is_empty()).then_some(chosen.as_slice());
        let patch = self.diff.get(file).and_then(|diff: &FileDiff| diff.patch(hunk, only, reverse));
        if let Some(patch) = patch {
            self.run("Applying", cx, move |repo| repo.apply(&patch, to_index, reverse));
        }
    }
}
