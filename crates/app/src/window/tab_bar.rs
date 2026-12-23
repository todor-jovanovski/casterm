//! The session's tabs, in the window's title bar.

use casterm_proto::request::{Kind, Open};
use casterm_proto::{Request, Tab, TabId};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::commands;
use super::theme::{ActiveTones, state_color};
use super::tiles::{DragLabel, DraggedPane};
use super::workspace::Workspace;
use crate::panes;

#[derive(Clone)]
pub struct DraggedTab {
    pub id: TabId,
    title: SharedString,
}

pub const HEIGHT: Pixels = px(42.0);

impl Workspace {
    pub fn render_tab_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = &self.hub.read(cx).state;
        let session = state.active().cloned();
        let waiting = state.waiting().len();
        let count = session.as_ref().map_or(0, |session| session.tabs.len());
        let tabs: Vec<AnyElement> = session
            .iter()
            .flat_map(|session| session.tabs.iter().enumerate().map(|(index, tab)| (index, tab, session.active_tab)))
            .map(|(index, tab, active)| self.render_tab(tab, index, tab.id == active, cx))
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
                    .child(self.render_new_tab())
                    // What is dropped after the last tab goes there.
                    .child(
                        div()
                            .id("after-tabs")
                            .flex_1()
                            .min_w(px(40.0))
                            .h_full()
                            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                                this.request(Request::MoveTab { tab: dragged.id, index: count, session: None }, cx);
                            }))
                            .on_drop(cx.listener(|this, dragged: &DraggedPane, _, cx| {
                                this.request(Request::PaneToTab { pane: dragged.id }, cx);
                            })),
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
                Button::new("remote")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Smartphone))
                    .tooltip("Casterm on your phone")
                    .on_click(cx.listener(|this, _, _, cx| this.show_remote(cx))),
            )
            .child(
                Button::new("palette")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Search))
                    .tooltip("Find anything")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_palette(super::palette::Mode::Everything, window, cx);
                    })),
            )
    }

    fn render_tab(&self, tab: &Tab, index: usize, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.hub.read(cx).state;
        let panes = tab.layout.panes();
        let pane = state.panes.get(&tab.active_pane).or_else(|| state.panes.get(panes.first()?));
        let title: SharedString =
            tab.name.clone().or_else(|| pane.map(|pane| pane.title.clone())).unwrap_or_default().into();
        let urgency = state.urgency(&panes);
        let icon = pane.map_or(IconName::Square, |pane| panes::icon(&pane.content));
        let failed = pane.is_some_and(|pane| pane.exited.is_some_and(|code| code != 0));
        let id = tab.id;
        let hub = self.hub.clone();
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
            .cursor_pointer()
            .text_color(if active { cx.theme().foreground } else { cx.theme().muted_foreground })
            .when(active, |it| it.bg(cx.tones().raised))
            .when(!active, |it| it.hover(|it| it.bg(cx.tones().raised.opacity(0.6))))
            .child(match urgency {
                Some(state) => self.state_mark(state, cx),
                None if failed => Icon::new(icon)
                    .xsmall()
                    .text_color(state_color(casterm_proto::AgentState::Failed, cx))
                    .into_any_element(),
                None => Icon::new(icon).xsmall().into_any_element(),
            })
            .child(div().truncate().child(title.clone()))
            .children(
                (panes.len() > 1)
                    .then(|| div().flex_none().text_xs().text_color(cx.tones().faint).child(panes.len().to_string())),
            )
            .child(div().flex_none().invisible().group_hover("tab", |it| it.visible()).child(
                Button::new(("close-tab", id)).ghost().xsmall().icon(Icon::new(IconName::X)).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.request(Request::CloseTab { tab: id }, cx);
                    },
                )),
            ))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| {
                    this.request(Request::CloseTab { tab: id }, cx);
                }),
            )
            .on_click(cx.listener({
                let pane = tab.active_pane;
                move |this, event: &ClickEvent, window, cx| {
                    this.request(Request::Focus { pane }, cx);
                    if event.click_count() == 2 {
                        this.rename_tab(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .on_drag(DraggedTab { id, title }, |dragged, _, _, cx| cx.new(|_| DragLabel(dragged.title.clone())))
            .drag_over::<DraggedTab>(|it, _, _, cx| it.border_l_2().border_color(cx.theme().primary))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                this.request(Request::MoveTab { tab: dragged.id, index, session: None }, cx);
            }))
            .context_menu(move |menu, _, _| {
                let close = hub.clone();
                menu.menu("Rename", Box::new(commands::RenameTab)).separator().item(
                    PopupMenuItem::new("Close tab").on_click(move |_, _, cx| {
                        close.update(cx, |hub, cx| hub.request(Request::CloseTab { tab: id }, cx));
                    }),
                )
            })
            .into_any_element()
    }

    /// The button that opens a tab, with everything a tab can be.
    fn render_new_tab(&self) -> impl IntoElement + use<> {
        let hub = self.hub.clone();
        Button::new("new-tab").ghost().small().icon(Icon::new(IconName::Plus)).dropdown_menu(move |menu, _, _| {
            let menu = menu
                .menu("Terminal", Box::new(commands::NewTerminal))
                .menu("Agent", Box::new(commands::NewAgent))
                .separator();
            [
                ("Files", Kind::Files),
                ("Git", Kind::Git),
                ("Board", Kind::Board),
                ("Notes", Kind::Notes),
                ("Canvas", Kind::Canvas),
                ("Browser", Kind::Browser),
            ]
            .into_iter()
            .fold(menu, |menu, (name, kind)| {
                let hub = hub.clone();
                menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                    let open = Open { kind: Some(kind), ..Open::default() };
                    let request = Request::NewTab { session: None, name: None, pane: None, open };
                    hub.update(cx, |hub, cx| hub.request(request, cx));
                }))
            })
        })
    }
}
