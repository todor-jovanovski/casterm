//! The debugger pane: where the program is stopped, its variables, and what it wrote.

use std::collections::HashMap;

use casterm_proto::request::{DebuggerState, Step, Variable};
use casterm_proto::{PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::config::Config;
use crate::window::hub::Hub;
use crate::window::theme::ActiveTones;

pub struct DebuggerPane {
    pane: PaneId,
    hub: Entity<Hub>,
    input: Entity<InputState>,
    /// The members of values that are open, by the debugger's reference; `None` while they are asked for.
    members: HashMap<i64, Option<Vec<Variable>>>,
    evaluated: Vec<Variable>,
    focus: FocusHandle,
    output: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

/// Values within values are shown this deep.
const DEEPEST: usize = 12;
/// How much of the output is drawn; the rest is above what anyone scrolls to.
const OUTPUT_LINES: usize = 500;

impl DebuggerPane {
    pub fn new(pane: PaneId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Evaluate where the program is stopped"));
        let subscriptions = [
            cx.observe(&hub, |this, hub, cx| {
                // References only hold until the program goes on.
                if hub.read(cx).debugger.stopped.is_none() {
                    this.members.clear();
                    this.evaluated.clear();
                }
                this.output.scroll_to_bottom();
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let expression = input.read(cx).value().trim().to_owned();
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                    this.evaluate(expression, cx);
                }
            }),
        ];
        Self {
            pane,
            hub,
            input,
            members: HashMap::new(),
            evaluated: Vec::new(),
            focus: cx.focus_handle(),
            output: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn evaluate(&mut self, expression: String, cx: &mut Context<Self>) {
        if expression.is_empty() {
            return;
        }
        let name = expression.clone();
        let asked = self.hub.update(cx, |hub, _| hub.ask(Request::Evaluate { expression, frame: 0 }));
        cx.spawn(async move |this, cx| {
            let answer = asked.await.and_then(|value| serde_json::from_value(value).map_err(|error| error.to_string()));
            let value = answer.unwrap_or_else(|error| Variable { name, value: error, kind: None, reference: 0 });
            let _ = this.update(cx, |this, cx| {
                this.evaluated.push(value);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, reference: i64, cx: &mut Context<Self>) {
        if self.members.remove(&reference).is_some() {
            return cx.notify();
        }
        self.members.insert(reference, None);
        let asked = self.hub.update(cx, |hub, _| hub.ask(Request::Variables { reference }));
        cx.spawn(async move |this, cx| {
            let members = asked.await.ok().and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.members.insert(reference, Some(members));
                cx.notify();
            });
        })
        .detach();
    }

    fn render_variable(&self, variable: &Variable, depth: usize, rows: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let reference = variable.reference;
        let open = self.members.get(&reference);
        let icon = if open.is_some() { IconName::ChevronDown } else { IconName::ChevronRight };
        rows.push(
            h_flex()
                .id(("variable", rows.len()))
                .pl(px(8.0 + 14.0 * depth as f32))
                .pr_2()
                .py(px(2.0))
                .gap_1p5()
                .when(reference > 0, |row| {
                    row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.toggle(reference, cx)))
                })
                .hover(|row| row.bg(cx.tones().raised.opacity(0.6)))
                .child(div().flex_none().w(px(14.0)).children((reference > 0).then(|| Icon::new(icon).xsmall())))
                .child(div().flex_none().text_color(cx.theme().info).child(variable.name.clone()))
                .child(div().truncate().child(variable.value.clone()))
                .children(
                    variable
                        .kind
                        .clone()
                        .map(|kind| div().flex_none().text_xs().text_color(cx.tones().faint).child(kind)),
                )
                .into_any_element(),
        );
        if let Some(Some(members)) = open.filter(|_| depth < DEEPEST && reference > 0) {
            members.iter().for_each(|member| self.render_variable(member, depth + 1, rows, cx));
        }
    }

    fn render_controls(&self, state: &DebuggerState, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (runs, stopped) = (state.run.is_some(), state.stopped.is_some());
        let button = |name: &'static str, icon: IconName, tip: &'static str, step: Step, on: bool| {
            Button::new(name).ghost().small().icon(Icon::new(icon)).tooltip(tip).disabled(!on).on_click(cx.listener(
                move |this, _, _, cx| this.hub.update(cx, |hub, cx| hub.request(Request::Debug { step }, cx)),
            ))
        };
        let words: SharedString = match (&state.run, &state.stopped) {
            (None, _) => "Nothing is being debugged".into(),
            (Some(run), None) => format!("{run} is running").into(),
            (Some(run), Some(why)) => format!("{run} stopped: {why}").into(),
        };
        h_flex()
            .flex_none()
            .h(px(36.0))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(if stopped || !runs {
                button("continue", IconName::Play, "Continue", Step::Continue, stopped)
            } else {
                button("pause", IconName::Pause, "Pause", Step::Pause, runs)
            })
            .child(button("over", IconName::RedoDot, "Step over", Step::Over, stopped))
            .child(button("into", IconName::ArrowDownToDot, "Step into", Step::Into, stopped))
            .child(button("out", IconName::ArrowUpFromDot, "Step out", Step::Out, stopped))
            .child(button("stop", IconName::Square, "Stop", Step::Stop, runs))
            .child(div().px_2().truncate().text_sm().text_color(cx.theme().muted_foreground).child(words))
    }

    fn render_frames(&self, state: &DebuggerState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let row = |(index, frame): (usize, &casterm_proto::request::Frame)| {
            let file =
                frame.path.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned());
            let place = file.map(|file| format!("{file}:{}", frame.line)).unwrap_or_default();
            let (path, line, pane) = (frame.path.clone(), frame.line, self.pane);
            h_flex()
                .id(("frame", index))
                .px_2()
                .py(px(2.0))
                .gap_2()
                .cursor_pointer()
                .hover(|row| row.bg(cx.tones().raised.opacity(0.6)))
                .when(index == 0, |row| row.text_color(cx.theme().warning))
                .child(div().truncate().child(frame.name.clone()))
                .child(div().flex_none().text_xs().text_color(cx.tones().faint).child(place))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(path) = &path else { return };
                    let target = path.to_string_lossy().into_owned();
                    let request = Request::Open { target, line: Some(line), pane: Some(pane), cwd: None };
                    this.hub.update(cx, |hub, cx| hub.request(request, cx));
                }))
                .into_any_element()
        };
        state.frames.iter().enumerate().map(row).collect()
    }
}

impl Focusable for DebuggerPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DebuggerPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.hub.read(cx).debugger.clone();
        let mut variables = Vec::new();
        for variable in self.evaluated.clone().iter().chain(&state.variables) {
            self.render_variable(variable, 0, &mut variables, cx);
        }
        let frames = self.render_frames(&state, cx);
        let lines: Vec<&str> = state.output.lines().collect();
        let output = lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n");
        let column = |id: &'static str| v_flex().id(id).flex_1().min_w_0().h_full().overflow_y_scroll().py_1();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .text_sm()
            .child(self.render_controls(&state, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(column("frames").border_r_1().border_color(cx.theme().border).children(frames))
                    .child(column("variables").children(variables)),
            )
            .child(
                div()
                    .id("output")
                    .flex_none()
                    .h(relative(0.4))
                    .overflow_y_scroll()
                    .track_scroll(&self.output)
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .p_3()
                    .font_family(cx.global::<Config>().window.font.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(output),
            )
            .child(
                div()
                    .flex_none()
                    .p_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(Input::new(&self.input).small().appearance(false)),
            )
    }
}
