//! The sessions, what waits for the user in any of them, and the project's tools.

use casterm_proto::request::Kind;
use casterm_proto::{Agent, AgentState, PaneId, Request, Session, SessionId};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::tab_bar::DraggedTab;
use super::theme::{ActiveTones, state_color};
use super::tiles::{DragLabel, agent_words};
use super::workspace::Workspace;

#[derive(Clone)]
struct DraggedSession {
    id: SessionId,
    name: SharedString,
}

const WIDTH: Pixels = px(236.0);
/// Braille dots that turn, as agents themselves show work.
const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠇"];

const TOOLS: [(Kind, IconName, &str); 7] = [
    (Kind::Files, IconName::Folder, "Files"),
    (Kind::Git, IconName::GitBranch, "Git"),
    (Kind::Board, IconName::SquareKanban, "Board"),
    (Kind::Notes, IconName::NotebookPen, "Notes"),
    (Kind::Canvas, IconName::PencilRuler, "Canvas"),
    (Kind::Browser, IconName::Globe, "Browser"),
    (Kind::Debug, IconName::Bug, "Debugger"),
];

impl Workspace {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.hub.read(cx).state.clone();
        let waiting: Vec<PaneId> = state.waiting();
        let waits = (!waiting.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .pb_3()
                .child(section("Waiting for you", cx))
                .children(waiting.iter().filter_map(|id| {
                    let agent = state.panes.get(id)?.agent.clone()?;
                    let session = state.place(*id).and_then(|(session, _)| state.session(session))?;
                    Some(self.render_waiting(*id, &agent, &session.name, cx))
                }))
        });
        let sessions = state
            .sessions
            .iter()
            .enumerate()
            .map(|(index, session)| self.render_session(session, index, session.id == state.active_session, cx))
            .collect::<Vec<_>>();
        v_flex()
            .flex_none()
            .w(WIDTH)
            .h_full()
            .pl(px(8.0))
            // The window's buttons are here.
            .pt(px(44.0))
            .child(
                div().id("sessions").flex_1().min_h_0().overflow_y_scroll().children(waits).child(
                    v_flex()
                        .gap(px(2.0))
                        .child(
                            section("Sessions", cx).justify_between().child(
                                Button::new("open-folder")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::Plus))
                                    .tooltip("Open a folder")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_palette(super::palette::Mode::Folders, window, cx);
                                    })),
                            ),
                        )
                        .children(sessions),
                ),
            )
            .child(
                h_flex().flex_none().justify_between().py_2().children(TOOLS.map(|(kind, icon, name)| {
                    Button::new(SharedString::from(name))
                        .ghost()
                        .small()
                        .icon(Icon::new(icon))
                        .tooltip(name)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_tool(kind, cx)))
                })),
            )
    }

    fn render_waiting(
        &self,
        pane: PaneId,
        agent: &Agent,
        session: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let color = state_color(agent.state, cx);
        v_flex()
            .id(("waiting", pane))
            .px_2()
            .py(px(6.0))
            .gap(px(2.0))
            .rounded(cx.theme().radius_lg)
            .bg(color.opacity(0.1))
            .hover(|card| card.bg(color.opacity(0.17)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.request(Request::Focus { pane }, cx)))
            .child(
                h_flex()
                    .gap_1p5()
                    .child(div().flex_none().size(px(7.0)).rounded_full().bg(color))
                    .child(div().font_weight(FontWeight::MEDIUM).child(agent.name.clone()))
                    .child(div().flex_1().truncate().text_color(cx.theme().muted_foreground).child(session.to_owned()))
                    .child(div().flex_none().text_xs().text_color(cx.tones().faint).child(elapsed(agent.since))),
            )
            .child(
                div()
                    .text_xs()
                    .line_clamp(2)
                    .text_color(cx.theme().muted_foreground)
                    .child(agent_words(agent.state, agent.message.as_deref())),
            )
    }

    fn render_session(
        &self,
        session: &Session,
        index: usize,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.hub.read(cx).state;
        let agents: Vec<(PaneId, String, Agent)> = session
            .panes()
            .into_iter()
            .filter_map(|id| state.panes.get(&id))
            .filter_map(|pane| Some((pane.id, pane.title.clone(), pane.agent.clone()?)))
            .collect();
        let urgent = agents.iter().map(|(_, _, agent)| agent.state).max_by_key(|state| state.urgency());
        let id = session.id;
        let name: SharedString = session.name.clone().into();
        let hub = self.hub.clone();
        let dragged = DraggedSession { id, name: name.clone() };
        let row = h_flex()
            .id(("session", id))
            .group("session")
            .px_2()
            .py(px(5.0))
            .gap_2()
            .rounded(cx.theme().radius_lg)
            .cursor_pointer()
            .when(active, |row| row.bg(cx.tones().raised))
            .when(!active, |row| row.hover(|row| row.bg(cx.tones().raised.opacity(0.6))))
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_session(index, cx)))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| DragLabel(dragged.name.clone())))
            .drag_over::<DraggedSession>(|row, _, _, cx| row.border_t_2().border_color(cx.theme().primary))
            .drag_over::<DraggedTab>(|row, _, _, cx| row.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &DraggedSession, _, cx| {
                this.request(Request::MoveSession { session: dragged.id, index }, cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                this.request(Request::MoveTab { tab: dragged.id, index: usize::MAX, session: Some(id) }, cx);
            }))
            .child(self.monogram(&name, active, cx))
            .child(
                v_flex().flex_1().min_w_0().child(div().truncate().child(name)).children(session.branch.clone().map(
                    |branch| div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(branch),
                )),
            )
            .children(urgent.filter(|_| !active).map(|state| self.state_mark(state, cx)))
            .context_menu(move |menu, _, _| {
                let close = hub.clone();
                menu.menu("Rename", Box::new(super::commands::RenameSession)).separator().item(
                    PopupMenuItem::new("Close session").on_click(move |_, _, cx| {
                        close.update(cx, |hub, cx| hub.request(Request::CloseSession { session: id }, cx));
                    }),
                )
            });
        let agents = active.then(|| {
            v_flex().pl(px(34.0)).children(agents.into_iter().map(|(pane, title, agent)| {
                h_flex()
                    .id(("agent", pane))
                    .px_2()
                    .py(px(3.0))
                    .gap_1p5()
                    .rounded(cx.theme().radius)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.tones().raised.opacity(0.6)))
                    .on_click(cx.listener(move |this, _, _, cx| this.request(Request::Focus { pane }, cx)))
                    .child(self.state_mark(agent.state, cx))
                    .child(div().flex_none().text_color(cx.theme().foreground).child(agent.name.clone()))
                    .child(div().truncate().child(agent.message.clone().unwrap_or(title)))
            }))
        });
        v_flex().child(row).children(agents).into_any_element()
    }

    /// An agent's state as a mark: a spinner while it works, a dot otherwise.
    pub fn state_mark(&self, state: AgentState, cx: &App) -> AnyElement {
        let color = state_color(state, cx);
        let mark = div().flex_none().w(px(10.0)).flex().items_center().justify_center();
        if state == AgentState::Working {
            return mark.text_color(color).child(SPINNER[self.tick % SPINNER.len()]).into_any_element();
        }
        mark.child(div().size(px(7.0)).rounded_full().bg(color)).into_any_element()
    }

    /// A session's first letter on a tile, in a color its name keeps.
    fn monogram(&self, name: &str, active: bool, cx: &App) -> impl IntoElement + use<> {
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
}

fn section(title: &'static str, cx: &App) -> Div {
    h_flex().px_2().h(px(24.0)).text_xs().text_color(cx.tones().faint).child(title)
}

/// How long ago a time was, in its largest unit.
pub fn elapsed(since: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    match now.saturating_sub(since) {
        0..60 => "now".into(),
        seconds @ 60..3600 => format!("{}m", seconds / 60),
        seconds @ 3600..86400 => format!("{}h", seconds / 3600),
        seconds => format!("{}d", seconds / 86400),
    }
}
