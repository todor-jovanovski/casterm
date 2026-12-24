//! What is behind the chosen row, before going there: an agent's last words, or the lines of a file.

use std::path::Path;

use casterm_proto::request::Kind;
use casterm_proto::{PaneId, paths};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::Find;
use super::items::{Act, Item};
use crate::panes::terminal::{SmallTerminal, TerminalView};
use crate::ui::{elapsed, keys_of};
use crate::window::agents;
use crate::window::commands::Answer;
use crate::window::config::Config;
use crate::window::hub::state;
use crate::window::theme::ActiveTones;

pub enum Glimpse {
    /// A look of its own at a terminal, which leaves that as it is.
    Terminal(PaneId, Entity<SmallTerminal>),
    /// Some lines of a file, and which of them is meant.
    File(Vec<SharedString>, Option<usize>),
}

pub const WIDTH: Pixels = px(320.0);
/// How large terminals and files are drawn, of their size.
const SCALE: f32 = 0.84;
const LINES: usize = 24;
/// Lines before the one that is meant.
const BEFORE: usize = 8;
/// A file larger than this is no text to look at.
const LARGEST: u64 = 2 << 20;

impl Glimpse {
    /// Looks at what an item leads to, beside the window where that takes time.
    pub fn at(act: &Act, window: &mut Window, cx: &mut Context<Find>) -> Task<Option<Self>> {
        match act {
            Act::Pane(pane) if state(cx).panes.get(pane).is_some_and(|pane| pane.content.kind() == Kind::Terminal) => {
                let terminal = cx.new(|cx| TerminalView::new(*pane, window, cx));
                let small = cx.new(|cx| SmallTerminal::new(terminal, SCALE, true, cx));
                Task::ready(Some(Self::Terminal(*pane, small)))
            }
            Act::OpenFile(path, line) => {
                let (path, line) = (path.clone(), *line);
                cx.background_spawn(async move { lines_of(&path, line) })
            }
            _ => Task::ready(None),
        }
    }
}

fn lines_of(path: &Path, line: Option<u32>) -> Option<Glimpse> {
    std::fs::metadata(path).ok().filter(|file| file.len() <= LARGEST)?;
    let text = std::fs::read_to_string(path).ok()?;
    let first = line.map_or(0, |line| (line as usize).saturating_sub(1 + BEFORE));
    let lines = text.lines().skip(first).take(LINES).map(|line| line.replace('\t', "    ").into());
    Some(Glimpse::File(lines.collect(), line.map(|line| (line as usize).saturating_sub(1 + first))))
}

impl Find {
    pub fn render_glimpse(&self, item: &Item, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let aside = v_flex().flex_none().w(WIDTH).h_full().px(px(17.0)).py(px(14.0)).gap(px(5.0)).overflow_hidden();
        let aside = aside.border_l_1().border_color(tones.line).bg(tones.well);
        let title = |words: SharedString| div().truncate().font_weight(FontWeight::MEDIUM).child(words);
        match &self.glimpse {
            Some(Glimpse::Terminal(pane, view)) => {
                let state = state(cx);
                let pane = state.panes.get(pane);
                let agent = pane.and_then(|pane| pane.agent.as_ref());
                let name =
                    agent.map_or_else(|| pane.map(|pane| pane.title.clone().into()).unwrap_or_default(), agents::name);
                aside
                    .child(
                        h_flex()
                            .justify_between()
                            .child(title(name))
                            .children(agent.map(|agent| div().text_color(tones.ink.faint).child(elapsed(agent.since)))),
                    )
                    .children(agent.map(|agent| {
                        div().text_color(tones.ink.soft).text_ellipsis().line_clamp(2).child(agents::words(agent))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .mt_1()
                            .text_color(tones.plain)
                            .child(view.clone().cached(StyleRefinement::default().size_full())),
                    )
                    .children(self.asks_yes_or_no(cx).map(|_| {
                        let keys = keys_of(&Answer, cx);
                        h_flex().gap(px(6.0)).text_color(tones.ink.faint).children(keys).child("answers yes from here")
                    }))
            }
            Some(Glimpse::File(lines, meant)) => {
                let config = &cx.global::<Config>().window;
                let size = px(config.font_size * SCALE);
                let lines = lines.iter().enumerate().map(|(index, line)| {
                    div().whitespace_nowrap().when(Some(index) == *meant, |it| it.bg(tones.select)).child(line.clone())
                });
                aside.child(title(item.title.clone())).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .mt_1()
                        .overflow_hidden()
                        .font_family(config.font.clone())
                        .text_size(size)
                        .line_height(size * config.line_height)
                        .text_color(tones.plain)
                        .children(lines),
                )
            }
            None => {
                let about = match &item.act {
                    Act::Command(_) if item.chord.is_some() => "Its keys work from anywhere".into(),
                    Act::OpenFile(path, _) => SharedString::from(paths::short(path)),
                    _ => item.detail.clone(),
                };
                aside
                    .items_center()
                    .justify_center()
                    .text_center()
                    .text_color(tones.ink.faint)
                    .child(Icon::new(item.icon).size(px(26.0)))
                    .child(
                        div()
                            .mt_1()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tones.ink.text)
                            .child(item.title.clone()),
                    )
                    .child(about)
            }
        }
    }
}
