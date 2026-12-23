//! The window's sessions, what waits for the user in any of them, and the project's tools.

use casterm_proto::request::Kind;
use casterm_proto::{Agent, PaneId, Request, Session, SessionId};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::*;

use super::hub::{request, state};
use super::palette::Mode;
use super::tab_bar::DraggedTab;
use super::theme::ActiveTones;
use super::workspace::{Workspace, rename_session};
use super::{agents, windows};
use crate::panes::TOOLS;
use crate::ui::{DragLabel, Looks, elapsed, icon_button, section};

#[derive(Clone)]
struct DraggedSession {
    id: SessionId,
    name: SharedString,
}

const WIDTH: Pixels = px(236.0);

impl Workspace {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = state(cx);
        let waiting: Vec<_> = state
            .waiting()
            .into_iter()
            .filter_map(|id| {
                let session = state.place(id).and_then(|(session, _)| state.session(session))?;
                Some(render_waiting(id, state.panes[&id].agent.as_ref()?, &session.name, cx))
            })
            .collect();
        let here = self.here(&state, cx).map(|(session, _)| session.id);
        let sessions: Vec<_> =
            state.sessions.iter().enumerate().filter(|(_, session)| !self.tabs(session, cx).is_empty()).collect();
        let sessions: Vec<_> = sessions
            .into_iter()
            .map(|(index, session)| self.render_session(session, index, Some(session.id) == here, cx))
            .collect();
        let tools = TOOLS.iter().filter(|tool| tool.kind != Kind::Terminal).map(|tool| {
            icon_button(tool.name, tool.icon, tool.name)
                .small()
                .on_click(cx.listener(|this, _, _, cx| this.open_tool(tool.kind, cx)))
        });
        v_flex()
            .flex_none()
            .w(WIDTH)
            .h_full()
            .pl(px(8.0))
            // The window's buttons are here.
            .pt(px(44.0))
            .child(
                v_flex()
                    .id("sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(
                        (!waiting.is_empty())
                            .then(|| v_flex().gap_1().pb_3().child(section("Waiting for you", cx)).children(waiting)),
                    )
                    .child(
                        section("Sessions", cx).justify_between().child(
                            icon_button("open-folder", IconName::Plus, "Open a folder").on_click(
                                cx.listener(|this, _, window, cx| this.show_palette(Mode::Folders, window, cx)),
                            ),
                        ),
                    )
                    .child(v_flex().gap(px(2.0)).children(sessions)),
            )
            .child(h_flex().flex_none().justify_between().py_2().children(tools))
    }

    fn render_session(
        &self,
        session: &Session,
        index: usize,
        active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = state(cx);
        let panes = self.panes(session, cx);
        let urgent = state.urgency(&panes).filter(|_| !active);
        let (id, name, this) = (session.id, SharedString::from(session.name.clone()), cx.entity());
        let row = h_flex()
            .id(("session", id))
            .px_2()
            .py(px(5.0))
            .gap_2()
            .rounded(cx.theme().radius_lg)
            .choice(active.then(|| cx.tones().raised), cx)
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_session(id, cx)))
            .on_drag(DraggedSession { id, name: name.clone() }, |dragged, _, _, cx| {
                cx.new(|_| DragLabel(dragged.name.clone()))
            })
            .drag_over::<DraggedSession>(|row, _, _, cx| row.border_t_2().border_color(cx.theme().primary))
            .drag_over::<DraggedTab>(|row, _, _, cx| row.bg(cx.theme().drop_target))
            .on_drop(move |dragged: &DraggedSession, _, cx| {
                request(Request::MoveSession { session: dragged.id, index }, cx);
            })
            .on_drop(move |dragged: &DraggedTab, _, cx| {
                request(Request::MoveTab { tab: dragged.id, index: usize::MAX, session: Some(id) }, cx);
            })
            .child(monogram(&name, active, cx))
            .child(
                v_flex().flex_1().min_w_0().child(div().truncate().child(name)).children(
                    session
                        .branch
                        .clone()
                        .map(|branch| div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(branch)),
                ),
            )
            .children(urgent.map(|state| agents::mark(state, self.tick, cx)))
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                let rename = PopupMenuItem::new("Rename").on_click(move |_, _, cx| rename_session(id, cx));
                menu.item(rename).separator().item(PopupMenuItem::new("Close session").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.close(Request::CloseSession { session: id }, cx));
                }))
            });
        let own = panes.iter().filter(|_| active).map(|id| &state.panes[id]);
        let agents = own.filter_map(|pane| {
            let (agent, pane, title) = (pane.agent.as_ref()?, pane.id, pane.title.clone());
            let row = h_flex()
                .id(("agent", pane))
                .px_2()
                .py(px(3.0))
                .gap_1p5()
                .rounded(cx.theme().radius)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .choice(None, cx)
                .on_click(move |_, _, cx| windows::go_to(pane, cx))
                .child(agents::mark(agent.state, self.tick, cx))
                .child(div().flex_none().text_color(cx.theme().foreground).child(agent.name.clone()))
                .child(div().truncate().child(agent.message.clone().unwrap_or(title)));
            Some(row)
        });
        v_flex().child(row).child(v_flex().pl(px(34.0)).children(agents))
    }
}

fn render_waiting(pane: PaneId, agent: &Agent, session: &str, cx: &App) -> impl IntoElement + use<> {
    let color = agents::color(agent.state, cx);
    v_flex()
        .id(("waiting", pane))
        .px_2()
        .py(px(6.0))
        .gap(px(2.0))
        .rounded(cx.theme().radius_lg)
        .bg(color.opacity(0.1))
        .hover(|card| card.bg(color.opacity(0.17)))
        .cursor_pointer()
        .on_click(move |_, _, cx| windows::go_to(pane, cx))
        .child(
            h_flex()
                .gap_1p5()
                .child(agents::dot(agent.state, cx))
                .child(div().font_weight(FontWeight::MEDIUM).child(agent.name.clone()))
                .child(div().flex_1().truncate().text_color(cx.theme().muted_foreground).child(session.to_owned()))
                .child(div().flex_none().text_xs().text_color(cx.tones().ink.faint).child(elapsed(agent.since))),
        )
        .child(
            div()
                .text_xs()
                .line_clamp(2)
                .text_color(cx.theme().muted_foreground)
                .child(agents::words(agent.state, agent.message.as_deref())),
        )
}

/// A session's first letter on a tile, in a color its name keeps.
fn monogram(name: &str, active: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let colors = [theme.red, theme.yellow, theme.green, theme.cyan, theme.blue, theme.magenta];
    let sum: usize = name.bytes().map(usize::from).sum();
    let color = colors[sum % colors.len()];
    let letter = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('·').to_uppercase().to_string();
    div()
        .flex_none()
        .size(px(24.0))
        .rounded(theme.radius)
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .bg(color.opacity(if active { 0.28 } else { 0.16 }))
        .text_color(color)
        .child(letter)
}
