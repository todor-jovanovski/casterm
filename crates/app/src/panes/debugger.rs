//! The debugger pane: where the program is stopped, its variables, and what it wrote.

use std::collections::HashMap;
use std::path::PathBuf;

use casterm_proto::debugger::{DebuggerState, Frame, Program, Variable};
use casterm_proto::request::Debugging;
use casterm_proto::{Event, PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::ui::{Looks, bar, icon_button, section};
use crate::window::config::Config;
use crate::window::hub::{self, Hub, HubEvent, ask, request};
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct DebuggerPane {
    pane: PaneId,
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
    pub fn new(pane: PaneId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Evaluate where the program is stopped"));
        let subscriptions = [
            cx.subscribe(&Hub::of(cx), |this, _, event: &HubEvent, cx| {
                let HubEvent::Daemon(Event::Debugger(state)) = event else { return };
                // References only hold until the program goes on.
                if this.program(state, cx).is_none_or(|program| program.stopped.is_none()) {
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
            input,
            members: HashMap::new(),
            evaluated: Vec::new(),
            focus: cx.focus_handle(),
            output: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The program the pane is about: that of its session's project, or one that an agent of the session debugs elsewhere.
    fn program<'a>(&self, debugger: &'a DebuggerState, cx: &App) -> Option<&'a Program> {
        let state = hub::state(cx);
        let session = state.session(state.place(self.pane)?.0)?;
        let panes = session.panes();
        let is_near = |program: &&Program| program.agent.is_some_and(|agent| panes.contains(&agent));
        let own = debugger.program(&session.root);
        // Of two, the one that goes on.
        own.filter(|it| it.runs).or_else(|| debugger.programs.iter().rev().find(is_near)).or(own)
    }

    /// Where the project of that program starts.
    fn project(&self, cx: &App) -> Option<PathBuf> {
        let debugger = Hub::of(cx).read(cx).debugger.clone();
        self.program(&debugger, cx).map(|program| program.root.clone())
    }

    fn evaluate(&mut self, expression: String, cx: &mut Context<Self>) {
        if expression.is_empty() {
            return;
        }
        let name = expression.clone();
        let action = Debugging::Eval { expression, frame: None };
        let asked = ask(Request::Debug { cwd: self.project(cx), pane: None, action }, cx);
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
        let asked = ask(Request::Variables { cwd: self.project(cx), reference }, cx);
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
                    row.choice(false, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle(reference, cx)))
                })
                .child(div().flex_none().w(px(14.0)).children((reference > 0).then(|| Icon::new(icon).xsmall())))
                .child(div().flex_none().text_color(cx.theme().info).child(variable.name.clone()))
                .child(div().truncate().child(variable.value.clone()))
                .children(
                    variable
                        .kind
                        .clone()
                        .map(|kind| div().flex_none().text_xs().text_color(cx.tones().ink.faint).child(kind)),
                )
                .into_any_element(),
        );
        if let Some(Some(members)) = open.filter(|_| depth < DEEPEST && reference > 0) {
            members.iter().for_each(|member| self.render_variable(member, depth + 1, rows, cx));
        }
    }
}

fn render_controls(program: &Program, cx: &App) -> impl IntoElement + use<> {
    let (runs, stopped) = (program.runs, program.stopped.is_some());
    let button = |icon: IconName, tip: &'static str, action: Debugging, on: bool| {
        let (button, cwd) = (icon_button(tip, icon, tip).disabled(!on), Some(program.root.clone()));
        button.on_click(move |_, _, cx| {
            request(Request::Debug { cwd: cwd.clone(), pane: None, action: action.clone() }, cx);
        })
    };
    // Where it is stopped, the program waits for the user as an agent would.
    let ink = if stopped { cx.tones().asks.ink } else { cx.tones().ink.faint };
    let words: SharedString = match &program.stopped {
        _ if program.name.is_empty() => "Nothing is being debugged".into(),
        Some(why) => format!("{} stopped: {why}", program.name).into(),
        None if runs => format!("{} is running", program.name).into(),
        None => format!("{} has ended", program.name).into(),
    };
    bar()
        .gap_1()
        .child(if stopped || !runs {
            button(IconName::Play, "Continue", Debugging::Continue, stopped)
        } else {
            button(IconName::Pause, "Pause", Debugging::Pause, runs)
        })
        .child(button(IconName::RedoDot, "Step over", Debugging::Over, stopped))
        .child(button(IconName::ArrowDownToDot, "Step into", Debugging::Into, stopped))
        .child(button(IconName::ArrowUpFromDot, "Step out", Debugging::Out, stopped))
        .child(button(IconName::Square, "Stop", Debugging::Stop, runs))
        .child(div().px_2().truncate().text_color(ink).child(words))
}

/// A frame of the stack, whose line a click shows beside the pane.
fn render_frame(index: usize, frame: &Frame, pane: PaneId, cx: &App) -> impl IntoElement + use<> {
    let file = frame.path.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy());
    let place = file.map(|file| format!("{file}:{}", frame.line)).unwrap_or_default();
    let (path, line) = (frame.path.clone(), frame.line);
    h_flex()
        .id(("frame", index))
        .px_2()
        .py(px(2.0))
        .gap_2()
        .choice(false, cx)
        .when(index == 0, |row| row.text_color(cx.tones().asks.ink))
        .child(div().truncate().child(frame.name.clone()))
        .child(div().flex_none().text_xs().text_color(cx.tones().ink.faint).child(place))
        .on_click(move |_, _, cx| {
            if let Some(path) = &path {
                windows::open(Request::open(path, Some(line), Some(pane)), cx);
            }
        })
}

impl Focusable for DebuggerPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DebuggerPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let debugger = Hub::of(cx).read(cx).debugger.clone();
        let nothing = Program::default();
        let program = self.program(&debugger, cx).unwrap_or(&nothing);
        let mut variables = Vec::new();
        for variable in self.evaluated.iter().chain(&program.variables) {
            self.render_variable(variable, 0, &mut variables, cx);
        }
        let frames: Vec<_> =
            program.frames.iter().enumerate().map(|(index, frame)| render_frame(index, frame, self.pane, cx)).collect();
        let above = program.output.rmatch_indices('\n').nth(OUTPUT_LINES).map_or(0, |(at, _)| at + 1);
        let output = program.output[above..].to_owned();
        let column =
            |id: &'static str| v_flex().id(id).flex_1().min_w_0().h_full().overflow_y_scroll().px(px(7.0)).py_1();
        let well = || div().flex_none().mx(px(10.0)).mb(px(10.0)).rounded(px(10.0)).bg(cx.tones().well);
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .text_sm()
            .child(render_controls(program, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(column("frames").child(section("Stack", cx)).children(frames))
                    .child(column("variables").child(section("Variables", cx)).children(variables)),
            )
            .child(
                well()
                    .id("output")
                    .h(relative(0.4))
                    .overflow_y_scroll()
                    .track_scroll(&self.output)
                    .p_3()
                    .font_family(cx.global::<Config>().window.font.clone())
                    .text_color(cx.theme().muted_foreground)
                    .child(output),
            )
            .child(well().p_1().child(Input::new(&self.input).small().appearance(false)))
    }
}
