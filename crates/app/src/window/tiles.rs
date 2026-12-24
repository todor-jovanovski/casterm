//! A tab's panes: the one the user is in lies in the light, and the others in the shade beside it. Their frames glide to
//! where they belong, while what is in them has its new size at once, or a program would draw itself anew on every frame.

use std::rc::Rc;

use casterm_proto::request::{Kind, Open};
use casterm_proto::{AgentState, Axis, Layout, PaneId, Request, Side, Tab, TabId};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::agents::{self, Offer};
use super::hub::{Hub, request, state};
use super::light::{self, placed};
use super::motion::{self, fade, glide};
use super::places::{Gap, Places, half};
use super::theme::{ActiveTones, Fall};
use super::windows;
use super::workspace::Workspace;
use crate::panes;
use crate::panes::browser::BrowserPane;
use crate::ui::{DragLabel, icon_button};

/// The space between panes, and around them.
pub const GAP: Pixels = px(10.0);
pub const CORNER: Pixels = px(14.0);
pub const HEADER: Pixels = px(38.0);

/// The space of a tab's panes, in the part of the window the tab has.
pub fn space_in(stage: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(stage.origin + point(GAP, px(0.0)), stage.bottom_right() - point(GAP, GAP))
}

/// The panes of the tab that shows, as they were last drawn.
#[derive(Default)]
pub struct Drawn {
    tab: Option<TabId>,
    places: Places,
    /// The window's size, with which panes change theirs at once.
    window: Size<Pixels>,
}

/// A gap being dragged.
pub struct Resizing {
    tab: TabId,
    gap: Gap,
}

#[derive(Clone)]
pub struct DraggedPane {
    pub id: PaneId,
    title: SharedString,
}

/// A pane's frame, as far in the light as it is `lit`, with what is around it.
pub struct Sheet {
    pub frame: Bounds<Pixels>,
    pub corner: Pixels,
    pub lit: f32,
    pub around: Vec<BoxShadow>,
    /// A line of light in it.
    pub edge: Option<BoxShadow>,
    /// Whether it is only its content, as something with the same surface is behind it.
    pub is_bare: bool,
}

impl Sheet {
    pub fn render(self, content: impl IntoElement, cx: &App) -> Div {
        let Self { frame, corner, lit, around, edge, is_bare } = self;
        let tones = cx.tones();
        let layer = || div().absolute().inset_0().rounded(corner);
        let surface = |fall: Fall<Hsla>, brink: f32| layer().bg(fall.paint()).shadow(vec![light::brink(brink)]);
        let (shade, light) = if tones.dark { (0.045, 0.13) } else { (0.4, 0.4) };
        placed(frame)
            .rounded(corner)
            .when(!is_bare, |sheet| {
                let lit = surface(tones.lit, light).opacity(lit);
                sheet.shadow(around).child(surface(tones.shade, shade)).child(lit)
            })
            .children(edge.map(|edge| layer().shadow(vec![edge])))
            .child(layer().overflow_hidden().child(content))
    }
}

/// How a pane is drawn: where it belongs, whether it has the user, and whether another one fills the tab.
#[derive(Clone, Copy)]
struct Tile {
    pane: PaneId,
    place: Bounds<Pixels>,
    is_active: bool,
    is_behind: bool,
}

impl Workspace {
    /// Whether something follows the pointer, which does not lag behind it.
    pub fn is_pulled(&self, window: &Window) -> bool {
        self.resizing.is_some() || self.sidebars.pulled.is_some() || self.drawn.window != window.viewport_size()
    }

    /// Draws a tab's panes, `seen` as far as they have taken the place of its picture from above.
    pub fn render_tiles(
        &mut self,
        tab: &Tab,
        space: Bounds<Pixels>,
        seen: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let places = Places::of(&tab.layout, space, GAP);
        let size = window.viewport_size();
        let follows = self.is_pulled(window);
        let place = |pane| if tab.zoomed == Some(pane) { space } else { places.place(pane).unwrap_or(space) };
        let mut tiles: Vec<Tile> = tab
            .layout
            .panes()
            .into_iter()
            .map(|pane| Tile {
                pane,
                place: place(pane),
                is_active: pane == tab.active_pane,
                is_behind: tab.zoomed.is_some_and(|zoomed| zoomed != pane),
            })
            .collect();
        // The one in the light is nearest to the lamp, so what it hides of that falls on the others.
        tiles.sort_by_key(|tile| tile.is_active);

        let shine = motion::SHINE.with_travel(!follows);
        let pool = glide(("pool", tab.id), place(tab.active_pane), None, shine, window, cx);
        let light = motion::rise("light", motion::DAWN, window, cx);
        let tiles: Vec<_> =
            tiles.into_iter().filter_map(|tile| self.render_tile(tile, tab, follows, seen, window, cx)).collect();
        let gaps = places.gaps.iter().filter(|_| tab.zoomed.is_none()).map(|gap| render_gap(tab.id, gap, cx));
        let gaps: Vec<_> = gaps.collect();
        let drop = self.drop_side.and_then(|(pane, side)| Some(half(places.place(pane)?, side)));
        let drop = drop.map(|half| glide("drop", half, None, motion::SHEET, window, cx));
        self.drawn = Drawn { tab: Some(tab.id), places, window: size };
        div()
            .id("tiles")
            .absolute()
            .inset_0()
            .opacity(seen)
            .on_mouse_move(cx.listener(Self::drag_gap))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_resizing(cx)))
            .on_drag_move(cx.listener(Self::drag_pane))
            .on_drop(cx.listener(|this, dragged: &DraggedPane, _, cx| {
                if let Some((target, side)) = this.drop_side.take() {
                    request(Request::MovePane { pane: dragged.id, target, side }, cx);
                }
                cx.notify();
            }))
            .child(light::pool(pool, light, cx))
            .children(tiles)
            .children(gaps)
            .children(drop.map(|half| light::landing(half, CORNER, cx)))
    }

    fn drag_gap(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return self.end_resizing(cx);
        }
        let Some(Resizing { tab, gap }) = &self.resizing else { return };
        let (tab, path, index, share) = (*tab, gap.path.clone(), gap.index, gap.share(event.position));
        // Shown at once; the daemon's state says the same a moment later.
        Hub::of(cx).update(cx, |hub, cx| {
            if let Some(tab) = Rc::make_mut(&mut hub.state).tab_mut(tab) {
                tab.layout.resize(&path, index, share);
                cx.notify();
            }
        });
        request(Request::Resize { tab, path, index, share }, cx);
    }

    fn end_resizing(&mut self, cx: &mut Context<Self>) {
        if self.resizing.take().is_some() {
            cx.notify();
        }
    }

    /// Finds the side of another pane a dragged one is over.
    fn drag_pane(&mut self, event: &DragMoveEvent<DraggedPane>, _: &mut Window, cx: &mut Context<Self>) {
        let dragged = event.drag(cx).id;
        let over = self.drawn.places.at(event.event.position).filter(|(pane, _)| *pane != dragged);
        if self.drop_side != over {
            self.drop_side = over;
            cx.notify();
        }
    }

    fn render_tile(
        &mut self,
        tile: Tile,
        tab: &Tab,
        follows: bool,
        seen: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Tile { pane, place, is_active, is_behind } = tile;
        let id = ElementId::from(("tile", pane));
        let sheet = motion::SHEET.with_travel(!follows);
        let was_here = self.drawn.tab == Some(tab.id);
        let birth = was_here.then(|| self.drawn.places.birth(place)).flatten();
        let (frame, lit, shown) = window.with_id(id.clone(), |window| {
            let frame = glide("frame", place, birth, sheet, window, cx);
            let lit = fade("lit", is_active, motion::SHINE, window, cx);
            (frame, lit, fade("shown", !is_behind, motion::SHEET, window, cx))
        });
        let view = self.pane_view(pane, window, cx).filter(|_| shown > 0.0 || !is_behind)?;
        view.light.set(lit);
        let is_alone = matches!(tab.layout, Layout::Pane(_));
        let state = state(cx);
        let shown_pane = state.panes.get(&pane)?;
        let (agent, is_terminal) = (shown_pane.agent.as_ref(), shown_pane.content.kind() == Kind::Terminal);
        // The tab says all there is to say of a pane that is alone in it and has no agent.
        let header = (!is_alone || agent.is_some()).then(|| self.render_header(tile, tab, cx));
        let asks = agent.is_some_and(|agent| agent.state == AgentState::Blocked) && !is_active;
        let tones = *cx.tones();
        let shade = light::in_shade(cx);
        let shows = shade + (1.0 - shade) * lit;
        let page = view.as_a::<BrowserPane>();
        if let Some(browser) = &page {
            browser.update(cx, |browser, cx| browser.dim(shows, cx));
        }
        // A bright page would turn dark for a moment if a surface came between it and its picture.
        let is_bare = page.is_some() && seen < 1.0;
        let aside = (frame.center().x - window.viewport_size().width / 2.0) / window.viewport_size().width;
        let mut around = light::shadow_of_lit(aside, lit, cx);
        around.extend(asks.then(|| light::behind_asking(cx)));
        let held = if self.held_pane(cx) == Some(pane) { 0.5 } else { 1.0 };
        let edge = asks.then(|| light::edge(tones.asks.light.opacity(0.34)));
        let content = v_flex()
            .w(place.size.width)
            .h(place.size.height)
            .opacity(shows)
            .text_color(tones.cool.text.blend(tones.plain.opacity(lit)))
            // A screen without a header over it would begin in the corner.
            .when(header.is_none() && is_terminal, |it| it.pt(px(8.0)))
            .children(header)
            .child(div().flex_1().min_h_0().child(view.view));
        let sheet = Sheet { frame, corner: CORNER, lit, around, edge, is_bare };
        let tile = sheet.render(content, cx).id(id).opacity(shown * held);
        Some(tile.into_any_element())
    }

    /// The pane that is being dragged by its header.
    fn held_pane(&self, cx: &App) -> Option<PaneId> {
        self.held.filter(|_| cx.has_active_drag())
    }

    fn render_header(&self, tile: Tile, tab: &Tab, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = tile.pane;
        let state = state(cx);
        let pane = &state.panes[&id];
        let tones = *cx.tones();
        let ink = if tile.is_active { tones.ink } else { tones.cool };
        let title = pane.agent.as_ref().map_or_else(|| pane.title.clone().into(), agents::name);
        let mark = match &pane.agent {
            Some(agent) => agents::light(agent.state, cx).into_any_element(),
            None => Icon::new(panes::icon(&pane.content)).xsmall().into_any_element(),
        };
        let says = pane.agent.as_ref().map(|agent| {
            let is_news = matches!(agent.state, AgentState::Blocked | AgentState::Failed);
            let lamp = agents::lamp(agent.state, cx).filter(|_| is_news);
            div().min_w_0().truncate().text_color(lamp.map_or(ink.faint, |lamp| lamp.ink)).child(agents::words(agent))
        });
        let split = |side| {
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                request(Request::Split { pane: Some(id), side, whole: false, open: Open::default() }, cx);
            }
        };
        let is_alone = matches!(tab.layout, Layout::Pane(_));
        let (zoom, zoom_tip) = if tab.zoomed.is_some() {
            (IconName::Minimize2, "Give it its size back")
        } else {
            (IconName::Maximize2, "Fill the tab")
        };
        let header = h_flex()
            .id(("header", id))
            .group("header")
            .flex_none()
            .h(HEADER)
            .pl(px(15.0))
            .pr_2()
            .gap(px(9.0))
            .text_color(ink.faint)
            .child(mark)
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.6))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink.text)
                    .child(title.clone()),
            )
            .children(says)
            .child(div().flex_1())
            .children(if tile.is_active { agents::answers(id, &state, Offer::YesOrNo, Some(id), cx) } else { None })
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover("header", |buttons| buttons.visible())
                    .child(icon_button("right", IconName::Columns2, "Split right").on_click(split(Side::Right)))
                    .child(icon_button("down", IconName::Rows2, "Split down").on_click(split(Side::Down)))
                    .children((!is_alone).then(|| {
                        icon_button("zoom", zoom, zoom_tip)
                            .on_click(move |_, _, cx| request(Request::Zoom { pane: Some(id) }, cx))
                    }))
                    .child(icon_button("close", IconName::X, "Close").on_click(
                        cx.listener(move |this, _, _, cx| this.close(Request::Close { pane: Some(id) }, cx)),
                    )),
            )
            .on_mouse_down(MouseButton::Left, move |_, _, cx| windows::go_to(id, cx));
        if is_alone {
            return header;
        }
        let this = cx.weak_entity();
        header
            .on_click(move |event, _, cx| {
                if event.click_count() == 2 {
                    request(Request::Zoom { pane: Some(id) }, cx);
                }
            })
            .on_drag(DraggedPane { id, title }, move |dragged, _, _, cx| {
                let _ = this.update(cx, |this, _| this.held = Some(dragged.id));
                cx.new(|_| DragLabel::new(dragged.title.clone()))
            })
    }
}

/// A gap between panes, which drags them larger and smaller, and gives all of the tab the same space at a double click.
fn render_gap(tab: TabId, gap: &Gap, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let id = ElementId::Name(format!("gap-{:?}-{}", gap.path, gap.index).into());
    let dragged = gap.clone();
    render_grip(id, gap.bounds, gap.axis, cx).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            if event.click_count == 2 {
                request(Request::Balance { tab }, cx);
            } else {
                this.resizing = Some(Resizing { tab, gap: dragged.clone() });
            }
            cx.stop_propagation();
        }),
    )
}

/// What the user takes to make what is beside it larger and smaller, which shows once the pointer is there.
pub fn render_grip(id: impl Into<ElementId>, bounds: Bounds<Pixels>, axis: Axis, cx: &App) -> Stateful<Div> {
    let handle = div().rounded(px(3.0)).group_hover("grip", |handle| handle.bg(cx.theme().primary.opacity(0.7)));
    let (cursor, handle) = match axis {
        Axis::Horizontal => (CursorStyle::ResizeLeftRight, handle.w(px(4.0)).h(px(40.0))),
        Axis::Vertical => (CursorStyle::ResizeUpDown, handle.w(px(40.0)).h(px(4.0))),
    };
    let grip = placed(bounds).id(id).group("grip").flex().items_center().justify_center();
    grip.cursor(cursor).child(handle)
}
