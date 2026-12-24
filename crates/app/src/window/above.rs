//! From above: every session of the window is a row with its tabs side by side, and the tab the user came from shrinks
//! into its place among them. Terminals and code are drawn small, and nothing asks a program for another size.

use std::collections::HashMap;

use casterm_proto::request::Kind;
use casterm_proto::{AgentState, Pane, PaneId, Session, SessionId, State, Tab, TabId};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::agents;
use super::hub::state;
use super::island::Mode;
use super::light::{self, glow, placed};
use super::motion::{self, fade, glide};
use super::places::Places;
use super::theme::ActiveTones;
use super::tiles::{CORNER, GAP, HEADER, Sheet, space_in};
use super::top;
use super::windows::{self, Place, nearest};
use super::workspace::Workspace;
use crate::panes;
use crate::panes::browser::{self, BrowserPane};
use crate::panes::editor::EditorPane;
use crate::panes::terminal::{SmallTerminal, TerminalView};

/// What the user sees from above, and what of it they are at.
pub struct Above {
    pub is_open: bool,
    focus: FocusHandle,
    /// The pane they came from. Once they are in another one, they stepped in.
    from: Option<PaneId>,
    picked: Pick,
    /// The tabs there are, as the window knew them last.
    places: Vec<Place>,
    /// How far all rows are scrolled, and each on its own.
    rolled: f32,
    aside: HashMap<SessionId, f32>,
    /// Whether they scroll, which nothing glides behind.
    rolls: bool,
    /// The terminals as they are drawn from here, those among them that no pane shows with views of their own.
    terminals: HashMap<PaneId, Entity<SmallTerminal>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Tab(TabId),
    /// The empty slot after the last session, for one more.
    New,
}

/// Where the rows begin, below the island and behind their names.
const TOP: f32 = 66.0;
const LEFT: f32 = 190.0;
const NAME: f32 = 28.0;
/// Below a row, for the names of its tabs.
const NAMES: f32 = 34.0;
const BETWEEN: f32 = 18.0;
const FROM_EDGE: f32 = 12.0;
/// A row is as high as there is room, but no smaller than one can tell tabs apart.
const LOWEST: f32 = 116.0;
const HIGHEST: f32 = 190.0;
/// Tabs are as far apart as their names need, though they may be narrower.
const NAME_OF_TAB: f32 = 112.0;
/// What comes into view does so with a little of what is behind it.
const CLEAR: f32 = 24.0;
/// How much of what is in a pane shows from above.
const SHOWN: f32 = 0.85;

/// Where everything is from above, before it is scrolled.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Slots {
    window: Size<f32>,
    /// How wide a tab is, at its own size.
    width: f32,
    rows: usize,
    /// From one row to the next.
    step: f32,
    /// How large a tab is, of its size.
    scale: f32,
}

impl Slots {
    /// Takes the part of the window a tab has, and how many sessions there are, after which there is one more row for a
    /// new one.
    fn of(window: Size<Pixels>, stage: Bounds<Pixels>, sessions: usize) -> Self {
        let window = window.map(f32::from);
        let rows = sessions + 1;
        let step = ((window.height - TOP - 6.0) / rows as f32).clamp(LOWEST, HIGHEST);
        let scale = (step - NAMES) / f32::from(stage.size.height);
        Self { window, width: stage.size.width.into(), rows, step, scale }
    }

    /// The size of a tab without the top over it.
    fn size(&self) -> Size<f32> {
        size(self.width * self.scale, self.step - NAMES)
    }

    fn at(&self, row: usize, column: usize) -> Point<f32> {
        point(LEFT + column as f32 * self.pitch(), TOP + row as f32 * self.step)
    }

    /// From one tab to the next.
    fn pitch(&self) -> f32 {
        self.size().width.max(NAME_OF_TAB) + BETWEEN
    }

    /// How far all rows can be scrolled, and one with some tabs.
    fn tall(&self) -> f32 {
        (self.rows as f32 * self.step - (self.window.height - TOP - 6.0)).max(0.0)
    }

    fn wide(&self, tabs: usize) -> f32 {
        (tabs as f32 * self.pitch() - (self.window.width - LEFT - FROM_EDGE)).max(0.0)
    }

    /// The row at a height in the window.
    fn row_at(&self, y: f32, rolled: f32) -> Option<usize> {
        let row = (y - TOP + rolled) / self.step;
        (row >= 0.0 && row < self.rows as f32).then_some(row as usize)
    }

    /// How far rows are scrolled so that one is in view.
    fn rolled_to(&self, row: usize, rolled: f32) -> f32 {
        let (top, room) = (row as f32 * self.step, self.window.height - TOP - 6.0);
        let rolled = if top < rolled { top } else { rolled.max(top + self.step - room) };
        rolled.clamp(0.0, self.tall())
    }

    /// How far a row is scrolled so that one of its tabs is in view.
    fn aside_to(&self, column: usize, tabs: usize, aside: f32) -> f32 {
        let (width, room) = (self.size().width, self.window.width - LEFT - FROM_EDGE);
        let left = column as f32 * self.pitch();
        let aside = if left < aside { left - CLEAR } else { aside.max(left + width - room + CLEAR) };
        aside.clamp(0.0, self.wide(tabs))
    }
}

impl Above {
    pub fn new(cx: &App) -> Self {
        Self {
            is_open: false,
            focus: cx.focus_handle(),
            from: None,
            picked: Pick::New,
            places: Vec::new(),
            rolled: 0.0,
            aside: HashMap::new(),
            rolls: false,
            terminals: HashMap::new(),
        }
    }

    /// The tab that is chosen, unless the empty slot is.
    pub fn picked(&self) -> Option<TabId> {
        if let Pick::Tab(tab) = self.picked { Some(tab) } else { None }
    }

    /// Lets go of what is only needed while the user is here.
    pub fn forget(&mut self) {
        self.terminals.clear();
    }
}

/// A tab as it is seen from above.
struct Small<'a> {
    tab: &'a Tab,
    /// Its place at the scale it has now, and that scale.
    at: Point<Pixels>,
    scale: f32,
    /// How much it is chosen, and with it all of its panes.
    lit: f32,
    /// How far the user is in it, where only their pane is lit.
    within: f32,
}

impl Workspace {
    /// Steps back until every session is in view, or in again.
    pub fn toggle_above(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.above.is_open {
            return self.step_in(window, cx);
        }
        let state = state(cx);
        let Some((_, tab)) = self.here(&state, cx) else { return };
        // Whatever they looked for in the island is behind them.
        self.island.update(cx, |island, cx| island.close(window, cx));
        (self.above.is_open, self.above.rolls) = (true, false);
        (self.above.from, self.above.picked) = (Some(tab.active_pane), Pick::Tab(tab.id));
        self.above.places = self.places_above(&state, cx);
        self.above.focus.focus(window, cx);
        self.take_pictures(cx);
        self.show_picked(window, cx);
        cx.notify();
    }

    /// Goes back to where the user is by now.
    pub fn step_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.above.is_open = false;
        self.focus_pane(window, cx);
        cx.notify();
    }

    /// Steps in once the user went anywhere, whatever took them there. A tab that closes takes them nowhere: when it was
    /// the chosen one, the one beside it is.
    pub fn follow_from_above(&mut self, state: &State, window: &mut Window, cx: &mut Context<Self>) {
        if !self.above.is_open {
            return;
        }
        let (now, pane) = (self.places_above(state, cx), self.pane(cx));
        let were = std::mem::replace(&mut self.above.places, now.clone());
        if let Some(at) = were.iter().position(|place| Some(place.tab) == self.above.picked())
            && !now.iter().any(|place| place.tab == were[at].tab)
        {
            let left = |place: &Place| now.iter().any(|it| it.tab == place.tab).then_some(*place);
            let (before, after) = were.split_at(at);
            let near = nearest(were[at].session, after.iter().filter_map(left), before.iter().filter_map(left));
            self.above.picked = near.map_or(Pick::New, |place| Pick::Tab(place.tab));
            self.show_picked(window, cx);
        }
        if self.above.from.is_some_and(|from| !state.panes.contains_key(&from)) {
            self.above.from = pane;
        } else if pane != self.above.from {
            self.step_in(window, cx);
        }
    }

    fn go_to_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.above.picked {
            Pick::Tab(tab) => {
                if let Some(tab) = state(cx).tab(tab) {
                    windows::go_to(tab.active_pane, cx);
                }
                self.step_in(window, cx);
            }
            Pick::New => self.find(Mode::Folders, window, cx),
        }
    }

    fn places_above(&self, state: &State, cx: &App) -> Vec<Place> {
        let rows = self.rows_above(state, cx).into_iter();
        rows.flat_map(|(session, tabs)| tabs.into_iter().map(|tab| Place { tab: tab.id, session: session.id }))
            .collect()
    }

    fn slots(&self, sessions: usize, window: &Window) -> Slots {
        Slots::of(window.viewport_size(), self.stage(window), sessions)
    }

    /// The window's sessions with their tabs in it.
    fn rows_above<'a>(&self, state: &'a State, cx: &App) -> Vec<(&'a Session, Vec<&'a Tab>)> {
        self.sessions(state, cx).into_iter().map(|session| (session, self.tabs(session, cx))).collect()
    }

    fn key_above(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (down, right) = match event.keystroke.key.as_str() {
            "left" => (0, -1),
            "right" => (0, 1),
            "up" => (-1, 0),
            "down" => (1, 0),
            "enter" => {
                cx.stop_propagation();
                return self.go_to_picked(window, cx);
            }
            "escape" => {
                cx.stop_propagation();
                return self.step_in(window, cx);
            }
            _ => return,
        };
        cx.stop_propagation();
        let state = state(cx);
        let rows = self.rows_above(&state, cx);
        let place = |tabs: &Vec<&Tab>| tabs.iter().position(|tab| self.above.picked == Pick::Tab(tab.id));
        let (row, column) =
            rows.iter().enumerate().find_map(|(row, (_, tabs))| Some((row, place(tabs)?))).unwrap_or((rows.len(), 0));
        let row = row.saturating_add_signed(down).min(rows.len());
        let picked = rows.get(row).and_then(|(_, tabs)| {
            tabs.get(column.saturating_add_signed(right).min(tabs.len() - 1)).map(|tab| Pick::Tab(tab.id))
        });
        self.above.picked = picked.unwrap_or(Pick::New);
        self.show_picked(window, cx);
        cx.notify();
    }

    /// Scrolls to what is chosen.
    fn show_picked(&mut self, window: &Window, cx: &App) {
        let state = state(cx);
        let rows = self.rows_above(&state, cx);
        let slots = self.slots(rows.len(), window);
        let row = rows.iter().position(|(_, tabs)| tabs.iter().any(|tab| self.above.picked == Pick::Tab(tab.id)));
        self.above.rolls = false;
        self.above.rolled = slots.rolled_to(row.unwrap_or(rows.len()), self.above.rolled);
        if let Some((session, tabs)) = row.map(|row| &rows[row])
            && let Some(column) = tabs.iter().position(|tab| self.above.picked == Pick::Tab(tab.id))
        {
            let aside = self.above.aside.entry(session.id).or_default();
            *aside = slots.aside_to(column, tabs.len(), *aside);
        }
    }

    /// Scrolls the row under the pointer, or all of them.
    fn roll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let state = state(cx);
        let rows = self.rows_above(&state, cx);
        let slots = self.slots(rows.len(), window);
        let delta = event.delta.pixel_delta(px(20.0)).map(f32::from);
        let row = slots.row_at(event.position.y.into(), self.above.rolled).and_then(|row| rows.get(row));
        self.above.rolls = true;
        if delta.x.abs() > delta.y.abs() || slots.tall() == 0.0 {
            let by = if delta.x == 0.0 { delta.y } else { delta.x };
            if let Some((session, tabs)) = row {
                let aside = self.above.aside.entry(session.id).or_default();
                *aside = (*aside - by).clamp(0.0, slots.wide(tabs.len()));
            }
        } else {
            self.above.rolled = (self.above.rolled - delta.y).clamp(0.0, slots.tall());
        }
        cx.notify();
    }

    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.above.picked != pick {
            self.above.picked = pick;
            cx.notify();
        }
    }

    /// Everything as it is from above, `away` as far as the user has stepped back.
    pub fn render_above(&mut self, away: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = state(cx);
        let rows = self.rows_above(&state, cx);
        let (slots, stage) = (self.slots(rows.len(), window), self.stage(window));
        let here = self.here(&state, cx).map(|(_, tab)| tab.id);
        let (is_open, picked) = (self.above.is_open, self.above.picked);
        let glides = motion::STEP.with_travel(!self.above.rolls);
        let mut names = Vec::new();
        let (mut others, mut own) = (Vec::new(), None);
        for (row, (session, tabs)) in rows.iter().enumerate() {
            let aside = self.above.aside.get(&session.id).copied().unwrap_or_default().min(slots.wide(tabs.len()));
            let is_scrolled = slots.wide(tabs.len()) > 0.0;
            let mut is_mine = false;
            for (column, tab) in tabs.iter().enumerate() {
                let to = slots.at(row, column) - point(aside, self.above.rolled);
                let slot = Bounds::new(to.map(px), slots.size().map(px));
                let slot = glide(("slot", tab.id), slot, None, glides, window, cx);
                let is_picked = is_open && picked == Pick::Tab(tab.id);
                is_mine |= is_picked;
                let lit = fade(("picked", tab.id), is_picked, motion::SHINE, window, cx);
                let at = slot.origin - stage.origin * slots.scale;
                if here == Some(tab.id) {
                    // The one the user is in grows into the window, or shrinks from it.
                    let scale = 1.0 + (slots.scale - 1.0) * away;
                    let small = Small { tab, at: at * away, scale, lit, within: 1.0 - away };
                    own = Some(self.render_small(&small, &state, window, cx));
                } else if slot.right() > px(LEFT)
                    && slot.bottom() > px(TOP)
                    && slot.top() < window.viewport_size().height
                {
                    let small = Small { tab, at, scale: slots.scale, lit, within: 0.0 };
                    let small = self.render_small(&small, &state, window, cx);
                    // What is scrolled away goes behind the names of the sessions.
                    let clip = Bounds::from_corners(point(px(LEFT - 40.0), px(0.0)), window.viewport_size().into());
                    others.push(clipped(small, clip));
                }
                names.push(self.render_name(tab, slot, &state, is_picked, cx).opacity(away));
            }
            let top = px(TOP + row as f32 * slots.step - self.above.rolled);
            names.push(render_session(session, tabs.len(), is_scrolled, top, slots, is_mine, cx).opacity(away));
        }
        let new = self.render_new(slots, rows.len(), is_open && picked == Pick::New, window, cx).opacity(away);
        let above = div()
            .id("above")
            .absolute()
            .inset_0()
            .track_focus(&self.above.focus)
            .on_key_down(cx.listener(Self::key_above))
            .on_scroll(cx.listener(Self::roll))
            .children(others)
            // They come out of the ground as it goes off them, which draws none of them again.
            .child(div().absolute().inset_0().bg(cx.tones().ground.paint()).opacity(1.0 - away))
            .child(new)
            .children(names)
            .children(own);
        above.into_any_element()
    }

    /// A tab with all of its panes, at a scale.
    fn render_small(&mut self, small: &Small, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Small { tab, at, scale, lit, within } = *small;
        let stage = self.stage(window);
        let space = space_in(stage);
        let places = Places::of(&tab.layout, space, GAP);
        let onto = |place: Bounds<Pixels>| Bounds::new(at + place.origin * scale, place.size.map(|side| side * scale));
        let lit_of = |pane| lit + (if pane == tab.active_pane { 1.0 } else { 0.0 } - lit) * within;
        let tones = *cx.tones();
        let shown = tab.layout.panes().into_iter().filter(|pane| tab.zoomed.is_none_or(|zoomed| zoomed == *pane));
        let panes: Vec<_> = shown
            .filter_map(|id| {
                let frame = onto(if tab.zoomed.is_some() { space } else { places.place(id)? });
                let (pane, lit) = (state.panes.get(&id)?, lit_of(id));
                let asks = pane.agent_state() == Some(AgentState::Blocked);
                let around = if asks {
                    vec![glow(tones.asks.light.opacity(0.42), 95.0 * scale, 30.0 * scale)]
                } else {
                    Vec::new()
                };
                let corner = CORNER * scale.max(0.5);
                let content = self.render_picture(pane, scale, window, cx);
                let content = v_flex()
                    .size_full()
                    .opacity(SHOWN)
                    .text_color(tones.cool.text.blend(tones.plain.opacity(lit)))
                    .children(render_header(pane, tab, scale, lit, cx))
                    .child(div().relative().flex_1().min_h_0().child(content));
                Some(Sheet { frame, corner, lit, around, edge: None, is_bare: false }.render(content, cx))
            })
            .collect();
        let whole = onto(space);
        let light = glow(tones.shine.opacity(0.14 * lit), 120.0 * scale, 50.0 * scale);
        let pick = Pick::Tab(tab.id);
        let hit = placed(onto(stage));
        div()
            .absolute()
            .inset_0()
            .child(placed(whole).rounded(CORNER * scale).shadow(vec![light]))
            .children(panes)
            .when(self.above.is_open, |it| {
                it.child(
                    hit.id(("pick", tab.id))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| this.pick(pick, cx)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.above.picked = pick;
                            this.go_to_picked(window, cx);
                        })),
                )
            })
    }

    /// What is in a pane, small: its screen or its code, and the sign of what would say nothing at that size.
    fn render_picture(&mut self, pane: &Pane, scale: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = self.known_view(pane.id);
        if pane.content.kind() == Kind::Terminal {
            let small = self.above.terminals.entry(pane.id).or_insert_with(|| {
                // One in a tab nobody has opened yet is shown too, for as long as the user is here.
                let terminal = view.and_then(|view| view.as_a());
                let terminal = terminal.unwrap_or_else(|| cx.new(|cx| TerminalView::new(pane.id, window, cx)));
                cx.new(|cx| SmallTerminal::new(terminal, scale, false, cx))
            });
            let small = small.clone();
            small.update(cx, |small, cx| small.set_scale(scale, cx));
            return small.cached(StyleRefinement::default().size_full()).into_any_element();
        }
        if let Some(picture) = view.as_ref().and_then(|view| view.as_a::<EditorPane>()?.read(cx).picture(scale)) {
            return picture;
        }
        if let Some(page) = view.as_ref().and_then(|view| view.as_a::<BrowserPane>()?.read(cx).picture()) {
            // Below its bar, in the corners of the pane.
            let page = img(page).size_full().object_fit(ObjectFit::Cover).rounded_b(CORNER * scale.max(0.5));
            return div().size_full().pt(browser::BAR * scale).child(page).into_any_element();
        }
        let sign = Icon::new(panes::icon(&pane.content)).size(px(26.0));
        let ink = cx.tones().cool.faint;
        div().size_full().flex().items_center().justify_center().text_color(ink).child(sign).into_any_element()
    }

    /// A tab's name below it, with what its most urgent agent says.
    fn render_name(&self, tab: &Tab, slot: Bounds<Pixels>, state: &State, is_picked: bool, cx: &App) -> Div {
        let tones = cx.tones();
        let agents = tab.layout.panes().into_iter().filter_map(|pane| state.panes.get(&pane)?.agent.as_ref());
        let agent = agents.max_by_key(|agent| agent.state.urgency());
        let is_hidden = slot.left() < px(LEFT - 1.0) || slot.bottom() < px(TOP);
        let below = Bounds::new(
            point(slot.left() + px(4.0), slot.bottom() + px(1.0)),
            size(slot.size.width.max(px(NAME_OF_TAB)) - px(6.0), px(26.0)),
        );
        let name = SharedString::from(top::title(tab, state));
        let ink = if is_picked { tones.ink.text } else { tones.cool.soft };
        div().children((!is_hidden).then(|| {
            placed(below).child(
                h_flex()
                    .h_full()
                    .gap(px(7.0))
                    .text_size(px(12.0))
                    .text_color(tones.cool.faint)
                    .children(agent.map(|agent| agents::light(agent.state, cx)))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.6))
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink)
                            .child(name),
                    )
                    .children(agent.map(|agent| div().min_w_0().truncate().child(agents::words(agent)))),
            )
        }))
    }

    /// The empty slot: where a session could be, and none is yet. The light of who points at it falls in.
    fn render_new(
        &self,
        slots: Slots,
        row: usize,
        is_picked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let tones = *cx.tones();
        let lit = fade("new", is_picked, motion::SHINE, window, cx);
        let glides = motion::STEP.with_travel(!self.above.rolls);
        let to = slots.at(row, 0) - point(0.0, self.above.rolled);
        let row = Bounds::new(point(px(0.0), px(to.y)), size(px(LEFT + slots.size().width), px(slots.step)));
        let row = glide("new-row", row, None, glides, window, cx);
        let gap = f32::from(GAP) * slots.scale;
        let slot = Bounds::new(
            point(px(LEFT + gap), px(0.0)),
            size(px(slots.size().width - 2.0 * gap), px(slots.size().height - gap)),
        );
        let hollow = BoxShadow::new(px(0.0), px(1.0), tones.shadow).blur_radius(px(2.5)).inset();
        let ink = if is_picked { tones.ink.text } else { tones.cool.soft };
        let corner = px(7.0);
        div().child(
            placed(row)
                .id("new-session")
                .text_color(tones.cool.faint)
                .child(
                    v_flex()
                        .absolute()
                        .left(px(NAME))
                        .w(px(150.0))
                        .top_0()
                        .bottom(px(NAMES))
                        .justify_center()
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink)
                                .child("New session"),
                        )
                        .child("At home or in a folder"),
                )
                .child(
                    placed(slot)
                        .rounded(corner)
                        .bg(tones.well)
                        .shadow(vec![hollow, light::edge(tones.line), glow(tones.shine.opacity(0.16 * lit), 22.0, 6.0)])
                        .child(div().absolute().inset_0().rounded(corner).bg(tones.lit.paint()).opacity(0.75 * lit))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(ink)
                                .child(Icon::new(IconName::Plus).size(px(22.0 + 4.0 * lit))),
                        ),
                )
                .when(self.above.is_open, |row| {
                    row.on_mouse_move(cx.listener(|this, _, _, cx| this.pick(Pick::New, cx))).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.above.picked = Pick::New;
                            this.go_to_picked(window, cx);
                        },
                    ))
                }),
        )
    }
}

fn clipped(content: Div, to: Bounds<Pixels>) -> Div {
    placed(to).overflow_hidden().child(content.left(-to.origin.x).top(-to.origin.y))
}

/// A session's name before its row, with how many tabs it has when not all are in view.
fn render_session(
    session: &Session,
    tabs: usize,
    is_scrolled: bool,
    top: Pixels,
    slots: Slots,
    is_mine: bool,
    cx: &App,
) -> Div {
    let tones = cx.tones();
    let room = Bounds::new(point(px(NAME), top), size(px(LEFT - NAME - 14.0), px(slots.step - NAMES)));
    let ink = if is_mine { tones.ink.text } else { tones.cool.text };
    placed(room).child(
        v_flex()
            .h_full()
            .justify_center()
            .text_color(tones.cool.soft)
            .child(
                div()
                    .truncate()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(session.name.clone()),
            )
            .children(session.branch.clone().map(|branch| div().truncate().child(branch)))
            .children(is_scrolled.then(|| format!("{tabs} tabs"))),
    )
}

/// A pane's header at a scale, where it has one.
fn render_header(pane: &Pane, tab: &Tab, scale: f32, lit: f32, cx: &App) -> Option<Div> {
    let is_alone = matches!(tab.layout, casterm_proto::Layout::Pane(_));
    if is_alone && pane.agent.is_none() {
        return None;
    }
    let tones = cx.tones();
    let name = pane.agent.as_ref().map_or_else(|| pane.title.clone().into(), agents::name);
    let light = pane.agent.as_ref().and_then(|agent| agents::lamp(agent.state, cx));
    let icon = pane.agent.is_none().then(|| Icon::new(panes::icon(&pane.content)).size(px(12.0) * scale));
    Some(
        h_flex()
            .flex_none()
            .h(HEADER * scale)
            .pl(px(15.0) * scale)
            .gap(px(9.0) * scale)
            .text_size(px(13.0) * scale)
            .line_height(px(18.0) * scale)
            .text_color(tones.cool.faint.blend(tones.ink.faint.opacity(lit)))
            .children(light.map(|lamp| div().flex_none().size(px(8.0) * scale).rounded_full().bg(lamp.light)))
            .children(icon)
            .child(div().flex_none().text_color(tones.cool.text.blend(tones.ink.text.opacity(lit))).child(name))
            .children(pane.agent.as_ref().map(|agent| div().truncate().child(agents::words(agent)))),
    )
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::{LEFT, LOWEST, Slots, TOP};

    /// The slots of a window without a sidebar.
    fn slots(sessions: usize) -> Slots {
        let window = size(px(1440.0), px(860.0));
        Slots::of(window, Bounds::from_corners(point(px(0.0), px(54.0)), window.into()), sessions)
    }

    #[test]
    fn everything_fits_until_rows_would_be_too_low_and_is_scrolled_to_then() {
        let few = slots(4);
        assert_eq!((few.tall(), few.wide(1)), (0.0, 0.0));
        assert!(few.at(4, 0).y + few.step <= 860.0);

        let slots = slots(12);
        assert_eq!(slots.step, LOWEST);
        assert_eq!(slots.rolled_to(0, 0.0), 0.0);
        // The last row, for a new session, ends where the window does.
        let rolled = slots.rolled_to(12, 0.0);
        assert_eq!(rolled, slots.tall());
        assert!((slots.at(12, 0).y - rolled + slots.step - (860.0 - 6.0)).abs() < 0.01);
        assert_eq!(slots.row_at(TOP + 1.0, rolled), Some((rolled / LOWEST) as usize));
    }

    #[test]
    fn a_tab_out_of_view_comes_into_it() {
        let slots = slots(4);
        let aside = slots.aside_to(9, 10, 0.0);
        assert!(aside <= slots.wide(10));
        let left = slots.at(0, 9).x - aside;
        assert!(left >= LEFT && left + slots.size().width <= 1440.0);
        assert_eq!(slots.aside_to(0, 10, aside), 0.0);
    }
}
