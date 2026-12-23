//! How an agent's state looks, the same wherever it shows: a light, whose color says what its way of burning says again.

use std::f32::consts::TAU;
use std::sync::LazyLock;
use std::time::Instant;

use casterm_proto::{Agent, AgentState};
use gpui_kit::*;

use super::light::glow;
use super::theme::{ActiveTones, Lamp};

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

/// An agent's name as its makers write it.
pub fn name(agent: &Agent) -> SharedString {
    let mut letters = agent.name.chars();
    let first = letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>());
    first.unwrap_or_default().into()
}

/// An agent's own words about its state, or its state in words.
pub fn words(agent: &Agent) -> SharedString {
    if let Some(message) = agent.message.as_ref().filter(|_| agent.state != AgentState::Idle) {
        return message.clone().into();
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
