//! A tab's panes as tiles: their sizes, their headers, and dragging both.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use casterm_proto::{AgentState, Axis, Layout, PaneId, Request, Side, Tab, TabId};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use super::theme::{ActiveTones, state_color};
use super::workspace::Workspace;
use crate::panes;

/// The space between tiles, which is also what the user drags to resize them.
pub const GAP: Pixels = px(6.0);

/// Where each split was last drawn, by its path in the layout.
pub type SplitBounds = Rc<RefCell<HashMap<Vec<usize>, Bounds<Pixels>>>>;

/// A divider being dragged.
#[derive(Clone)]
pub struct Resizing {
    tab: TabId,
    path: Vec<usize>,
    index: usize,
    axis: Axis,
    /// The share the panes before the two beside the divider take.
    before: f32,
}

#[derive(Clone)]
pub struct DraggedPane {
    pub id: PaneId,
    title: SharedString,
}

/// Follows the mouse while something is dragged.
pub struct DragLabel(pub SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .bg(cx.tones().raised)
            .border_1()
            .border_color(cx.theme().primary)
            .text_color(cx.theme().foreground)
            .text_sm()
            .shadow_md()
            .child(self.0.clone())
    }
}

impl Workspace {
    pub fn render_tiles(&mut self, tab: &Tab, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let alone = tab.layout.panes().len() == 1;
        let layout = tab.zoomed.map_or_else(|| tab.layout.clone(), Layout::Pane);
        div()
            .size_full()
            .p(GAP)
            .pt_0()
            .on_mouse_move(cx.listener(Self::drag_divider))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(self.render_layout(&layout, tab, &mut Vec::new(), alone, window, cx))
            .into_any_element()
    }

    fn render_layout(
        &mut self,
        layout: &Layout,
        tab: &Tab,
        path: &mut Vec<usize>,
        alone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Layout::Split { axis, children, shares } = layout else {
            let Layout::Pane(pane) = layout else { return div().into_any_element() };
            return self.render_tile(*pane, tab, alone, window, cx);
        };
        let place = path.clone();
        let splits = self.splits.clone();
        let mut split = div().size_full().flex().on_prepaint(move |bounds, _, _| {
            splits.borrow_mut().insert(place, bounds);
        });
        split = if *axis == Axis::Horizontal { split.flex_row() } else { split.flex_col() };
        for (index, (child, share)) in children.iter().zip(shares).enumerate() {
            if index > 0 {
                split = split.child(self.render_divider(tab.id, path, index - 1, *axis, shares, cx));
            }
            path.push(index);
            let child = self.render_layout(child, tab, path, alone, window, cx);
            path.pop();
            // Grown from nothing by their shares, so the dividers' own space does not count.
            split = split
                .child(div().flex_grow(*share).flex_shrink(1.0).flex_basis(px(0.0)).min_w_0().min_h_0().child(child));
        }
        split.into_any_element()
    }

    fn render_divider(
        &self,
        tab: TabId,
        path: &[usize],
        index: usize,
        axis: Axis,
        shares: &[f32],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let resizing = Resizing { tab, path: path.to_vec(), index, axis, before: shares[..index].iter().sum() };
        let id = ElementId::Name(format!("divider-{path:?}-{index}").into());
        let divider = div().id(id).flex_none().group("divider").flex().items_center().justify_center();
        let line = div().rounded_full().group_hover("divider", |line| line.bg(cx.theme().primary));
        let (divider, line) = match axis {
            Axis::Horizontal => (divider.w(GAP).h_full().cursor_col_resize(), line.w(px(2.0)).h(relative(0.3))),
            Axis::Vertical => (divider.h(GAP).w_full().cursor_row_resize(), line.h(px(2.0)).w(relative(0.3))),
        };
        divider.child(line).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if event.click_count == 2 {
                    let request = Request::Balance { tab };
                    this.hub.update(cx, |hub, cx| hub.request(request, cx));
                } else {
                    this.resizing = Some(resizing.clone());
                }
                cx.stop_propagation();
            }),
        )
    }

    fn drag_divider(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(Resizing { tab, path, index, axis, before }) = self.resizing.clone() else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            return;
        }
        let Some(bounds) = self.splits.borrow().get(&path).copied() else { return };
        let at = match axis {
            Axis::Horizontal => (event.position.x - bounds.left()) / bounds.size.width,
            Axis::Vertical => (event.position.y - bounds.top()) / bounds.size.height,
        };
        let share = at - before;
        self.hub.update(cx, |hub, cx| {
            // Shown at once; the daemon's state says the same a moment later.
            if let Some(tab) = hub.state.tab_mut(tab) {
                tab.layout.resize(&path, index, share);
            }
            hub.request(Request::Resize { tab, path, index, share }, cx);
            cx.notify();
        });
    }

    fn render_tile(
        &mut self,
        id: PaneId,
        tab: &Tab,
        alone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(view) = self.pane_view(id, window, cx) else { return div().into_any_element() };
        let active = tab.active_pane == id;
        let border = if active && !alone { cx.theme().primary.opacity(0.55) } else { cx.theme().border };
        let header = (!alone || tab.zoomed.is_some()).then(|| self.render_header(id, active, tab.zoomed.is_some(), cx));
        let dropping = self.drop_side.filter(|(pane, _)| *pane == id).map(|(_, side)| side);
        v_flex()
            .id(("tile", id))
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(border)
            .bg(cx.theme().background)
            .children(header)
            .child(div().flex_1().min_h_0().child(view.view))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedPane>, _, cx| {
                let side = event
                    .bounds
                    .contains(&event.event.position)
                    .then(|| side_at(event.event.position, event.bounds))
                    .filter(|_| event.drag(cx).id != id);
                let dropping = side.map(|side| (id, side));
                let was_here = this.drop_side.is_some_and(|(pane, _)| pane == id);
                if dropping != this.drop_side && (dropping.is_some() || was_here) {
                    this.drop_side = dropping;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedPane, _, cx| {
                if let Some((target, side)) = this.drop_side.take().filter(|_| dragged.id != id) {
                    let request = Request::MovePane { pane: dragged.id, target, side };
                    this.hub.update(cx, |hub, cx| hub.request(request, cx));
                }
                cx.notify();
            }))
            .children(dropping.map(|side| drop_target(side, cx)))
            .into_any_element()
    }

    fn render_header(
        &self,
        id: PaneId,
        active: bool,
        zoomed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let pane = self.hub.read(cx).state.panes.get(&id).cloned();
        let title: SharedString = pane.as_ref().map(|pane| pane.title.clone()).unwrap_or_default().into();
        let agent = pane.as_ref().and_then(|pane| pane.agent.clone());
        let icon = pane.as_ref().map_or(IconName::Square, |pane| panes::icon(&pane.content));
        let button = |name: &'static str, icon: IconName, tip: &'static str| {
            Button::new((name, id)).ghost().xsmall().icon(Icon::new(icon)).tooltip(tip)
        };
        let ask = |request: Request| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.hub.update(cx, |hub, cx| hub.request(request.clone(), cx));
            })
        };
        let split = |side| Request::Split { pane: Some(id), side, open: Default::default() };
        let (right, down, zoom, close) = (
            ask(split(Side::Right)),
            ask(split(Side::Down)),
            ask(Request::Zoom { pane: Some(id) }),
            ask(Request::Close { pane: Some(id) }),
        );
        h_flex()
            .id(("header", id))
            .group("header")
            .flex_none()
            .h(px(30.0))
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(if active { cx.theme().foreground } else { cx.theme().muted_foreground })
            .child(Icon::new(icon).xsmall())
            .child(div().truncate().child(title.clone()))
            .children(agent.map(|agent| {
                let words = agent_words(agent.state, agent.message.as_deref());
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(state_color(agent.state, cx))
                    .child(div().flex_none().size(px(6.0)).rounded_full().bg(state_color(agent.state, cx)))
                    .child(div().truncate().child(words))
            }))
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover("header", |buttons| buttons.visible())
                    .child(button("split-right", IconName::Columns2, "Split right").on_click(right))
                    .child(button("split-down", IconName::Rows2, "Split down").on_click(down))
                    .child(
                        button("zoom", if zoomed { IconName::Minimize2 } else { IconName::Maximize2 }, "Zoom")
                            .on_click(zoom),
                    )
                    .child(button("close", IconName::X, "Close").on_click(close)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.hub.update(cx, |hub, cx| hub.request(Request::Focus { pane: id }, cx));
                }),
            )
            .on_drag(DraggedPane { id, title: title.clone() }, |dragged, _, _, cx| {
                cx.new(|_| DragLabel(dragged.title.clone()))
            })
    }
}

/// An agent's state in words, or its own words about it.
pub fn agent_words(state: AgentState, message: Option<&str>) -> SharedString {
    if let Some(message) = message.filter(|_| state != AgentState::Idle) {
        return message.to_owned().into();
    }
    match state {
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Blocked => "waits for you",
        AgentState::Done => "done",
        AgentState::Failed => "failed",
    }
    .into()
}

/// The side of a tile a point is nearest to.
fn side_at(position: Point<Pixels>, bounds: Bounds<Pixels>) -> Side {
    let x = (position.x - bounds.left()) / bounds.size.width - 0.5;
    let y = (position.y - bounds.top()) / bounds.size.height - 0.5;
    match (x.abs() > y.abs(), x > 0.0, y > 0.0) {
        (true, true, _) => Side::Right,
        (true, false, _) => Side::Left,
        (false, _, true) => Side::Down,
        (false, _, false) => Side::Up,
    }
}

/// Shows where a dragged pane will go.
fn drop_target(side: Side, cx: &App) -> impl IntoElement + use<> {
    let half = relative(0.5);
    let target = div()
        .absolute()
        .bg(cx.theme().drop_target)
        .border_2()
        .border_color(cx.theme().primary)
        .rounded(cx.theme().radius_lg);
    match side {
        Side::Left => target.left_0().top_0().bottom_0().w(half),
        Side::Right => target.right_0().top_0().bottom_0().w(half),
        Side::Up => target.top_0().left_0().right_0().h(half),
        Side::Down => target.bottom_0().left_0().right_0().h(half),
    }
}
