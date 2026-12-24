//! The sidebars, none of which is there until it is called: the sessions with their agents, and the files of the project
//! the user is in. Each is at the side of the window the user put it, as wide as they made it, and two at one side share
//! its column. They lie on the ground beside the panes, without a surface of their own.

use std::path::PathBuf;

use casterm_proto::{Axis, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::commands::ClosePane;
use super::files::{Files, Shown};
use super::hub::state;
use super::light::{self, placed};
use super::motion::{self, fade, glide};
use super::sessions::View;
use super::theme::ActiveTones;
use super::tiles::{CORNER, GAP, render_grip};
use super::top::HEIGHT;
use super::windows;
use super::workspace::Workspace;
use crate::ui::DragLabel;

/// How wide a sidebar is until the user makes it wider or narrower.
pub const WIDTH: Pixels = px(264.0);
/// Beside what is in a sidebar.
pub const ASIDE: f32 = 10.0;
const NARROWEST: Pixels = px(220.0);
const WIDEST: Pixels = px(560.0);
/// How wide the panes are at least, beside whatever sidebars there are.
const PANES: Pixels = px(376.0);
/// How high each of two in a column is at least.
const LOWEST: Pixels = px(140.0);

/// A side of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Edge {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Sessions,
    Files,
}

/// A sidebar as the user left it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    is_open: bool,
    edge: Edge,
    width: Pixels,
}

/// Where the sidebars are.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bars {
    sessions: Place,
    files: Place,
    /// How much of a column the upper of two has.
    share: f32,
}

/// What of the sidebars is being dragged: the inner side of a column, or what is between two in one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Column(Edge),
    Middle(Edge),
}

/// How wide the columns at both sides are, nothing where none is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Columns {
    pub left: Pixels,
    pub right: Pixels,
}

impl Edge {
    fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

impl Bar {
    const ALL: [Self; 2] = [Self::Sessions, Self::Files];

    fn name(self) -> &'static str {
        match self {
            Self::Sessions => "Sessions",
            Self::Files => "Files",
        }
    }
}

impl Default for Bars {
    fn default() -> Self {
        let at = |edge| Place { is_open: false, edge, width: WIDTH };
        Self { sessions: at(Edge::Left), files: at(Edge::Right), share: 0.5 }
    }
}

impl Bars {
    fn place(&self, bar: Bar) -> &Place {
        match bar {
            Bar::Sessions => &self.sessions,
            Bar::Files => &self.files,
        }
    }

    fn place_mut(&mut self, bar: Bar) -> &mut Place {
        match bar {
            Bar::Sessions => &mut self.sessions,
            Bar::Files => &mut self.files,
        }
    }

    pub fn is_open(&self, bar: Bar) -> bool {
        self.place(bar).is_open
    }

    pub fn edge(&self, bar: Bar) -> Edge {
        self.place(bar).edge
    }

    /// The same places, with nothing there yet.
    pub fn closed(mut self) -> Self {
        Bar::ALL.into_iter().for_each(|bar| self.place_mut(bar).is_open = false);
        self
    }

    fn with(mut self, bar: Bar, change: impl FnOnce(&mut Place)) -> Self {
        change(self.place_mut(bar));
        self
    }

    /// Those that are in a column, from above.
    fn in_column(&self, edge: Edge) -> impl Iterator<Item = Bar> + use<> {
        let bars = *self;
        Bar::ALL.into_iter().filter(move |bar| bars.is_open(*bar) && bars.edge(*bar) == edge)
    }

    /// How wide the columns are: as the user made them, or less where the panes would have no room.
    pub fn columns(&self, window: Pixels) -> Columns {
        let wide = |edge| self.in_column(edge).map(|bar| self.place(bar).width).fold(px(0.0), Pixels::max);
        let (left, right) = (wide(Edge::Left), wide(Edge::Right));
        let fits = ((window - PANES).max(px(0.0)) / (left + right).max(px(1.0))).min(1.0);
        Columns { left: (left * fits).floor(), right: (right * fits).floor() }
    }

    /// Where a sidebar is, or would be if it was there.
    fn frame(&self, bar: Bar, window: Size<Pixels>) -> Bounds<Pixels> {
        let open = self.with(bar, |place| place.is_open = true);
        let (edge, columns) = (open.edge(bar), open.columns(window.width));
        let (x, width) = match edge {
            Edge::Left => (px(0.0), columns.left),
            Edge::Right => (window.width - columns.right, columns.right),
        };
        let height = window.height - HEIGHT;
        let is_alone = open.in_column(edge).count() == 1;
        let upper = open.middle(height);
        let (y, height) = match bar {
            _ if is_alone => (px(0.0), height),
            Bar::Sessions => (px(0.0), upper),
            Bar::Files => (upper, height - upper),
        };
        Bounds::new(point(x, HEIGHT + y), size(width, height))
    }

    pub fn width(&self, bar: Bar, window: &Window) -> Pixels {
        self.frame(bar, window.viewport_size()).size.width
    }

    /// How high the upper of two in a column is.
    fn middle(&self, height: Pixels) -> Pixels {
        let least = LOWEST.min(height / 2.0);
        (height * self.share).clamp(least, height - least).round()
    }

    /// What there is to drag, and where it is.
    fn grips(&self, window: Size<Pixels>) -> Vec<(Grip, Bounds<Pixels>)> {
        let mut grips = Vec::new();
        for edge in [Edge::Left, Edge::Right] {
            let bars: Vec<Bar> = self.in_column(edge).collect();
            let Some(upper) = bars.first().map(|bar| self.frame(*bar, window)) else { continue };
            let x = if edge == Edge::Left { upper.right() - GAP } else { upper.left() };
            grips.push((Grip::Column(edge), Bounds::new(point(x, HEIGHT), size(GAP, window.height - HEIGHT - GAP))));
            if bars.len() > 1 {
                let middle = point(upper.left() + GAP, upper.bottom() - GAP / 2.0);
                grips.push((Grip::Middle(edge), Bounds::new(middle, size(upper.size.width - GAP * 2.0, GAP))));
            }
        }
        grips
    }

    /// Follows the pointer with what it drags.
    fn pull(&mut self, grip: Grip, to: Point<Pixels>, window: Size<Pixels>) {
        match grip {
            Grip::Column(edge) => {
                let columns = self.columns(window.width);
                let (from_edge, other) = match edge {
                    Edge::Left => (to.x, columns.right),
                    Edge::Right => (window.width - to.x, columns.left),
                };
                let most = (window.width - PANES - other).min(WIDEST).max(NARROWEST);
                self.widen(edge, (from_edge + GAP / 2.0).clamp(NARROWEST, most).round());
            }
            Grip::Middle(_) => {
                let height = window.height - HEIGHT;
                self.share = f32::from(to.y - HEIGHT) / f32::from(height).max(1.0);
                self.share = self.middle(height) / height;
            }
        }
    }

    /// Gives what is dragged the size it has at first.
    fn reset(&mut self, grip: Grip) {
        match grip {
            Grip::Column(edge) => self.widen(edge, WIDTH),
            Grip::Middle(_) => self.share = Self::default().share,
        }
    }

    fn widen(&mut self, edge: Edge, width: Pixels) {
        self.in_column(edge).for_each(|bar| self.place_mut(bar).width = width);
    }

    /// Where the tabs begin, which is where the panes do beside a column at the left. They begin there without one too,
    /// so that calling it moves nothing, unless it is wider than usual.
    pub fn tabs_from(&self, window: Pixels) -> Pixels {
        let left = self.columns(window).left;
        if left > px(0.0) {
            return left;
        }
        let first = Bar::ALL.into_iter().find(|bar| self.edge(*bar) == Edge::Left);
        first.map_or(WIDTH, |bar| self.place(bar).width.min(WIDTH))
    }
}

/// The sidebars of a window.
pub struct Sidebars {
    pub bars: Bars,
    pub pulled: Option<Grip>,
    /// The one that was picked up last by its header, and the side it would go to now.
    held: Option<Bar>,
    drop: Option<Edge>,
    pub view: View,
    files: Entity<Files>,
}

impl Sidebars {
    pub fn new(files: Entity<Files>) -> Self {
        Self { bars: Bars::default(), pulled: None, held: None, drop: None, view: View::default(), files }
    }
}

#[derive(Clone, Copy)]
struct DraggedBar(Bar);

impl Workspace {
    /// The columns beside the panes. From above they step aside, since every session is in view then.
    pub fn columns(&self, window: &Window) -> Columns {
        if self.above.is_open { Columns::default() } else { self.sidebars.bars.columns(window.viewport_size().width) }
    }

    /// Whether a sidebar is beside the panes.
    pub fn is_beside(&self, bar: Bar) -> bool {
        self.sidebars.bars.is_open(bar) && !self.above.is_open
    }

    fn arrange_bars(&mut self, change: impl FnOnce(&mut Bars), cx: &mut Context<Self>) {
        change(&mut self.sidebars.bars);
        windows::keep_soon(cx);
        cx.notify();
    }

    pub fn toggle_bar(&mut self, bar: Bar, window: &mut Window, cx: &mut Context<Self>) {
        self.arrange_bars(|bars| bars.place_mut(bar).is_open ^= true, cx);
        // The keyboard would be in something nobody sees.
        let is_gone = !self.sidebars.bars.is_open(bar);
        if bar == Bar::Files && is_gone && self.is_in_files(window, cx) {
            self.focus_pane(window, cx);
        }
    }

    /// Whether the keyboard is in the files.
    pub fn is_in_files(&self, window: &Window, cx: &App) -> bool {
        self.sidebars.files.focus_handle(cx).contains_focused(window, cx)
    }

    /// Shows the files or hides them, for who uses the keyboard, which goes there with them.
    pub fn toggle_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_bar(Bar::Files, window, cx);
        if self.is_beside(Bar::Files) {
            self.sidebars.files.focus_handle(cx).focus(window, cx);
        }
    }

    pub fn move_bar(&mut self, bar: Bar, cx: &mut Context<Self>) {
        self.arrange_bars(
            |bars| *bars = bars.with(bar, |place| (place.edge, place.is_open) = (place.edge.other(), true)),
            cx,
        );
    }

    /// Shows a folder among the files.
    pub fn show_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.arrange_bars(|bars| bars.place_mut(Bar::Files).is_open = true, cx);
        self.sidebars.files.update(cx, |files, cx| files.reveal(folder, cx));
    }

    /// What the files are to show: those of the session the user is in, and among them the one in their pane.
    fn shown_files(&self, state: &State, cx: &App) -> Option<Shown> {
        let (session, tab) = self.here(state, cx)?;
        let file = state.panes.get(&tab.active_pane).and_then(|pane| pane.content.path()).cloned();
        Some(Shown { root: session.root.clone(), beside: tab.active_pane, file })
    }

    /// The sidebars, and what is left of them while they go. What `follows` the pointer does not lag behind it.
    pub fn render_sidebars(&mut self, follows: bool, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let size = window.viewport_size();
        let mut all: Vec<AnyElement> = Vec::new();
        for bar in Bar::ALL {
            let edge = self.sidebars.bars.edge(bar);
            // One that changes sides goes at once, and comes in at the other.
            let shown = [Edge::Left, Edge::Right].map(|at| {
                let is_there = at == edge && self.is_beside(bar);
                fade((bar.name(), at as usize), is_there, motion::SHEET, window, cx)
            })[edge as usize];
            // From the first moment, or the keyboard would have nowhere to go until it is seen.
            let is_there = shown > 0.0 || self.is_beside(bar);
            if bar == Bar::Files {
                // Nobody looks at the disk for what is not seen.
                let files = is_there.then(|| self.shown_files(&state(cx), cx)).flatten();
                self.sidebars.files.update(cx, |it, cx| it.show(files, cx));
            }
            if !is_there {
                continue;
            }
            let policy = motion::SHEET.with_travel(!follows);
            let frame = self.sidebars.bars.frame(bar, size);
            let mut frame = glide(("sidebar", bar as usize * 2 + edge as usize), frame, None, policy, window, cx);
            let away = frame.size.width * (1.0 - shown);
            frame.origin.x += if edge == Edge::Left { -away } else { away };
            let content = match bar {
                Bar::Sessions => self.render_sessions(frame.size.width, window, cx).into_any_element(),
                Bar::Files => self.render_files(cx).into_any_element(),
            };
            all.push(placed(frame).overflow_hidden().opacity(shown).child(content).into_any_element());
        }
        if !self.above.is_open {
            let grips = self.sidebars.bars.grips(size);
            all.extend(grips.into_iter().map(|(grip, bounds)| render_bar_grip(grip, bounds, cx)));
        }
        let drop = self.sidebars.drop.filter(|_| cx.has_active_drag());
        if let Some((held, edge)) = self.sidebars.held.zip(drop) {
            let to = self.sidebars.bars.with(held, |place| place.edge = edge).frame(held, size);
            let to = Bounds::from_corners(to.origin + point(px(4.0), px(0.0)), to.bottom_right() - point(px(4.0), GAP));
            all.push(
                light::landing(glide("landing", to, None, motion::SHEET, window, cx), CORNER, cx).into_any_element(),
            );
        }
        all
    }

    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = self.sidebars.files.clone();
        let header = files.update(cx, |files, cx| files.render_header(cx).into_any_element());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.bar_header(Bar::Files, header, cx))
            .child(div().flex_1().min_h_0().child(files))
            // What closes a pane elsewhere closes what the keyboard is in here.
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| this.toggle_bar(Bar::Files, window, cx)))
    }

    /// The row at the top of a sidebar, by which it is dragged to the other side.
    pub fn bar_header(&self, bar: Bar, content: AnyElement, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (this, dragging) = (cx.entity(), cx.entity());
        let to = match self.sidebars.bars.edge(bar) {
            Edge::Left => "Move to the right",
            Edge::Right => "Move to the left",
        };
        let header = div().id(bar.name()).flex_none().px(px(ASIDE)).child(content);
        let header = header.text_color(cx.tones().cool.soft).on_drag(DraggedBar(bar), move |_, _, _, cx| {
            dragging.update(cx, |this, _| this.sidebars.held = Some(bar));
            cx.new(|_| DragLabel::new(bar.name().into()))
        });
        header.context_menu(move |menu, _, _| {
            let (moves, hides) = (this.clone(), this.clone());
            menu.item(
                PopupMenuItem::new(to).on_click(move |_, _, cx| moves.update(cx, |this, cx| this.move_bar(bar, cx))),
            )
            .item(PopupMenuItem::new("Hide").on_click(move |_, window, cx| {
                hides.update(cx, |this, cx| this.toggle_bar(bar, window, cx));
            }))
        })
    }

    /// Has the window's root follow what is dragged of the sidebars, wherever the pointer goes with it.
    pub fn with_dragged_bars(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedBar>, window, cx| {
            let is_left = event.event.position.x < window.viewport_size().width / 2.0;
            let edge = if is_left { Edge::Left } else { Edge::Right };
            if this.sidebars.drop.replace(edge) != Some(edge) {
                cx.notify();
            }
        }))
        .on_drop(cx.listener(|this, dragged: &DraggedBar, _, cx| {
            if let Some(edge) = this.sidebars.drop.take() {
                this.arrange_bars(|bars| bars.place_mut(dragged.0).edge = edge, cx);
            }
        }))
        .when_some(self.sidebars.pulled, |root, grip| {
            root.on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.sidebars.bars.pull(grip, event.position, window.viewport_size());
                    cx.notify();
                } else {
                    this.let_go_of_bars(cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.let_go_of_bars(cx)))
        })
    }

    fn let_go_of_bars(&mut self, cx: &mut Context<Self>) {
        self.sidebars.pulled = None;
        self.arrange_bars(|_| (), cx);
    }
}

fn render_bar_grip(grip: Grip, bounds: Bounds<Pixels>, cx: &mut Context<Workspace>) -> AnyElement {
    let (id, axis) = match grip {
        Grip::Column(edge) => (("column", edge as usize), Axis::Horizontal),
        Grip::Middle(edge) => (("middle", edge as usize), Axis::Vertical),
    };
    let handle = render_grip(id, bounds, axis, cx);
    let handle = handle.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            if event.click_count == 2 {
                this.arrange_bars(|bars| bars.reset(grip), cx);
            } else {
                this.sidebars.pulled = Some(grip);
                cx.notify();
            }
            cx.stop_propagation();
        }),
    );
    handle.into_any_element()
}

/// The sign of a sidebar's button, which says where it comes in.
pub fn sign(edge: Edge) -> IconName {
    match edge {
        Edge::Left => IconName::PanelLeft,
        Edge::Right => IconName::PanelRight,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Pixels, Size, point, px, size};

    use super::{Bar, Bars, Columns, Edge, Grip, HEIGHT, NARROWEST, PANES, WIDEST, WIDTH};

    const WINDOW: Size<Pixels> = size(px(1440.0), px(900.0));

    fn open(sessions: Edge, files: Edge) -> Bars {
        let at = |bars: Bars, bar, edge| bars.with(bar, |place| (place.is_open, place.edge) = (true, edge));
        at(at(Bars::default(), Bar::Sessions, sessions), Bar::Files, files)
    }

    #[test]
    fn a_sidebar_is_at_the_side_it_was_put_and_two_at_one_side_share_it() {
        let bars = open(Edge::Left, Edge::Right);
        assert_eq!(bars.columns(WINDOW.width), Columns { left: WIDTH, right: WIDTH });
        assert_eq!(bars.frame(Bar::Files, WINDOW).left(), WINDOW.width - WIDTH);

        let bars = open(Edge::Right, Edge::Right).with(Bar::Files, |place| place.width = px(400.0));
        assert_eq!(bars.columns(WINDOW.width), Columns { left: px(0.0), right: px(400.0) });
        let (sessions, files) = (bars.frame(Bar::Sessions, WINDOW), bars.frame(Bar::Files, WINDOW));
        assert_eq!((sessions.left(), sessions.size.width), (files.left(), files.size.width));
        assert_eq!((sessions.top(), sessions.bottom(), files.bottom()), (HEIGHT, files.top(), WINDOW.height));
        assert_eq!(bars.closed().columns(WINDOW.width), Columns::default());
    }

    #[test]
    fn the_panes_keep_their_room() {
        let wide = |bars: Bars| {
            let bars = bars.with(Bar::Sessions, |place| place.width = WIDEST);
            bars.with(Bar::Files, |place| place.width = WIDEST)
        };
        for width in [640.0, 900.0, 1440.0].map(px) {
            for bars in [open(Edge::Left, Edge::Right), open(Edge::Left, Edge::Left)] {
                let Columns { left, right } = wide(bars).columns(width);
                assert!(width - left - right >= PANES, "{width} {left} {right}");
            }
        }
    }

    #[test]
    fn what_is_dragged_follows_the_pointer_as_far_as_there_is_room() {
        let mut bars = open(Edge::Left, Edge::Right);
        let mut pull = |edge, x: f32| {
            bars.pull(Grip::Column(edge), point(px(x), px(300.0)), WINDOW);
            bars.columns(WINDOW.width)
        };
        assert_eq!(pull(Edge::Left, 345.0).left, px(350.0));
        assert_eq!(pull(Edge::Right, 1145.0), Columns { left: px(350.0), right: px(300.0) });
        assert_eq!((pull(Edge::Left, 3.0).left, pull(Edge::Left, 1400.0).left), (NARROWEST, WIDEST));

        let mut bars = open(Edge::Left, Edge::Left);
        bars.pull(Grip::Column(Edge::Left), point(px(395.0), px(300.0)), WINDOW);
        bars.pull(Grip::Middle(Edge::Left), point(px(100.0), HEIGHT + px(200.0)), WINDOW);
        assert_eq!(bars.frame(Bar::Sessions, WINDOW).size, size(px(400.0), px(200.0)));
        assert_eq!(bars.frame(Bar::Files, WINDOW).size.width, px(400.0));
        // Neither of them goes away by being made small.
        bars.pull(Grip::Middle(Edge::Left), point(px(100.0), px(5000.0)), WINDOW);
        assert!(bars.frame(Bar::Files, WINDOW).size.height > px(100.0));
    }
}
