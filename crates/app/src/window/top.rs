//! The top: the session's name, its tabs in this window, the room of the island, and what helps to find the way.
//!
//! The name is beside the button of the sessions and the tabs are over the panes, so that nobody takes it for one of them.
//! Tabs keep their size. Those that do not fit are scrolled to, so they end where the island's room begins.

use std::ops::Range;
use std::rc::Rc;

use casterm_proto::{Request, State, Tab, TabId, paths};
use gpui_kit::assets::IconName;
use gpui_kit::base::motion::spring;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::commands::{Cast, NewTerminal, SeeAll, SplitRight, ToggleFiles, ToggleSessions};
use super::hub::{Hub, request, state};
use super::light::{glow, placed};
use super::motion::{self, fade};
use super::sidebar::{Bar, sign};
use super::theme::ActiveTones;
use super::tiles::DraggedPane;
use super::windows;
use super::workspace::{Workspace, rename_tab};
use crate::ui::{DragLabel, command_button, icon_button, width_of};

pub const HEIGHT: Pixels = px(54.0);
/// Between two things in the top, and a button in it.
const SPACE: f32 = 4.0;
const BUTTON: f32 = 30.0;
/// How many buttons there are at the right end where there is room for all, and where there is not.
const BUTTONS: usize = 4;
const FEW_BUTTONS: usize = 2;
/// Where the window's own buttons are, and where what comes after them begins.
pub const WINDOWS_BUTTONS: Point<Pixels> = point(px(17.0), px(21.0));
const AFTER_WINDOWS_BUTTONS: f32 = 87.0;

/// A tab is its name with some space before it, and behind it room for the ×, which is there while it is pointed at.
const TAB: Pixels = px(28.0);
const BEFORE_NAME: f32 = 10.0;
const AFTER_NAME: f32 = 23.0;
const LONGEST_NAME: f32 = 168.0;
const BETWEEN_TABS: f32 = 1.0;
/// What a session's name has around it and behind it, what is left of a long one at least, and how far from the tabs it
/// ends.
const AROUND_SESSION: f32 = 34.0;
const LEAST_SESSION: f32 = 90.0;
const BEFORE_TABS: f32 = 24.0;
/// Where tabs go on beyond the end of the strip they fade, and the open one keeps away from there.
const FADES: f32 = 34.0;
const CLEAR_OF_ENDS: f32 = 44.0;

/// The tabs that are in view.
#[derive(Default)]
pub struct Strip {
    scroll: ScrollHandle,
    /// The open tab, how many there are and how wide the strip is, for which the open one was last brought into view.
    shown: Option<(TabId, usize, f32)>,
    /// Where the strip scrolls to, until it is there.
    goal: Option<f32>,
    /// Where it is in the window, and how wide.
    left: f32,
    width: f32,
    /// The tab the user drags among the others, and how far from its left end the pointer has it.
    held: Option<HeldTab>,
    grip: f32,
}

struct HeldTab {
    id: TabId,
    /// Its left end among all tabs.
    x: f32,
}

#[derive(Clone)]
pub struct DraggedTab {
    pub id: TabId,
    title: SharedString,
}

/// The places of what is in the top, from its left end.
#[derive(Debug, PartialEq)]
struct Parts {
    /// How wide the session's name is.
    session: f32,
    /// Where the tabs are, and how wide the part of them is that shows.
    tabs: f32,
    shown: f32,
    plus: f32,
    room: (f32, f32),
    buttons: usize,
}

impl Parts {
    /// Takes the window's width, where the session's name begins, how wide that and all tabs are, where the panes begin
    /// beside a sidebar at the left, and whether one is there.
    fn of(width: f32, start: f32, session: f32, tabs: f32, panes: f32, is_beside: bool) -> Self {
        let is_narrow = width < if is_beside { 800.0 + panes } else { 860.0 };
        let buttons = if is_narrow { FEW_BUTTONS } else { BUTTONS };
        let end = width - 14.0 - buttons as f32 * (BUTTON + SPACE);
        let least = (0.35 * width).clamp(150.0, 500.0);
        // The first tab's name begins with what is in the panes. The tabs begin there without a sidebar too, so calling
        // it moves nothing.
        let over_panes = panes + 15.0;
        let shortest = (over_panes - BEFORE_TABS - start).max(LEAST_SESSION);
        let session = if is_beside || is_narrow { session.min(shortest) } else { session };
        let after = start + session + BEFORE_TABS;
        let tabs_at = if is_narrow && !is_beside { after } else { after.max(over_panes) };
        let shown = tabs.min(end - least - BUTTON - 2.0 * SPACE - tabs_at).max(60.0);
        let plus = tabs_at + shown + SPACE;
        let room = plus + BUTTON + SPACE;
        Self { session, tabs: tabs_at, shown, plus, room: (room, end - room), buttons }
    }
}

/// A tab's name, which is its active pane's unless the user gave it one.
pub fn title(tab: &Tab, state: &State) -> String {
    tab.name.clone().unwrap_or_else(|| state.panes[&tab.active_pane].title.clone())
}

/// A tab as it is drawn.
struct Drawn {
    id: TabId,
    title: SharedString,
    width: f32,
    is_open: bool,
}

impl Workspace {
    pub fn render_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = state(cx);
        let here = self.here(&state, cx);
        let open = here.map(|(_, tab)| tab.id);
        let name = here.map(|(session, _)| SharedString::from(session.name.clone())).unwrap_or_default();
        let folder = here.map(|(session, _)| SharedString::from(paths::short(&session.root))).unwrap_or_default();
        let tabs = here.map(|(session, _)| self.tabs(session, cx)).unwrap_or_default();
        let tabs: Vec<Drawn> = tabs.into_iter().map(|tab| draw(tab, &state, open, window, cx)).collect();
        let all = tabs.iter().map(|tab| tab.width + BETWEEN_TABS).sum::<f32>();
        let session = f32::from(width_of(name.clone(), FontWeight::SEMIBOLD, window, cx)).ceil();
        let session = session.min(LONGEST_NAME) + AROUND_SESSION;
        let first = if window.is_fullscreen() { 14.0 } else { AFTER_WINDOWS_BUTTONS };
        let start = first + BUTTON + 2.0 * SPACE;
        let width = window.viewport_size().width;
        let (panes, is_beside) = (self.sidebars.bars.tabs_from(width), self.columns(window).left > px(0.0));
        let parts = Parts::of(width.into(), start, session, all, panes.into(), is_beside);
        self.room = parts.room;

        let ground = *cx.tones();
        let glide =
            |id: &'static str, x: f32, window: &mut Window, cx: &mut App| px(spring(id, x, motion::SHEET, window, cx));
        let session = h_flex()
            .id("session")
            .absolute()
            .left(px(start))
            .w(px(parts.session))
            .h(TAB)
            .px_2()
            .gap(px(5.0))
            .rounded_lg()
            .hover(|it| it.bg(ground.hover))
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(Icon::new(IconName::ChevronDown).flex_none().size(px(12.0)))
            .tooltip(move |window, cx| Tooltip::new(folder.clone()).build(window, cx))
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(SeeAll), cx);
                cx.stop_propagation();
            });
        let strip = glide("strip", parts.tabs, window, cx);
        let strip = self.render_strip(tabs, strip, parts.shown, window, cx);
        let plus = glide("plus", parts.plus, window, cx);
        let buttons = [
            command_button("split", IconName::Columns2, "Split right", SplitRight),
            command_button("cast", IconName::Blocks, "Open a tool", Cast),
            command_button("above", IconName::LayoutGrid, "See every session", SeeAll).selected(self.above.is_open),
            // Who points at it has their hands off the keyboard, which stays where it is.
            command_button("files", IconName::Folder, "Files", ToggleFiles)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_bar(Bar::Files, window, cx))),
        ];
        let hidden = buttons.len() - parts.buttons;
        // What the user opens in the island lies over the tabs.
        let covered = fade("covered", self.island.read(cx).is_open() || self.above.is_open, motion::QUICK, window, cx);
        let is_above = fade("is-above", self.above.is_open, motion::QUICK, window, cx);
        h_flex()
            .id("top")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(HEIGHT)
            .text_color(ground.cool.soft)
            .window_control_area(WindowControlArea::Drag)
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            // What is dropped here gets a tab of its own.
            .on_drop(|dragged: &DraggedPane, _, cx| request(Request::PaneToTab { pane: dragged.id }, cx))
            .on_drag_move(cx.listener(Self::drag_tab))
            .on_drop(cx.listener(Self::drop_tab))
            // What is not seen is not there, or it would be in the way of who takes the window by its top.
            .when(is_above < 1.0, |top| {
                let sign = sign(self.sidebars.bars.edge(Bar::Sessions));
                let sidebar = command_button("sidebar", sign, "Sessions and agents", ToggleSessions);
                let sidebar = div().absolute().left(px(first)).child(sidebar.size(px(BUTTON)));
                top.child(sidebar.opacity(1.0 - is_above)).child(session.opacity(1.0 - is_above))
            })
            .when(covered < 1.0, |top| {
                let new = command_button("new-tab", IconName::Plus, "New terminal", NewTerminal).size(px(BUTTON));
                top.child(strip.opacity(1.0 - covered))
                    .child(div().absolute().left(plus).opacity(1.0 - covered).child(new))
            })
            .child(
                h_flex()
                    .absolute()
                    .right(px(14.0))
                    .gap(px(SPACE))
                    .children(buttons.into_iter().skip(hidden).map(|button| button.size(px(BUTTON)))),
            )
    }

    fn render_strip(
        &mut self,
        tabs: Vec<Drawn>,
        x: Pixels,
        shown: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        (self.strip.left, self.strip.width) = (x.into(), shown);
        let held = self.strip.held.as_ref().map(|held| (held.id, held.x));
        let mut order: Vec<&Drawn> = tabs.iter().collect();
        if let Some((id, x)) = held
            && let Some(at) = order.iter().position(|tab| tab.id == id)
        {
            let tab = order.remove(at);
            order.insert(place_among(&order, x), tab);
        }
        let mut places = Vec::new();
        let mut end = 0.0;
        for tab in order {
            places.push((tab, end));
            end += tab.width + BETWEEN_TABS;
        }
        self.keep_open_in_view(&places, shown, window, cx);
        let offset = -f32::from(self.strip.scroll.offset().x);
        // Where tabs show altogether; from there to the ends they fade if there are more.
        let fades = |has_more: bool| if has_more { FADES } else { 0.0 };
        let clear =
            px(self.strip.left + fades(offset > 2.0))..px(self.strip.left + shown - fades(offset < end - shown - 2.0));
        // The one that is held is over the others.
        places.sort_by_key(|(tab, _)| held.is_some_and(|(id, _)| tab.id == id));
        let tabs: Vec<_> =
            places.into_iter().map(|(tab, x)| self.render_tab(tab, x, clear.clone(), window, cx)).collect();
        div().absolute().left(x).top_0().w(px(shown)).h_full().child(
            div()
                .id("tabs")
                .size_full()
                .overflow_x_scroll()
                .track_scroll(&self.strip.scroll)
                .on_scroll(cx.listener(|this, _, _, cx| {
                    this.strip.goal = None;
                    cx.notify();
                }))
                .child(div().relative().flex_none().w(px(end)).h_full().children(tabs)),
        )
    }

    /// Scrolls to the open tab when it is another one, or when there is more or less to see. Whoever scrolls elsewhere
    /// stays there otherwise.
    fn keep_open_in_view(&mut self, places: &[(&Drawn, f32)], shown: f32, window: &mut Window, cx: &mut Context<Self>) {
        let open = places.iter().find(|(tab, _)| tab.is_open);
        let offset = -f32::from(self.strip.scroll.offset().x);
        let end = places.last().map_or(0.0, |(tab, x)| x + tab.width);
        if let Some((tab, x)) = open
            && self.strip.held.is_none()
            && self.strip.shown.replace((tab.id, places.len(), shown)) != Some((tab.id, places.len(), shown))
        {
            let (from, to) = (x - CLEAR_OF_ENDS, x + tab.width + CLEAR_OF_ENDS);
            let goal = if from < offset { from } else { offset.max(to - shown) };
            self.strip.goal = Some(goal.clamp(0.0, (end - shown).max(0.0)));
        }
        let scrolls = motion::TAB.with_travel(self.strip.goal.is_some());
        let at = spring("scroll", self.strip.goal.unwrap_or(offset), scrolls, window, cx);
        if self.strip.goal.is_some() {
            self.strip.scroll.set_offset(point(px(-at), px(0.0)));
            self.strip.goal.take_if(|goal| *goal == at);
        }
    }

    fn render_tab(
        &self,
        tab: &Drawn,
        x: f32,
        clear: Range<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Drawn { id, title, width, is_open } = tab;
        let (id, is_open) = (*id, *is_open);
        let held = self.strip.held.as_ref().filter(|held| held.id == id);
        let glides = motion::TAB.with_travel(held.is_none());
        let x = spring(ElementId::from(("tab", id)), held.map_or(x, |held| held.x), glides, window, cx);
        let tones = *cx.tones();
        let (this, dragging, group) = (cx.entity(), cx.entity(), SharedString::from(format!("tab-{id}")));
        let close = icon_button("close", IconName::X, "Close tab").size(px(18.0)).on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                this.close(Request::CloseTab { tab: id }, cx);
            },
        ));
        h_flex()
            .id(("tab", id))
            .group(group.clone())
            .absolute()
            .left(px(x))
            .top((HEIGHT - TAB) / 2.0)
            .h(TAB)
            .w(px(*width))
            .pl(px(BEFORE_NAME))
            .rounded_lg()
            .when(is_open, |it| it.text_color(tones.ink.text).font_weight(FontWeight::MEDIUM))
            .when(held.is_none(), |it| {
                let ink = if is_open { tones.ink.text } else { tones.cool.text };
                it.hover(|it| it.bg(tones.hover).text_color(ink))
            })
            .when(held.is_some(), |it| it.bg(tones.raised).shadow(vec![glow(tones.shadow, 12.0, 0.0)]))
            // The light the open one lies in.
            .when(is_open && tones.dark, |it| {
                let under = vec![glow(tones.shine.opacity(0.16), 9.0, 2.0)];
                let middle = Bounds::new(point(px(BEFORE_NAME + 6.0), px(13.0)), size(px(width - 45.0), px(2.0)));
                it.child(placed(middle).rounded_full().shadow(under))
            })
            .child(fading(title.clone(), clear).flex_none().w(px(width - BEFORE_NAME - AFTER_NAME)).h_full())
            .when(held.is_none(), |it| {
                it.child(div().absolute().right(px(4.0)).invisible().group_hover(group, |it| it.visible()).child(close))
            })
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| this.close(Request::CloseTab { tab: id }, cx)),
            )
            .on_click(move |event, _, cx| {
                if let Some(tab) = state(cx).tab(id) {
                    windows::go_to(tab.active_pane, cx);
                }
                if event.click_count() == 2 {
                    rename_tab(id, cx);
                }
                cx.stop_propagation();
            })
            .on_drag(DraggedTab { id, title: title.clone() }, move |dragged, grip, _, cx| {
                dragging.update(cx, |this, _| this.strip.grip = grip.x.into());
                let this = dragging.clone();
                // Among the others it is the tab itself that is dragged.
                cx.new(|_| DragLabel::new(dragged.title.clone()).shown_if(move |cx| this.read(cx).strip.held.is_none()))
            })
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                menu.item(PopupMenuItem::new("Rename").on_click(move |_, _, cx| rename_tab(id, cx))).separator().item(
                    PopupMenuItem::new("Close tab").on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.close(Request::CloseTab { tab: id }, cx));
                    }),
                )
            })
    }

    /// Has a dragged tab follow the pointer while that is among the tabs.
    fn drag_tab(&mut self, event: &DragMoveEvent<DraggedTab>, _: &mut Window, cx: &mut Context<Self>) {
        const NEAR: f32 = 30.0;
        let (id, at) = (event.drag(cx).id, event.event.position);
        let (x, strip) = (f32::from(at.x) - self.strip.left, &mut self.strip);
        let is_among = at.y < HEIGHT + px(NEAR) && (-NEAR..strip.width + NEAR).contains(&x);
        if !is_among {
            if strip.held.take().is_some() {
                cx.notify();
            }
            return;
        }
        // At an end there may be more to go to.
        let offset = strip.scroll.offset();
        let by = if x < NEAR {
            NEAR / 2.0
        } else if x > strip.width - NEAR {
            -NEAR / 2.0
        } else {
            0.0
        };
        let least = -f32::from(strip.scroll.max_offset().x);
        strip.scroll.set_offset(point(px((f32::from(offset.x) + by).clamp(least, 0.0)), px(0.0)));
        strip.held = Some(HeldTab { id, x: x - f32::from(strip.scroll.offset().x) - strip.grip });
        cx.notify();
    }

    fn drop_tab(&mut self, dragged: &DraggedTab, window: &mut Window, cx: &mut Context<Self>) {
        let (state, tab) = (state(cx), dragged.id);
        let Some(held) = self.strip.held.take() else { return };
        cx.notify();
        let Some((session, _)) = self.here(&state, cx).filter(|(session, _)| session.tab(tab).is_some()) else {
            return;
        };
        let others: Vec<Drawn> = self
            .tabs(session, cx)
            .into_iter()
            .filter(|other| other.id != tab)
            .map(|other| draw(other, &state, None, window, cx))
            .collect();
        let at = place_among(&others.iter().collect::<Vec<_>>(), held.x);
        // Its place is one in the session, some of whose tabs may be in other windows.
        let in_session = |of: &Drawn| session.tabs.iter().filter(|it| it.id != tab).position(|it| it.id == of.id);
        let after = at.checked_sub(1).and_then(|before| in_session(&others[before])).map(|before| before + 1);
        let index = after.or_else(|| in_session(others.get(at)?)).unwrap_or(0);
        // Shown at once; the daemon's state says the same a moment later.
        Hub::of(cx).update(cx, |hub, cx| {
            let _ = Rc::make_mut(&mut hub.state).move_tab(tab, index, None);
            cx.notify();
        });
        request(Request::MoveTab { tab, index, session: None }, cx);
    }
}

fn draw(tab: &Tab, state: &State, open: Option<TabId>, window: &Window, cx: &App) -> Drawn {
    // Measured as the open one is written, so that none changes its size when it opens.
    let width = |words: &str| f32::from(width_of(words.to_owned().into(), FontWeight::MEDIUM, window, cx));
    let mut title = title(tab, state);
    let mut name = width(&title);
    while name > LONGEST_NAME {
        // About as many letters as there are too many.
        let letters = title.trim_end_matches('…').chars().count();
        let most = ((letters as f32 * LONGEST_NAME / name) as usize).min(letters - 1);
        title = title.chars().take(most).chain(['…']).collect();
        name = width(&title);
    }
    let title = SharedString::from(title);
    Drawn { id: tab.id, title, width: name.ceil() + BEFORE_NAME + AFTER_NAME, is_open: Some(tab.id) == open }
}

/// Words that fade towards the ends of the strip, before and behind where they are `clear`.
fn fading(words: SharedString, clear: Range<Pixels>) -> Canvas<()> {
    const STEPS: usize = 12;
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
        let style = window.text_style();
        let (size, height) = (style.font_size.to_pixels(window.rem_size()), window.line_height());
        let mut paint = |part: Range<Pixels>, share: f32| {
            let shown = Bounds::from_corners(point(part.start, bounds.top()), point(part.end, bounds.bottom()));
            if !shown.intersects(&bounds) {
                return;
            }
            let run = TextRun { color: style.color.opacity(share), ..style.to_run(words.len()) };
            let line = window.text_system().shape_line(words.clone(), size, &[run], None);
            let origin = point(bounds.left(), bounds.center().y - height / 2.0);
            window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
                let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
            });
        };
        paint(clear.clone(), 1.0);
        let step = px(FADES / STEPS as f32);
        for at in 0..STEPS {
            let share = 1.0 - (at as f32 + 0.5) / STEPS as f32;
            let away = step * at as f32;
            paint(clear.start - away - step..clear.start - away, share);
            paint(clear.end + away..clear.end + away + step, share);
        }
    };
    canvas(|_, _, _| (), paint)
}

/// Where a tab goes among the others when its left end is at `x`: behind those whose middle it has passed.
fn place_among(others: &[&Drawn], x: f32) -> usize {
    let mut end = 0.0;
    let passed = others.iter().take_while(|tab| {
        let middle = end + tab.width / 2.0;
        end += tab.width + BETWEEN_TABS;
        x > middle
    });
    passed.count()
}

#[cfg(test)]
mod tests {
    use super::{
        AFTER_WINDOWS_BUTTONS, AROUND_SESSION, BEFORE_TABS, BUTTON, Drawn, LONGEST_NAME, Parts, SPACE, place_among,
    };

    const START: f32 = AFTER_WINDOWS_BUTTONS + BUTTON + 2.0 * SPACE;
    const LONGEST: f32 = LONGEST_NAME + AROUND_SESSION;

    #[test]
    fn tabs_never_reach_the_island() {
        for width in [640.0, 860.0, 1060.0, 1440.0, 2560.0] {
            // As wide as sidebars are, and as they may be there beside the panes.
            for (panes, is_beside) in
                [(264.0, false), (264.0, true), (120.0, true), (560.0_f32.min(width - 376.0), true)]
            {
                for (session, tabs) in [(50.0, 0.0), (80.0, 90.0), (120.0, 300.0), (LONGEST, 90.0), (LONGEST, 5000.0)] {
                    let parts = Parts::of(width, START, session, tabs, panes, is_beside);
                    let (room, wide) = parts.room;
                    assert!(parts.tabs + parts.shown < parts.plus && parts.plus < room, "{width} {parts:?}");
                    assert!(wide >= 150.0, "there is no room in {width}: {parts:?}");
                    assert!(room + wide < width - 34.0 * parts.buttons as f32, "{width} {parts:?}");
                }
            }
        }
    }

    #[test]
    fn the_sessions_name_keeps_away_from_the_tabs() {
        for width in [640.0, 860.0, 1060.0, 1440.0] {
            for (session, is_beside) in [(50.0, false), (50.0, true), (LONGEST, false), (LONGEST, true)] {
                let parts = Parts::of(width, START, session, 300.0, 264.0, is_beside);
                assert!(START + parts.session + BEFORE_TABS <= parts.tabs, "{width} {parts:?}");
            }
        }
        let tabs = |is_beside| Parts::of(1440.0, START, 80.0, 300.0, 264.0, is_beside).tabs;
        assert_eq!(tabs(false), tabs(true), "the sidebar moves the tabs");
    }

    #[test]
    fn a_dragged_tab_goes_behind_those_it_has_passed() {
        let tab = |id| Drawn { id, title: "".into(), width: 99.0, is_open: false };
        let others = [tab(1), tab(2), tab(3)];
        let place = |x| place_among(&others.iter().collect::<Vec<_>>(), x);
        assert_eq!([-20.0, 40.0, 60.0, 160.0, 900.0].map(place), [0, 0, 1, 2, 3]);
    }
}
