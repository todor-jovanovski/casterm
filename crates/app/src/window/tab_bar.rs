//! The session's tabs, in the window's title bar.

use casterm_proto::request::{Kind, Open};
use casterm_proto::{AgentState, Request, Tab, TabId};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex};
use gpui_kit::*;

use super::hub::{request, state};
use super::palette::Mode;
use super::theme::ActiveTones;
use super::tiles::DraggedPane;
use super::workspace::{Workspace, rename_tab};
use super::{agents, commands};
use crate::panes::{self, TOOLS};
use crate::ui::{DragLabel, Looks, icon_button};

#[derive(Clone)]
pub struct DraggedTab {
    pub id: TabId,
    title: SharedString,
}

pub const HEIGHT: Pixels = px(42.0);

impl Workspace {
    pub fn render_tab_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = state(cx);
        let waiting = state.waiting().len();
        let (tabs, active) =
            state.active().map_or((&[][..], 0), |session| (session.tabs.as_slice(), session.active_tab));
        let count = tabs.len();
        let tabs: Vec<_> = tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.render_tab(tab, index, tab.id == active, cx).into_any_element())
            .collect();
        // Room for the window's buttons when the sidebar is not under them.
        let left = if self.sidebar || window.is_fullscreen() { px(6.0) } else { px(84.0) };
        h_flex()
            .id("tab-bar")
            .flex_none()
            .h(HEIGHT)
            .pl(left)
            .pr_2()
            .gap_1()
            .window_control_area(WindowControlArea::Drag)
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            .child(
                h_flex()
                    .id("tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(tabs)
                    .child(new_tab_button())
                    // What is dropped after the last tab goes there.
                    .child(
                        div()
                            .id("after-tabs")
                            .flex_1()
                            .min_w(px(40.0))
                            .h_full()
                            .on_drop(move |dragged: &DraggedTab, _, cx| {
                                request(Request::MoveTab { tab: dragged.id, index: count, session: None }, cx);
                            })
                            .on_drop(|dragged: &DraggedPane, _, cx| {
                                request(Request::PaneToTab { pane: dragged.id }, cx);
                            }),
                    ),
            )
            .children((waiting > 0).then(|| {
                let color = cx.theme().warning;
                h_flex()
                    .id("waiting")
                    .flex_none()
                    .h(px(24.0))
                    .px_2()
                    .gap_1p5()
                    .rounded_full()
                    .bg(color.opacity(0.16))
                    .hover(|pill| pill.bg(color.opacity(0.26)))
                    .text_xs()
                    .text_color(color)
                    .cursor_pointer()
                    .child(Icon::new(IconName::BellRing).xsmall())
                    .child(if waiting == 1 { "1 waits".to_owned() } else { format!("{waiting} wait") })
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_waiting(cx)))
            }))
            .child(
                icon_button("remote", IconName::Smartphone, "Casterm on your phone")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.show_remote(cx))),
            )
            .child(
                icon_button("palette", IconName::Search, "Find anything")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.show_palette(Mode::Everything, window, cx))),
            )
    }

    fn render_tab(&self, tab: &Tab, index: usize, active: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = state(cx);
        let panes = tab.layout.panes();
        let pane = &state.panes[&tab.active_pane];
        let title = SharedString::from(tab.name.clone().unwrap_or_else(|| pane.title.clone()));
        let failed = pane.exited.is_some_and(|code| code != 0);
        let mark = match state.urgency(&panes) {
            Some(state) => agents::mark(state, self.tick, cx).into_any_element(),
            None => {
                let icon = Icon::new(panes::icon(&pane.content)).xsmall();
                let icon = if failed { icon.text_color(agents::color(AgentState::Failed, cx)) } else { icon };
                icon.into_any_element()
            }
        };
        let (id, pane, this) = (tab.id, tab.active_pane, cx.entity());
        h_flex()
            .id(("tab", id))
            .group("tab")
            .flex_none()
            .h(px(30.0))
            .max_w(px(220.0))
            .pl_2()
            .pr_1()
            .gap_1p5()
            .rounded(cx.theme().radius_lg)
            .choice(active.then(|| cx.tones().raised), cx)
            .text_color(if active { cx.theme().foreground } else { cx.theme().muted_foreground })
            .child(mark)
            .child(div().truncate().child(title.clone()))
            .children(
                (panes.len() > 1)
                    .then(|| div().flex_none().text_xs().text_color(cx.tones().faint).child(panes.len().to_string())),
            )
            .child(div().flex_none().invisible().group_hover("tab", |it| it.visible()).child(
                icon_button("close", IconName::X, "Close tab").on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close(Request::CloseTab { tab: id }, window, cx);
                })),
            ))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close(Request::CloseTab { tab: id }, window, cx)),
            )
            .on_click(move |event, _, cx| {
                request(Request::Focus { pane }, cx);
                if event.click_count() == 2 {
                    rename_tab(cx);
                }
                cx.stop_propagation();
            })
            .on_drag(DraggedTab { id, title }, |dragged, _, _, cx| cx.new(|_| DragLabel(dragged.title.clone())))
            .drag_over::<DraggedTab>(|it, _, _, cx| it.border_l_2().border_color(cx.theme().primary))
            .on_drop(move |dragged: &DraggedTab, _, cx| {
                request(Request::MoveTab { tab: dragged.id, index, session: None }, cx);
            })
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                menu.menu("Rename", Box::new(commands::RenameTab)).separator().item(
                    PopupMenuItem::new("Close tab").on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.close(Request::CloseTab { tab: id }, window, cx));
                    }),
                )
            })
    }
}

/// The button that opens a tab, with everything a tab can be.
fn new_tab_button() -> impl IntoElement {
    Button::new("new-tab").ghost().small().icon(Icon::new(IconName::Plus)).dropdown_menu(|menu, _, _| {
        let menu = menu
            .menu("Terminal", Box::new(commands::NewTerminal))
            .menu("Agent", Box::new(commands::NewAgent))
            .separator();
        TOOLS.iter().filter(|tool| tool.kind != Kind::Terminal).fold(menu, |menu, tool| {
            menu.item(PopupMenuItem::new(tool.name).on_click(move |_, _, cx| {
                request(Request::new_tab(Open { kind: Some(tool.kind), ..Open::default() }), cx);
            }))
        })
    })
}
