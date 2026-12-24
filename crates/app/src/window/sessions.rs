//! The sessions in their sidebar: this window's, each on a sheet of its own with its agents, or every agent there is,
//! those that wait for the user first. The sheet of the session the user is in is the one in the light.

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
use super::sidebar::{ASIDE, Bar};
use super::theme::ActiveTones;
use super::tiles::Sheet;
use super::top::DraggedTab;
use super::windows;
use super::workspace::{Workspace, rename_session};
use crate::panes::TOOLS;
use crate::ui::{DragLabel, elapsed, icon_button, keys_of, width_of, written};

/// Between two sheets, around the rows on one, and beside what is in those.
const APART: f32 = 8.0;
const AROUND: f32 = 4.0;
const WITHIN: f32 = 10.0;
/// What a row's second line begins behind, which is the light over it.
const LIGHT: f32 = 17.0;

const SESSION: f32 = 32.0;
const AGENT: f32 = 30.0;
const LINE: f32 = 17.0;
const ANSWERS: f32 = 33.0;
const TITLE: f32 = 28.0;
const NEW: f32 = 34.0;

const CORNER: Pixels = px(12.0);
const ROW_CORNER: Pixels = px(8.0);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Sessions,
    Agents,
}

#[derive(Clone)]
struct DraggedSession {
    id: SessionId,
    name: SharedString,
}

/// Rows that belong together, on a sheet unless it is `bare`.
struct Group {
    id: ElementId,
    rows: Vec<Row>,
    is_bare: bool,
    /// Whether the user is in it, and whether an agent in it asks.
    is_here: bool,
    asks: bool,
    /// The session it is, and its place among the others, for what is dropped on it.
    session: Option<(SessionId, usize)>,
}

struct Row {
    id: ElementId,
    height: f32,
    content: AnyElement,
}

impl Group {
    fn new(id: impl Into<ElementId>, rows: Vec<Row>) -> Self {
        Self { id: id.into(), rows, is_bare: false, is_here: false, asks: false, session: None }
    }
}

impl Workspace {
    pub fn render_sessions(
        &self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = state(cx);
        let tones = *cx.tones();
        let groups = match self.sidebars.view {
            View::Sessions => self.session_groups(&state, window, cx),
            View::Agents => self.agent_groups(&state, window, cx),
        };
        // Everything glides to its place as others come and go.
        let place = |id: ElementId, top: f32, height: f32, window: &mut Window, cx: &mut App| {
            window.with_id(id, |window| {
                let top = spring("top", top, motion::SHEET, window, cx);
                (px(top), px(spring("height", height, motion::SHEET, window, cx).max(0.0)))
            })
        };
        let (mut sheets, mut rows) = (Vec::new(), Vec::new());
        let mut at = 0.0;
        for mut group in groups {
            let around = if group.is_bare { 0.0 } else { AROUND };
            let mut end = at + around;
            for row in std::mem::take(&mut group.rows) {
                let (top, height) = place(row.id, end, row.height, window, cx);
                rows.push(div().absolute().left(px(around)).right(px(around)).top(top).h(height).child(row.content));
                end += row.height;
            }
            if !group.is_bare {
                let (top, height) = place(group.id.clone(), at, end + around - at, window, cx);
                let frame = Bounds::new(point(px(0.0), top), size(width - px(2.0 * ASIDE), height));
                sheets.push(render_sheet(group, frame, window, cx));
            }
            at = end + around + APART;
        }
        let count = agents_of(&state).len();
        let view = |id: &'static str, view: View, count: Option<usize>| {
            let is_shown = self.sidebars.view == view;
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
                    this.sidebars.view = view;
                    cx.notify();
                }))
        };
        let views = [view("Sessions", View::Sessions, None), view("All agents", View::Agents, Some(count))];
        let views = h_flex().gap(px(2.0)).children(views).into_any_element();
        let cast = written(&Cast, cx);
        let tools = TOOLS.iter().filter(|tool| tool.kind.is_some_and(|kind| kind != Kind::Terminal)).map(|tool| {
            let keys = cast.as_ref().map(|cast| format!(" ({cast} {})", tool.letter.to_uppercase()));
            let tip = format!("{}{}", tool.name, keys.unwrap_or_default());
            icon_button(tool.name, tool.icon, tip)
                .size(px(28.0))
                .on_click(move |_, window, cx| window.dispatch_action((tool.command)(), cx))
        });
        v_flex()
            .size_full()
            .text_color(tones.cool.soft)
            .child(self.bar_header(Bar::Sessions, views, cx))
            .child(
                div()
                    .id("rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // The light around a sheet has this much room.
                    .px(px(ASIDE))
                    .pt(px(APART))
                    .child(div().relative().w_full().h(px(at)).children(sheets).children(rows)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .justify_between()
                    .px(px(12.0))
                    .pt(px(7.0))
                    .pb(px(12.0))
                    .children(tools),
            )
    }

    fn session_groups(&self, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let here = self.here(state, cx).map(|(session, _)| session.id);
        let mut groups = Vec::new();
        for (index, session) in state.sessions.iter().enumerate() {
            let panes = self.panes(session, cx);
            if panes.is_empty() {
                continue;
            }
            let is_here = here == Some(session.id);
            let mut rows = vec![Row {
                id: ("session", session.id).into(),
                height: SESSION,
                content: self.render_session(session, is_here, cx),
            }];
            let agents = panes.iter().filter_map(|pane| state.panes.get(pane)).filter(|pane| pane.agent.is_some());
            rows.extend(agents.filter_map(|pane| self.agent_row(pane, None, is_here, state, window, cx)));
            let asks = state.urgency(&panes) == Some(AgentState::Blocked);
            let place = Some((session.id, index));
            groups.push(Group { is_here, asks, session: place, ..Group::new(("sheet", session.id), rows) });
        }
        let tones = *cx.tones();
        let new = h_flex()
            .id("new-session")
            .h_full()
            .px(px(WITHIN + AROUND))
            .gap(px(9.0))
            .rounded(CORNER)
            .hover(|row| row.bg(tones.hover).text_color(tones.cool.text))
            .child(Icon::new(IconName::Plus).size(px(14.0)))
            .child(div().flex_1().child("New session"))
            .children(keys_of(&OpenFolder, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx));
        let new = Row { id: "new".into(), height: NEW, content: new.into_any_element() };
        groups.push(Group { is_bare: true, ..Group::new("new-session", vec![new]) });
        groups
    }

    /// Every agent by what it needs, wherever it is.
    fn agent_groups(&self, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let waiting: Vec<&Pane> = state.waiting().iter().map(|pane| &state.panes[pane]).collect();
        let others = agents_of(state).into_iter().filter(|pane| !waiting.iter().any(|it| it.id == pane.id));
        let (working, idle) = others.partition(|pane| pane.agent_state() == Some(AgentState::Working));
        let here = self.pane(cx);
        let title = |words: &'static str, cx: &App| {
            let title = h_flex().h_full().px(px(WITHIN)).text_size(px(12.0)).font_weight(FontWeight::MEDIUM);
            let title = title.text_color(cx.tones().cool.faint).child(words);
            Row { id: words.into(), height: TITLE, content: title.into_any_element() }
        };
        let mut groups = Vec::new();
        for (words, panes) in [("Waiting for you", waiting), ("Working", working), ("Idle", idle)] {
            if panes.is_empty() {
                continue;
            }
            let is_here = panes.iter().any(|pane| Some(pane.id) == here);
            let asks = panes.iter().any(|pane| pane.agent_state() == Some(AgentState::Blocked));
            let mut rows = vec![title(words, cx)];
            for pane in panes {
                let session = state.place(pane.id).and_then(|(session, _)| state.session(session));
                rows.extend(self.agent_row(pane, session, is_here, state, window, cx));
            }
            groups.push(Group { is_here, asks, ..Group::new(format!("group {words}"), rows) });
        }
        if groups.is_empty() {
            groups.push(Group { is_bare: true, ..Group::new("none", vec![title("No agent is open", cx)]) });
        }
        groups
    }

    fn render_session(&self, session: &Session, is_here: bool, cx: &mut Context<Self>) -> AnyElement {
        let tones = *cx.tones();
        let ink = if is_here { tones.ink } else { tones.cool };
        let (id, name, this) = (session.id, SharedString::from(session.name.clone()), cx.entity());
        h_flex()
            .id(("session", id))
            .h_full()
            .px(px(WITHIN))
            .gap_2()
            .justify_between()
            .rounded(ROW_CORNER)
            .hover(|row| row.bg(tones.hover))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.7))
                    .truncate()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink.text)
                    .child(name.clone()),
            )
            .children(
                session
                    .branch
                    .clone()
                    .map(|branch| div().min_w_0().truncate().text_size(px(12.0)).text_color(ink.faint).child(branch)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_session(id, cx)))
            .on_drag(DraggedSession { id, name }, |dragged, _, _, cx| cx.new(|_| DragLabel::new(dragged.name.clone())))
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                let rename = PopupMenuItem::new("Rename").on_click(move |_, _, cx| rename_session(id, cx));
                menu.item(rename).separator().item(PopupMenuItem::new("Close session").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.close(Request::CloseSession { session: id }, cx));
                }))
            })
            .into_any_element()
    }

    /// An agent on a sheet: what it is, since when it does what it does, and its question with the answers to it. Among
    /// those of other sessions it has the name of its own.
    fn agent_row(
        &self,
        pane: &Pane,
        within: Option<&Session>,
        is_lit: bool,
        state: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Row> {
        let (id, agent, here) = (pane.id, pane.agent.as_ref()?, self.pane(cx));
        let is_here = here == Some(id);
        let tones = *cx.tones();
        let ink = if is_lit { tones.ink } else { tones.cool };
        // One with nothing to say of itself needs no line for that.
        let says = agents::own_words(agent);
        let beside = within.map_or_else(|| agents::state_in_words(agent.state), |session| session.name.clone().into());
        let beside = if within.is_none() && says.is_some() { SharedString::default() } else { beside };
        let says_in = match agent.state {
            AgentState::Blocked => tones.asks.ink,
            AgentState::Failed => tones.failed.ink,
            _ => ink.faint,
        };
        // A question has room for a second line.
        let room = f32::from(self.sidebars.bars.width(Bar::Sessions, window)) - 2.0 * (ASIDE + AROUND + WITHIN) - LIGHT;
        let is_long = |says: &SharedString| {
            f32::from(width_of(says.clone(), FontWeight::NORMAL, window, cx)) * 12.0 / 13.0 > room
        };
        let lines = match &says {
            Some(says) if agent.state == AgentState::Blocked && is_long(says) => 2,
            Some(_) => 1,
            None => 0,
        };
        let answers = agents::answers(id, state, Offer::YesOrNo, here, cx);
        let height = AGENT + LINE * lines as f32 + if answers.is_some() { ANSWERS } else { 0.0 };
        let chosen = fade(("in-agent", id), is_here, motion::SHINE, window, cx);
        let first = h_flex()
            .h(px(18.0))
            .gap(px(9.0))
            .child(agents::light(agent.state, cx))
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(ink.text).child(agents::name(agent)))
            .child(div().flex_1().min_w_0().truncate().text_color(ink.faint).child(beside))
            .child(div().flex_none().text_size(px(12.0)).text_color(ink.faint).child(elapsed(agent.since)));
        let says = says.map(|says| {
            let line = div().ml(px(LIGHT)).text_size(px(12.0)).line_height(px(LINE)).text_color(says_in).child(says);
            if lines == 1 { line.truncate() } else { line.text_ellipsis().line_clamp(lines) }
        });
        let content = div()
            .id(("agent", id))
            .relative()
            .h_full()
            .overflow_hidden()
            .rounded(ROW_CORNER)
            .hover(|row| row.bg(tones.hover))
            .child(div().absolute().inset_0().rounded(ROW_CORNER).bg(tones.select).opacity(chosen))
            .child(
                div()
                    .relative()
                    .px(px(WITHIN))
                    .pt(px(6.0))
                    .child(first)
                    .children(says)
                    .children(answers.map(|answers| answers.ml(px(LIGHT)).mt(px(5.0)))),
            )
            .on_click(move |_, _, cx| windows::go_to(id, cx));
        Some(Row { id: ("agent", id).into(), height, content: content.into_any_element() })
    }
}

/// What a group's rows lie on: a sheet as the panes are, in the light where the user is, and before amber where an agent
/// asks.
fn render_sheet(group: Group, frame: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> AnyElement {
    let tones = *cx.tones();
    let lit = fade(ElementId::from((group.id.clone(), "lit")), group.is_here, motion::SHINE, window, cx);
    let around = light::around_small(lit, group.asks, cx);
    // They are small and many, so a line helps to tell where each ends.
    let edge = light::edge(if group.asks { tones.asks.light.opacity(0.34) } else { tones.line });
    let sheet =
        Sheet { frame, corner: CORNER, lit, around, edge: Some(edge), is_bare: false }.render(div(), cx).id(group.id);
    let Some((id, index)) = group.session else { return sheet.into_any_element() };
    sheet
        .drag_over::<DraggedSession>(move |sheet, _, _, _| sheet.bg(tones.select))
        .drag_over::<DraggedTab>(move |sheet, _, _, _| sheet.bg(tones.select))
        .on_drop(move |dragged: &DraggedSession, _, cx| {
            request(Request::MoveSession { session: dragged.id, index }, cx);
        })
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            request(Request::MoveTab { tab: dragged.id, index: usize::MAX, session: Some(id) }, cx);
        })
        .into_any_element()
}
