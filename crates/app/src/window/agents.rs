//! How an agent's state looks, the same wherever it shows: a light, whose color says what its way of burning says again.

use std::f32::consts::TAU;
use std::sync::LazyLock;
use std::time::Instant;

use casterm_proto::{Agent, AgentState, Ask, Pane, PaneId, Request, State};
use gpui_kit::component::h_flex;
use gpui_kit::*;

use super::commands::{Answer, chord_of};
use super::hub::request;
use super::light::glow;
use super::theme::{ActiveTones, Lamp};
use crate::ui::{Pill, pill};

/// How long a light takes to go down and come back while an agent works.
const BREATH: f32 = 3.4;

/// The light of a state; none where an agent is idle.
pub fn lamp(state: AgentState, cx: &App) -> Option<Lamp<Hsla>> {
    let tones = cx.tones();
    match state {
        AgentState::Blocked => Some(tones.asks),
        AgentState::Failed => Some(tones.failed),
        AgentState::Done => Some(tones.done),
        AgentState::Working => Some(tones.works),
        AgentState::Idle => None,
    }
}

/// An agent's name as its makers write it, such as Claude Code.
pub fn name(agent: &Agent) -> SharedString {
    agent.name.split('-').map(capitalized).collect::<Vec<_>>().join(" ").into()
}

fn capitalized(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// An agent's own words about its state, or its state in words.
pub fn words(agent: &Agent) -> SharedString {
    if let Some(message) = agent.message.as_ref().filter(|_| agent.state != AgentState::Idle) {
        return capitalized(message).into();
    }
    match agent.state {
        AgentState::Idle => "Idle",
        AgentState::Working => "Working",
        AgentState::Blocked => "Asks you something",
        AgentState::Done => "Done",
        AgentState::Failed => "Failed",
    }
    .into()
}

/// The agent that is answered by a key from wherever the user is: the one they are in if it asks, or else the one that has
/// waited longest.
pub fn next_to_answer(state: &State, here: Option<PaneId>) -> Option<PaneId> {
    let asks = |pane: &PaneId| state.panes.get(pane).is_some_and(|pane| ask_of(pane).is_some());
    here.filter(asks).or_else(|| state.waiting().into_iter().find(asks))
}

pub fn ask_of(pane: &Pane) -> Option<&Ask> {
    pane.agent.as_ref()?.ask.as_ref()
}

/// Which answers are offered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// All, in their own words.
    All,
    /// What lets the agent go on and what does not, where the question is about that.
    YesOrNo,
}

/// The answers to an agent's question as buttons, none where it has none that can be given from elsewhere.
pub fn answers(pane: PaneId, state: &State, offer: Offer, here: Option<PaneId>, cx: &App) -> Option<Div> {
    let ask = ask_of(state.panes.get(&pane)?)?;
    if offer == Offer::YesOrNo && !ask.is_yes_or_no() {
        return None;
    }
    let keys = chord_of(&Answer, cx).filter(|_| ask.is_yes_or_no() && next_to_answer(state, here) == Some(pane));
    let last = ask.answers.len() - 1;
    let offered =
        ask.answers.iter().enumerate().filter(|(index, _)| offer == Offer::All || *index == 0 || *index == last);
    let buttons = offered.map(|(index, words)| {
        // What comes behind a dot only says more about it, and behind a comma where the answer is yes or no.
        let end = if offer == Offer::All { " · " } else { "," };
        let words = words.split(end).next().unwrap_or(words);
        let is_lit = index == 0 && ask.is_yes_or_no();
        let button = pill(("answer", index), words.to_owned(), if is_lit { Pill::Lit } else { Pill::Soft });
        let button = if offer == Offer::All { button.large() } else { button };
        button
            .keys(keys.clone().filter(|_| is_lit))
            .on_click(move |_, _, cx| request(Request::Reply { pane, answer: index + 1 }, cx))
    });
    Some(h_flex().flex_none().gap(px(6.0)).children(buttons.collect::<Vec<_>>()))
}

/// A state as a light: one that asks has a wide glow, one that works breathes, and one that is idle is not lit.
pub fn light(state: AgentState, cx: &App) -> Div {
    let light = div().flex_none().size(px(8.0)).rounded_full();
    let Some(lamp) = lamp(state, cx) else {
        return light.border_1().border_color(cx.tones().cool.faint);
    };
    let around = if state == AgentState::Blocked {
        glow(lamp.light.opacity(0.46), 5.5, 2.0)
    } else {
        glow(lamp.light.opacity(0.48), 4.0, 1.0)
    };
    let burns = if state == AgentState::Working { breath(cx) } else { 1.0 };
    light.bg(lamp.light).shadow(vec![around]).opacity(burns)
}

/// How bright a light is that breathes, which all do as one.
fn breath(cx: &App) -> f32 {
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    if cx.reduce_motion() {
        return 1.0;
    }
    let seconds = BEGAN.elapsed().as_secs_f32() % BREATH;
    0.725 + 0.275 * (seconds / BREATH * TAU).cos()
}
