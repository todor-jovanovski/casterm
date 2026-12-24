//! The sidebar, which is not there until it is called: this window's sessions with their agents, or every agent there is,
//! those that wait for the user first. It lies on the ground beside the panes, without a surface of its own.

use casterm_proto::request::Kind;
use casterm_proto::{AgentState, Pane, Request, Session, SessionId, State};
use gpui_kit::assets::IconName;
use gpui_kit::base::motion::spring;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::agents::{self, Offer};
use super::commands::{Cast, OpenFolder};
use super::hub::{request, state};
use super::island::agents_of;
use super::light;
use super::motion::{self, fade};
use super::theme::ActiveTones;
use super::top::{DraggedTab, HEIGHT};
use super::windows;
use super::workspace::{Workspace, rename_session};
use crate::panes::TOOLS;
use crate::ui::{DragLabel, elapsed, icon_button, keys_of, width_of, written};

pub const WIDTH: Pixels = px(264.0);
/// Beside the rows, and beside what is in them.
const ASIDE: f32 = 10.0;
/// What a row's second line begins behind, which is the light over it.
const LIGHT: f32 = 17.0;

const SESSION: f32 = 30.0;
const AGENT: f32 = 34.0;
const LINE: f32 = 17.0;
const ANSWERS: f32 = 33.0;
const TITLE: f32 = 27.0;
const NEW: f32 = 32.0;
/// Between two groups, and between two rows of one.
const APART: f32 = 13.0;
const TOGETHER: f32 = 2.0;

/// The sidebar as the user left it.
#[derive(Default)]
pub struct Sidebar {
    pub is_open: bool,
    view: View,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum View {
    #[default]
    Sessions,
    Agents,
}

#[derive(Clone)]
struct DraggedSession {
    id: SessionId,
    name: SharedString,
}

/// A row at a place of its own, to which it glides as others come and go.
struct Row {
    id: ElementId,
    /// How far it is from the one before.
    apart: f32,
    height: f32,
    content: AnyElement,
}

impl Workspace {
    /// The sidebar, or what is left of it while it goes.
    pub fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown = fade("sidebar", self.is_beside(), motion::SHEET, window, cx);
        if shown == 0.0 {
            return None;
        }
        let state = state(cx);
        let tones = *cx.tones();
        let rows = match self.sidebar.view {
            View::Sessions => self.session_rows(&state, window, cx),
            View::Agents => self.agent_rows(&state, window, cx),
        };
        let mut at = 0.0;
        let rows = rows.into_iter().enumerate().map(|(index, row)| {
            let top = at + if index == 0 { 0.0 } else { row.apart };
            at = top + row.height;
            window.with_id(row.id, |window| {
                let top = spring("top", top, motion::SHEET, window, cx);
                let height = spring("height", row.height, motion::SHEET, window, cx).max(0.0);
                div().absolute().left_0().right_0().top(px(top)).h(px(height)).child(row.content)
            })
        });
        let rows: Vec<_> = rows.collect();
        let count = agents_of(&state).len();
        let view = |id: &'static str, view: View, count: Option<usize>| {
            let is_shown = self.sidebar.view == view;
            h_flex()
                .id(id)
                .h(px(28.0))
                .px(px(9.0))
                .gap(px(6.0))
                .rounded_lg()
                .hover(|it| it.bg(tones.hover).text_color(tones.cool.text))
                .when(is_shown, |it| it.text_color(tones.ink.text).font_weight(FontWeight::MEDIUM))
                .child(id)
                .children(count.map(|count| div().text_color(tones.cool.faint).child(count.to_string())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar.view = view;
                    cx.notify();
                }))
        };
        let cast = written(&Cast, cx);
        let tools = TOOLS.iter().filter(|tool| tool.kind != Kind::Terminal).map(|tool| {
            let keys = cast.as_ref().map(|cast| format!(" ({cast} {})", tool.letter.to_uppercase()));
            let tip = format!("{}{}", tool.name, keys.unwrap_or_default());
            icon_button(tool.name, tool.icon, tip)
                .size(px(28.0))
                .on_click(move |_, window, cx| window.dispatch_action((tool.command)(), cx))
        });
        Some(
            v_flex()
                .absolute()
                .top_0()
                .left(WIDTH * (shown - 1.0))
                .w(WIDTH)
                .h_full()
                .pt(HEIGHT)
                .opacity(shown)
                .text_color(tones.cool.soft)
                .child(
                    h_flex()
                        .flex_none()
                        .px(px(ASIDE))
                        .pb_2()
                        .gap(px(2.0))
                        .child(view("Sessions", View::Sessions, None))
                        .child(view("All agents", View::Agents, Some(count))),
                )
                .child(
                    div()
                        .id("rows")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        // The light of the row the user is in goes beyond it.
                        .px(px(ASIDE))
                        .child(div().relative().w_full().h(px(at + APART)).children(rows)),
                )
                .child(h_flex().flex_none().justify_between().px(px(12.0)).pt(px(7.0)).pb(px(12.0)).children(tools)),
        )
    }

    fn session_rows(&self, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        let here = self.here(state, cx).map(|(session, _)| session.id);
        let in_agent = self.pane(cx).and_then(|pane| state.panes.get(&pane)).is_some_and(|pane| pane.agent.is_some());
        let mut rows = Vec::new();
        for (index, session) in state.sessions.iter().enumerate() {
            let panes = self.panes(session, cx);
            if panes.is_empty() {
                continue;
            }
            let is_mine = here == Some(session.id);
            rows.push(Row {
                id: ("session", session.id).into(),
                apart: APART,
                height: SESSION,
                content: self.render_session(session, index, is_mine, is_mine && !in_agent, window, cx),
            });
            let agents = panes.iter().filter_map(|pane| state.panes.get(pane)).filter(|pane| pane.agent.is_some());
            rows.extend(agents.filter_map(|pane| self.agent_row(pane, None, state, window, cx)));
        }
        let tones = *cx.tones();
        let new = h_flex()
            .id("new-session")
            .h_full()
            .pl_2()
            .pr(px(ASIDE))
            .gap(px(9.0))
            .rounded(px(10.0))
            .hover(|row| row.bg(tones.hover).text_color(tones.cool.text))
            .child(Icon::new(IconName::Plus).size(px(14.0)))
            .child(div().flex_1().child("New session"))
            .children(keys_of(&OpenFolder, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx));
        rows.push(Row { id: "new".into(), apart: APART, height: NEW, content: new.into_any_element() });
        rows
    }

    /// Every agent by what it needs, wherever it is.
    fn agent_rows(&self, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        let waiting: Vec<&Pane> = state.waiting().iter().map(|pane| &state.panes[pane]).collect();
        let others = agents_of(state).into_iter().filter(|pane| !waiting.iter().any(|it| it.id == pane.id));
        let (working, idle) = others.partition(|pane| pane.agent_state() == Some(AgentState::Working));
        let mut rows = Vec::new();
        for (title, panes) in [("Waiting for you", waiting), ("Working", working), ("Idle", idle)] {
            if panes.is_empty() {
                continue;
            }
            let words = div().px(px(9.0)).pt(px(5.0)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM);
            let words = words.text_color(cx.tones().cool.faint).child(title);
            rows.push(Row { id: title.into(), apart: APART, height: TITLE, content: words.into_any_element() });
            for pane in panes {
                let session = state.place(pane.id).and_then(|(session, _)| state.session(session));
                rows.extend(self.agent_row(pane, session, state, window, cx));
            }
        }
        if rows.is_empty() {
            let words = div().px(px(9.0)).text_color(cx.tones().cool.faint).child("No agent is open");
            rows.push(Row { id: "none".into(), apart: 0.0, height: TITLE, content: words.into_any_element() });
        }
        rows
    }

    fn render_session(
        &self,
        session: &Session,
        index: usize,
        is_mine: bool,
        is_here: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tones = *cx.tones();
        let (id, name, this) = (session.id, SharedString::from(session.name.clone()), cx.entity());
        let lit = lit_if(("in-session", id), is_here, window, cx);
        div()
            .id(("session", id))
            .relative()
            .h_full()
            .rounded(px(ASIDE))
            .hover(|row| row.bg(tones.hover))
            .child(lit)
            .child(
                h_flex()
                    .relative()
                    .h_full()
                    .px(px(ASIDE))
                    .gap_2()
                    .justify_between()
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.7))
                            .truncate()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_mine { tones.ink.text } else { tones.cool.text })
                            .child(name.clone()),
                    )
                    .children(session.branch.clone().map(|branch| {
                        let ink = if is_here { tones.ink.faint } else { tones.cool.faint };
                        div().min_w_0().truncate().text_size(px(12.0)).text_color(ink).child(branch)
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_session(id, cx)))
            .on_drag(DraggedSession { id, name }, |dragged, _, _, cx| cx.new(|_| DragLabel::new(dragged.name.clone())))
            .drag_over::<DraggedSession>(move |row, _, _, _| row.bg(tones.select))
            .drag_over::<DraggedTab>(move |row, _, _, _| row.bg(tones.select))
            .on_drop(move |dragged: &DraggedSession, _, cx| {
                request(Request::MoveSession { session: dragged.id, index }, cx);
            })
            .on_drop(move |dragged: &DraggedTab, _, cx| {
                request(Request::MoveTab { tab: dragged.id, index: usize::MAX, session: Some(id) }, cx);
            })
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                let rename = PopupMenuItem::new("Rename").on_click(move |_, _, cx| rename_session(id, cx));
                menu.item(rename).separator().item(PopupMenuItem::new("Close session").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.close(Request::CloseSession { session: id }, cx));
                }))
            })
            .into_any_element()
    }

    /// An agent: what it is, since when it does what it does, and its question with the answers to it.
    fn agent_row(
        &self,
        pane: &Pane,
        within: Option<&Session>,
        state: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Row> {
        let (id, agent, here) = (pane.id, pane.agent.as_ref()?, self.pane(cx));
        let is_here = here == Some(id);
        let tones = *cx.tones();
        let ink = if is_here { tones.ink } else { tones.cool };
        let says = agents::words(agent);
        let says_in = match agent.state {
            AgentState::Blocked => tones.asks.ink,
            AgentState::Failed => tones.failed.ink,
            _ => ink.faint,
        };
        // A question has room for a second line.
        let room = f32::from(WIDTH) - 4.0 * ASIDE - LIGHT;
        let is_long = f32::from(width_of(says.clone(), FontWeight::NORMAL, window, cx)) * 12.0 / 13.0 > room;
        let lines = if agent.state == AgentState::Blocked && is_long { 2 } else { 1 };
        let answers = agents::answers(id, state, Offer::YesOrNo, here, cx);
        let height = AGENT + LINE * lines as f32 + if answers.is_some() { ANSWERS } else { 0.0 };
        let lit = lit_if(("in-agent", id), is_here, window, cx);
        let first = h_flex()
            .h(px(18.0))
            .gap(px(9.0))
            .child(agents::light(agent.state, cx))
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(ink.text).child(agents::name(agent)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(ink.faint)
                    .children(within.map(|session| session.name.clone())),
            )
            .child(div().flex_none().text_size(px(12.0)).text_color(ink.faint).child(elapsed(agent.since)));
        let says =
            div().ml(px(LIGHT)).mt(px(1.0)).text_size(px(12.0)).line_height(px(LINE)).text_color(says_in).child(says);
        let content = div()
            .id(("agent", id))
            .relative()
            .h_full()
            .overflow_hidden()
            .rounded(px(ASIDE))
            .hover(|row| row.bg(tones.hover))
            .child(lit)
            .child(
                div()
                    .relative()
                    .px(px(ASIDE))
                    .pt(px(7.0))
                    .child(first)
                    .child(if lines == 1 { says.truncate() } else { says.line_clamp(lines) })
                    .children(answers.map(|answers| answers.ml(px(LIGHT)).mt(px(7.0)))),
            )
            .on_click(move |_, _, cx| windows::go_to(id, cx));
        Some(Row { id: ("agent", id).into(), apart: TOGETHER, height, content: content.into_any_element() })
    }
}

/// What a row the user is in lies in: the same light as their pane.
fn lit_if(id: impl Into<ElementId>, is_here: bool, window: &mut Window, cx: &mut App) -> Div {
    let share = fade(id, is_here, motion::SHINE, window, cx);
    div()
        .absolute()
        .inset_0()
        .rounded(px(ASIDE))
        .bg(cx.tones().lit.paint())
        .shadow(light::around_row(cx))
        .opacity(share)
}
