//! How an agent's state looks, the same wherever it shows.

use casterm_proto::AgentState;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

use super::theme::ActiveTones;

/// Braille dots that turn, as agents themselves show work.
const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠇"];

pub fn color(state: AgentState, cx: &App) -> Hsla {
    match state {
        AgentState::Blocked => cx.theme().warning,
        AgentState::Failed => cx.theme().danger,
        AgentState::Done => cx.theme().success,
        AgentState::Working => cx.theme().info,
        AgentState::Idle => cx.tones().ink.faint,
    }
}

/// An agent's own words about its state, or its state in words.
pub fn words(state: AgentState, message: Option<&str>) -> SharedString {
    if let Some(message) = message.filter(|_| state != AgentState::Idle) {
        return message.to_owned().into();
    }
    match state {
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Blocked => "waits for you",
        AgentState::Done => "done",
        AgentState::Failed => "failed",
    }
    .into()
}

pub fn dot(state: AgentState, cx: &App) -> Div {
    div().flex_none().size(px(7.0)).rounded_full().bg(color(state, cx))
}

/// A state as a mark: a spinner while it works, which turns with `tick`, and a dot otherwise.
pub fn mark(state: AgentState, tick: usize, cx: &App) -> Div {
    let mark = div().flex_none().w(px(10.0)).flex().items_center().justify_center();
    match state {
        AgentState::Working => mark.text_color(color(state, cx)).child(SPINNER[tick % SPINNER.len()]),
        _ => mark.child(dot(state, cx)),
    }
}
