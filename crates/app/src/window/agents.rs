//! How an agent's state looks, the same wherever it shows: a light, whose color says what its way of burning says again.

use std::time::Duration;

use casterm_proto::{Agent, AgentState, Ask, Pane, PaneId, Request, State};
use gpui_kit::component::h_flex;
use gpui_kit::*;

use super::commands::{Answer, chord_of};
use super::hub::request;
use super::theme::{ActiveTones, Lamp};
use crate::ui::{Pill, pill};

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

/// An agent's own words about its state, or what it asks and what that is about, or else its state in words.
pub fn words(agent: &Agent) -> SharedString {
    own_words(agent).unwrap_or_else(|| state_in_words(agent.state))
}

/// What an agent says itself.
pub fn own_words(agent: &Agent) -> Option<SharedString> {
    if let Some(message) = agent.message.as_ref().filter(|_| agent.state != AgentState::Idle) {
        return Some(capitalized(message).into());
    }
    let Ask { question, detail, .. } = agent.ask.as_ref()?;
    Some(detail.as_ref().map_or_else(|| question.clone(), |detail| format!("{question} {detail}")).into())
}

pub fn state_in_words(state: AgentState) -> SharedString {
    match state {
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
        button.keys(keys.clone().filter(|_| is_lit)).on_click(move |event, _, cx| {
            // The second click of a double one may fall on the next question, which nobody has read.
            if event.click_count() < 2 {
                request(Request::Reply { pane, answer: index + 1 }, cx);
            }
        })
    });
    Some(h_flex().flex_none().gap(px(6.0)).children(buttons.collect::<Vec<_>>()))
}

/// A state as a light: one that asks has a wide glow, one that works breathes, and one that is idle is not lit.
///
/// It is a picture rather than a shape, since the window's scene can change how bright a picture is on its own. Nothing
/// is laid out or drawn anew for an agent that works.
pub fn light(state: AgentState, cx: &App) -> Div {
    let light = div().flex_none().relative().size(px(SIZE));
    let Some(lamp) = lamp(state, cx) else {
        return light.rounded_full().border_1().border_color(cx.tones().cool.faint);
    };
    let picture = svg().absolute().text_color(lamp.light).size(px(WITH_GLOW)).left(px(BESIDE)).top(px(BESIDE));
    let picture = match state {
        AgentState::Blocked => picture.data(ASKS),
        AgentState::Working if !cx.reduce_motion() => picture.data(LIT).with_timed_transformation(breath()),
        _ => picture.data(LIT),
    };
    light.child(picture)
}

const SIZE: f32 = 8.0;
/// The picture has room for the glow around the light.
const WITH_GLOW: f32 = 40.0;
const BESIDE: f32 = (SIZE - WITH_GLOW) / 2.0;

const LIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">
<filter id="glow" x="-2" y="-2" width="5" height="5"><feGaussianBlur stdDeviation="4"/></filter>
<circle cx="20" cy="20" r="5" fill-opacity=".48" filter="url(#glow)"/><circle cx="20" cy="20" r="4"/></svg>"#;
const ASKS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">
<filter id="glow" x="-2" y="-2" width="5" height="5"><feGaussianBlur stdDeviation="5"/></filter>
<circle cx="20" cy="20" r="6.5" fill-opacity=".6" filter="url(#glow)"/><circle cx="20" cy="20" r="4"/></svg>"#;

/// How a light goes down and comes back while an agent works.
fn breath() -> TimedTransformation {
    TimedTransformation::new(Duration::from_millis(1700))
        .from(Transformation::alpha(1.0))
        .to(Transformation::alpha(0.45))
        .with_easing(Easing::EaseInOut)
        .alternate()
        // It changes too slowly for more to be seen.
        .with_max_fps(20.0)
}
