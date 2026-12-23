//! Finding text in a terminal and its scrollback, from the newest match up.

use casterm_term::Engine;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::*;

use super::TerminalView;
use crate::ui::{Looks, icon_button};
use crate::window::commands::Find;

pub struct Finding {
    input: Entity<InputState>,
    /// The selected match's place among all of them.
    found: Option<(usize, usize)>,
    _events: Subscription,
}

impl TerminalView {
    pub fn toggle_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return self.end_find(window, cx);
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |view, input, event, window, cx| match event {
            InputEvent::Change => view.find_next(true, cx),
            InputEvent::PressEnter { shift, .. } => view.find_next(!shift, cx),
            InputEvent::Blur if input.read(cx).value().is_empty() => view.end_find(window, cx),
            _ => {}
        });
        self.finding = Some(Finding { input, found: None, _events: events });
        cx.notify();
    }

    fn find_next(&mut self, older: bool, cx: &mut Context<Self>) {
        let (Some(engine), Some(finding)) = (&mut self.engine, &mut self.finding) else { return };
        let text = finding.input.read(cx).value();
        finding.found = if text.is_empty() {
            engine.end_find();
            None
        } else {
            engine.find(&text, older).ok().flatten()
        };
        cx.notify();
    }

    fn end_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = None;
        self.with_engine(cx, Engine::end_find);
        self.focus.focus(window, cx);
    }

    pub fn render_finding(&self, finding: &Finding, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = match finding.found {
            Some((at, total)) => format!("{at} of {total}"),
            None => "none".into(),
        };
        h_flex()
            .absolute()
            .top_2()
            .right_3()
            .gap_1()
            .p_1()
            .floating(cx)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    view.end_find(window, cx);
                }
            }))
            .child(Input::new(&finding.input).small().w(px(200.0)).appearance(false))
            .child(div().px_1().text_xs().text_color(cx.theme().muted_foreground).child(count))
            .child(
                icon_button("older", IconName::ChevronUp, "The one before")
                    .on_click(cx.listener(|view, _, _, cx| view.find_next(true, cx))),
            )
            .child(
                icon_button("newer", IconName::ChevronDown, "The one after")
                    .on_click(cx.listener(|view, _, _, cx| view.find_next(false, cx))),
            )
    }
}
