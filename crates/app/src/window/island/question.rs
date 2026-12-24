//! What has to be known before something goes on, such as what becomes of text that cannot be saved.

use std::time::{Duration, Instant};

use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::faces::{card, headline};
use super::{Island, Opened};
use crate::ui::{Pill, pill};
use crate::window::commands::ISLAND;
use crate::window::theme::ActiveTones;

pub struct Question {
    question: SharedString,
    detail: SharedString,
    choices: &'static [&'static str],
    /// The one Enter takes: the first, until the user goes to another.
    chosen: usize,
    choose: flume::Sender<usize>,
    /// When it came, or the user last typed something that is no answer to it.
    since: Instant,
}

/// Whoever goes on typing has not seen it yet, and their Enter is meant for what they were typing into.
const READ_AFTER: Duration = Duration::from_millis(300);
/// What leaves everything as it is.
const LEAVE: &str = "Cancel";

/// Asks the user what to do, and answers with the place of what they chose, or with `None` when they leave everything as
/// it is. Enter does the first, once the user can have read what they are asked.
pub fn ask_which<D: Into<SharedString>>(
    question: String,
    detail: D,
    choices: &'static [&'static str],
    window: &mut Window,
    cx: &mut App,
) -> impl Future<Output = Option<usize>> + use<D> {
    let (choose, chosen) = flume::bounded(1);
    if let Some(island) = super::of(window, cx) {
        let (question, detail) = (question.into(), detail.into());
        let question = Question { question, detail, choices, chosen: 0, choose, since: now(cx) };
        island.update(cx, |island, cx| island.open(Opened::Question(question), window, cx));
    }
    // A question that is closed otherwise lets go of `choose`.
    async move { chosen.recv_async().await.ok() }
}

impl Question {
    pub fn render(&self, focus: &FocusHandle, cx: &mut Context<Island>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let buttons = self.choices.iter().copied().chain([LEAVE]).enumerate().map(|(index, words)| {
            let kind = if index == 0 { Pill::Main } else { Pill::Soft };
            let button = pill(words, words, kind)
                .large()
                .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx)));
            let ring = vec![BoxShadow::new(px(0.0), px(0.0), tones.asks.light.opacity(0.6)).spread_radius(px(2.0))];
            div().rounded_full().when(index == self.chosen && index > 0, |it| it.shadow(ring)).child(button)
        });
        card(px(480.0))
            .key_context(ISLAND)
            .track_focus(focus)
            .on_key_down(cx.listener(Island::key_in_question))
            .child(headline(self.question.clone()).mt(px(3.0)))
            .child(div().mb(px(13.0)).text_color(tones.ink.soft).child(self.detail.clone()))
            .child(h_flex().gap(px(7.0)).children(buttons.collect::<Vec<_>>()))
    }
}

impl Island {
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Opened::Question(question)) = &self.opened
            && index < question.choices.len()
        {
            let _ = question.choose.try_send(index);
        }
        self.close(window, cx);
    }

    fn key_in_question(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Opened::Question(question)) = &mut self.opened else { return };
        let (last, now) = (question.choices.len(), now(cx));
        let is_read = now.duration_since(question.since) >= READ_AFTER;
        let step = |by: usize| (question.chosen + by) % (last + 1);
        match (event.keystroke.key.as_str(), event.keystroke.modifiers.shift) {
            ("enter", _) if is_read => {
                let chosen = question.chosen;
                self.choose(chosen, window, cx);
            }
            ("escape", _) => self.close(window, cx),
            ("tab", false) | ("right", _) => question.chosen = step(1),
            ("tab", true) | ("left", _) => question.chosen = step(last),
            ("enter", _) => question.since = now,
            _ => {
                question.since = now;
                return;
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// The time as tests have it too.
fn now(cx: &App) -> Instant {
    cx.background_executor().now()
}
