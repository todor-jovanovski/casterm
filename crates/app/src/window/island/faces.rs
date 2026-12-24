//! What the island says of agents: a light for each while nothing happens, who asks, and who is done.

use casterm_proto::{AgentState, Pane, PaneId, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Island, NARROW};
use crate::ui::{elapsed, keys, keys_of};
use crate::window::agents::{self, Offer};
use crate::window::commands::{FindAnything, NewAgent, NextWaiting};
use crate::window::config::Config;
use crate::window::theme::ActiveTones;
use crate::window::windows;

/// More lights than this say no more than their number.
const LIGHTS: usize = 12;
const LINE: Pixels = px(34.0);
const LONGEST_QUESTION: Pixels = px(340.0);

/// One line, as the island is most of the time.
pub fn line(id: &'static str) -> Stateful<Div> {
    h_flex().id(id).h(LINE).pl(px(14.0)).pr(px(12.0)).gap(px(10.0)).whitespace_nowrap()
}

/// The panes with agents, in the order of their sessions.
pub fn agents_of(state: &State) -> Vec<&Pane> {
    let panes = state.sessions.iter().flat_map(|session| session.panes());
    panes.filter_map(|pane| state.panes.get(&pane)).filter(|pane| pane.agent.is_some()).collect()
}

fn session_of(pane: PaneId, state: &State) -> SharedString {
    let session = state.place(pane).and_then(|(session, _)| state.session(session));
    session.map(|session| session.name.clone()).unwrap_or_default().into()
}

pub fn render_above(sessions: usize, cx: &App) -> impl IntoElement + use<> {
    let key = |key: &str| keys(&Keystroke { key: key.into(), ..Keystroke::default() }, cx);
    let words = h_flex().gap(px(5.0)).text_color(cx.tones().ink.faint).child("Arrows to move,").child(key("enter"));
    line("above")
        .child(if sessions == 1 { "1 session".into() } else { format!("{sessions} sessions") })
        .child(words.child("to go there"))
}

pub fn render_lost(cx: &App) -> impl IntoElement + use<> {
    let icon = Icon::new(IconName::CloudOff).size(px(13.0)).text_color(cx.tones().failed.light);
    line("lost").child(icon).child("Connecting to the daemon")
}

impl Island {
    pub fn render_rest(&self, state: &State, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = agents_of(state);
        let count = |wanted| all.iter().filter(|pane| pane.agent_state() == Some(wanted)).count();
        let asks = count(AgentState::Blocked);
        let others = [(AgentState::Working, "working"), (AgentState::Done, "done"), (AgentState::Failed, "failed")];
        let others = others.map(|(state, word)| (count(state), word)).into_iter().filter(|(count, _)| *count > 0);
        let others: Vec<String> = others.map(|(count, word)| format!("{count} {word}")).collect();
        let tones = *cx.tones();
        let is_tight = self.is_tight();
        let lights: Vec<_> = all
            .iter()
            .filter_map(|pane| pane.agent_state())
            .take(LIGHTS)
            .map(|state| agents::light(state, cx))
            .collect();
        // In a tight room the lights say it, if there are any.
        let says_all = !is_tight || lights.is_empty();
        line("rest")
            .children((!lights.is_empty()).then(|| h_flex().gap(px(6.0)).children(lights)))
            .child(
                h_flex()
                    .children((asks > 0).then(|| {
                        let word = if asks == 1 { "asks" } else { "ask" };
                        div().text_color(tones.asks.ink).child(format!("{asks} {word}"))
                    }))
                    .when(says_all, |line| {
                        let comma = if asks > 0 && !others.is_empty() { ", " } else { "" };
                        let quiet = if asks == 0 && others.is_empty() { "All quiet" } else { "" };
                        line.child(format!("{comma}{}{quiet}", others.join(", ")))
                    }),
            )
            .when(!is_tight, |line| line.children(keys_of(&FindAnything, cx)))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(FindAnything), cx))
    }

    pub fn render_list(&self, state: &State, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let rows = agents_of(state).into_iter().filter_map(|pane| {
            let (id, agent) = (pane.id, pane.agent.as_ref()?);
            let column = |width: f32| div().flex_none().w(px(width)).truncate();
            let row = h_flex()
                .id(("agent", id))
                .h(px(36.0))
                .px(px(11.0))
                .gap(px(10.0))
                .rounded(px(14.0))
                .hover(|row| row.bg(tones.hover))
                .when(self.around.pane == Some(id), |row| row.bg(tones.hover))
                .child(agents::light(agent.state, cx))
                .child(column(82.0).font_weight(FontWeight::MEDIUM).child(agents::name(agent)))
                .child(column(86.0).text_color(tones.ink.faint).child(session_of(id, state)))
                .child(div().flex_1().truncate().text_color(tones.ink.soft).child(agents::words(agent)))
                .child(div().flex_none().text_color(tones.ink.faint).child(elapsed(agent.since)))
                .on_click(move |_, _, cx| windows::go_to(id, cx));
            Some(row)
        });
        let rows: Vec<_> = rows.collect();
        let is_empty = rows.is_empty();
        v_flex()
            .id("agents")
            .w(self.card_width(560.0, window))
            .max_h(px(420.0))
            .overflow_y_scroll()
            .p(px(7.0))
            .children(rows)
            .when(is_empty, |list| {
                let words = h_flex().px(px(11.0)).py_2().gap(px(10.0)).text_color(tones.ink.soft);
                list.child(words.child("No agent is open. Start one:").children(keys_of(&NewAgent, cx)))
            })
    }

    /// What is asked, in the top. Where there is little room, the question comes before the name of who asks it.
    pub fn render_asking(&self, pane: PaneId, state: &State, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let agent = state.panes[&pane].agent.as_ref();
        let (tones, is_narrow) = (*cx.tones(), self.around.room.1 < NARROW);
        let more = self.asking(state).len() - 1;
        line("asking")
            .max_w(self.line_width())
            .child(agents::light(AgentState::Blocked, cx))
            .when(!is_narrow, |line| {
                line.children(agent.map(|agent| div().font_weight(FontWeight::MEDIUM).child(agents::name(agent))))
            })
            .children(agent.map(|agent| {
                div()
                    .min_w_0()
                    .max_w(LONGEST_QUESTION)
                    .truncate()
                    .text_color(tones.asks.ink)
                    .child(agents::words(agent))
            }))
            .children(if self.is_tight() {
                None
            } else {
                agents::answers(pane, state, Offer::YesOrNo, self.around.pane, cx)
            })
            .children(
                (more > 0 && !is_narrow).then(|| div().text_color(tones.ink.faint).child(format!("and {more} more"))),
            )
            .on_click(move |_, _, cx| windows::go_to(pane, cx))
    }

    /// The question in full.
    pub fn render_ask(
        &self,
        pane: PaneId,
        state: &State,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let agent = state.panes[&pane].agent.as_ref();
        let tones = *cx.tones();
        let header = h_flex()
            .gap(px(9.0))
            .child(agents::light(AgentState::Blocked, cx))
            .children(agent.map(|agent| div().font_weight(FontWeight::MEDIUM).child(agents::name(agent))))
            .child(
                div().min_w_0().truncate().text_color(tones.ink.faint).child(format!("in {}", session_of(pane, state))),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("go")
                    .flex_none()
                    .gap(px(7.0))
                    .text_color(tones.ink.soft)
                    .hover(|it| it.text_color(tones.ink.text))
                    .child("Go there")
                    .children(keys_of(&NextWaiting, cx))
                    .on_click(move |_, _, cx| windows::go_to(pane, cx)),
            );
        // The agent's own words say more than the question on its screen, which may only be whether to go on.
        let ask = agent.and_then(|agent| agent.ask.as_ref());
        let asks = ask.filter(|_| agent.is_some_and(|agent| agent.message.is_none()));
        let words = asks.map(|ask| ask.question.clone().into()).or_else(|| agent.map(agents::words));
        let words = words.unwrap_or_default();
        let detail = ask.and_then(|ask| ask.detail.clone()).filter(|detail| !words.contains(detail.as_str()));
        let config = &cx.global::<Config>().window;
        let detail = detail.map(|detail| {
            let detail = div().mb(px(11.0)).px(px(10.0)).py(px(7.0)).rounded_lg().bg(tones.well).child(detail);
            detail.font_family(config.font.clone()).text_size(px(config.font_size)).text_color(tones.ink.soft)
        });
        let answers = agents::answers(pane, state, Offer::All, self.around.pane, cx);
        card(self.card_width(480.0, window))
            .child(header)
            .child(headline(words).text_ellipsis().line_clamp(3))
            .children(detail)
            .children(answers.map(|answers| answers.mt(px(5.0)).flex_wrap()))
    }

    pub fn render_news(&self, pane: PaneId, state: &State, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let agent = state.panes[&pane].agent.as_ref();
        let tones = *cx.tones();
        line("news")
            .max_w(self.line_width())
            .children(agent.map(|agent| agents::light(agent.state, cx)))
            .children(agent.map(|agent| div().font_weight(FontWeight::MEDIUM).child(agents::name(agent))))
            .children(agent.map(|agent| {
                div()
                    .min_w_0()
                    .max_w(LONGEST_QUESTION)
                    .truncate()
                    .text_color(tones.ink.soft)
                    .child(agents::words(agent))
            }))
            .children(keys_of(&NextWaiting, cx))
            .on_click(move |_, _, cx| windows::go_to(pane, cx))
    }
}

/// What has more to say than fits in a line.
pub fn card(width: Pixels) -> Div {
    v_flex().w(width).px(px(16.0)).pt(px(13.0)).pb(px(15.0))
}

pub fn headline(words: impl Into<SharedString>) -> Div {
    div()
        .mt(px(9.0))
        .mb(px(5.0))
        .text_size(px(16.0))
        .line_height(relative(1.3))
        .font_weight(FontWeight::SEMIBOLD)
        .child(words.into())
}
