//! Something that happened, as a line that goes again, with what can be done about it.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::Island;
use super::faces::{card, line};
use crate::ui::{Pill, pill};
use crate::window::theme::ActiveTones;

#[derive(Clone)]
pub struct Note {
    words: SharedString,
    icon: IconName,
    is_failure: bool,
    /// What can be done about it.
    act: Option<(SharedString, Act)>,
    /// When it goes; one that waits for the user stays.
    until: Option<Instant>,
}

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

const STAYS: Duration = Duration::from_secs(4);
/// What went wrong takes longer to read.
const FAILURE_STAYS: Duration = Duration::from_secs(8);
/// Older ones are no news any more.
const MOST: usize = 3;

impl Note {
    pub fn new(words: impl Into<SharedString>) -> Self {
        Self {
            words: words.into(),
            icon: IconName::Info,
            is_failure: false,
            act: None,
            until: Some(Instant::now() + STAYS),
        }
    }

    /// Something the user asked for is done.
    pub fn done(words: impl Into<SharedString>) -> Self {
        Self { icon: IconName::Check, ..Self::new(words) }
    }

    pub fn failure(words: impl Into<SharedString>) -> Self {
        let until = Some(Instant::now() + FAILURE_STAYS);
        Self { icon: IconName::TriangleAlert, is_failure: true, until, ..Self::new(words) }
    }

    /// Offers something to do about it.
    pub fn offering(self, words: impl Into<SharedString>, act: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { act: Some((words.into(), Rc::new(act))), ..self }
    }

    /// Has it stay until the user does something about it.
    pub fn that_stays(self) -> Self {
        Self { until: None, ..self }
    }
}

impl Island {
    pub fn say(&mut self, note: Note, cx: &mut Context<Self>) {
        // Said again, it is no other one.
        self.notes.retain(|known| known.words != note.words);
        if let Some(until) = note.until {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(until.saturating_duration_since(Instant::now())).await;
                let _ = this.update(cx, |this, cx| this.retire_notes(cx));
            })
            .detach();
        }
        self.notes.push(note);
        self.notes.drain(..self.notes.len().saturating_sub(MOST));
        cx.notify();
    }

    /// Lets go of notes that were there long enough, but for one the user is reading.
    pub fn retire_notes(&mut self, cx: &mut Context<Self>) {
        if !self.pointing.is_there {
            let now = Instant::now();
            self.notes.retain(|note| note.until.is_none_or(|until| until > now));
            cx.notify();
        }
    }

    /// The last thing that happened: in a line, and whole while it is pointed at.
    pub fn render_note(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let Some(note) = self.notes.last() else { return div().into_any_element() };
        let icon = Icon::new(note.icon).size(px(13.0));
        let icon = if note.is_failure { icon.text_color(tones.failed.light) } else { icon.text_color(tones.ink.faint) };
        let words = note.words.clone();
        let act = note.act.clone().map(|(words, act)| {
            pill("act", words, Pill::Soft).on_click(cx.listener(move |this, _, window, cx| {
                this.notes.pop();
                act(window, cx);
                cx.notify();
            }))
        });
        if self.pointing.is_there {
            let words = div().id("words").max_h(px(300.0)).overflow_y_scroll().child(words);
            let first = h_flex().items_start().gap(px(10.0)).child(div().pt(px(3.0)).child(icon)).child(words.flex_1());
            return card(self.card_width(480.0, window))
                .gap(px(10.0))
                .child(first)
                .children(act.map(|act| h_flex().child(act)))
                .into_any_element();
        }
        let first = words.lines().next().unwrap_or_default().to_owned();
        let widest = self.line_width().min(px(460.0));
        line("note")
            .max_w(widest)
            .child(icon)
            .child(div().min_w_0().truncate().child(first))
            .when(note.act.is_some(), |line| line.pr(px(5.0)))
            .children(act)
            .into_any_element()
    }
}
