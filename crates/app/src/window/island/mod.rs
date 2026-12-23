//! The island: the one place for whatever is not a pane. It tells what agents do, asks, and is where the user answers.
//! It is one thing that changes its shape, so nobody has to look for it, and it never takes the keyboard on its own.

mod faces;
mod find;
mod note;
mod pairing;
mod question;
mod tools;

use std::time::{Duration, Instant};

use casterm_proto::{AgentState, PaneId, State};
use gpui_kit::base::ElementExt as _;
use gpui_kit::base::motion::{Spring, spring};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub use self::faces::agents_of;
use self::faces::{render_above, render_lost};
use self::find::Find;
pub use self::find::Mode;
pub use self::note::Note;
pub use self::pairing::Pairing;
use self::question::Question;
pub use self::question::ask_which;
use super::hub::{Hub, state};
use super::light::{self, Shines, placed};
use super::motion::{self, fade, rise};
use super::sidebar;
use super::theme::ActiveTones;
use super::top;

pub struct Island {
    focus: FocusHandle,
    /// Where the keyboard was before the user opened something.
    before: Option<FocusHandle>,
    around: Around,
    /// What the user opened in it, which lies over the tabs and has the keyboard.
    opened: Option<Opened>,
    notes: Vec<Note>,
    /// The agent that came to another state last, and when.
    news: Option<(PaneId, Instant)>,
    /// How large what it shows is, and where it is by now.
    size: Size<Pixels>,
    place: Bounds<Pixels>,
    pointing: Pointing,
}

/// What the island has to know of the window around it.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Around {
    /// Where its room begins in the top, and how wide that is.
    pub room: (f32, f32),
    /// Whether the sidebar is there, in which agents say and ask what they have to.
    pub is_beside: bool,
    /// How many sessions there are while the user sees them from above.
    pub sessions: Option<usize>,
    /// The pane the user is in, which needs nobody to speak for it.
    pub pane: Option<PaneId>,
}

enum Opened {
    Find(Entity<Find>),
    /// The tools, and which of them is chosen.
    Tools(usize),
    Question(Question),
    Pairing(Pairing),
}

/// Whether the pointer is at the island, and whether it is on its way there.
#[derive(Default)]
struct Pointing {
    is_there: bool,
    wants: bool,
    last: Option<Point<Pixels>>,
    _changing: Option<Task<()>>,
}

/// What the island shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Face {
    /// What the user opened.
    Opened,
    /// The daemon is away, and with it every program.
    Lost,
    /// Every session is in view.
    Above,
    /// Something that happened.
    Note,
    /// A question in full, and what remains of it: one line.
    Ask(PaneId),
    Asking(PaneId),
    /// An agent that is done, or failed.
    News(PaneId),
    /// Every agent.
    List,
    Rest,
}

/// What decides what the island shows.
#[derive(Clone, Copy, Default)]
struct Reasons {
    is_open: bool,
    is_lost: bool,
    is_above: bool,
    has_note: bool,
    is_pointed_at: bool,
    /// Whether the sidebar is there. What that tells, the island leaves out, so that nothing is said twice.
    is_beside: bool,
    /// The agent that has asked for longest.
    asking: Option<PaneId>,
    /// The agent that came to a state just now.
    news: Option<(PaneId, AgentState)>,
}

impl Reasons {
    /// The first of these that applies.
    fn face(self) -> Face {
        let news = self.news.filter(|_| !self.is_beside);
        match (self.asking, news) {
            _ if self.is_open => Face::Opened,
            _ if self.is_lost => Face::Lost,
            _ if self.is_above => Face::Above,
            _ if self.has_note => Face::Note,
            (Some(asking), news) if self.is_pointed_at || news.is_some_and(|(pane, _)| pane == asking) => {
                Face::Ask(asking)
            }
            (_, Some((pane, AgentState::Done | AgentState::Failed))) => Face::News(pane),
            (Some(asking), _) if !self.is_beside => Face::Asking(asking),
            _ if self.is_pointed_at && !self.is_beside => Face::List,
            _ => Face::Rest,
        }
    }
}

/// How long a question is open, and news are there.
const TELLS_FOR: Duration = Duration::from_millis(4200);
const OPENS_AFTER: Duration = Duration::from_millis(140);
const CLOSES_AFTER: Duration = Duration::from_millis(220);

/// Between the island and the tabs, and between it and the buttons.
const BEFORE: f32 = 20.0;
const AFTER: f32 = 12.0;
const TOP: f32 = 10.0;
/// Where a card opens when its room is too narrow for it: below the top, over the whole width.
const BELOW_TOP: f32 = 50.0;
const FROM_SIDES: f32 = 14.0;
/// In a room narrower than this the question comes before the name of who asks, and in one still narrower the island
/// says only what is asked.
const NARROW: f32 = 460.0;
const TIGHT: f32 = 330.0;

impl EventEmitter<DismissEvent> for Island {}

impl Island {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            before: None,
            around: Around::default(),
            opened: None,
            notes: Vec::new(),
            news: None,
            size: size(px(250.0), px(34.0)),
            place: Bounds::default(),
            pointing: Pointing::default(),
        }
    }

    pub fn stand(&mut self, around: Around) {
        self.around = around;
    }

    /// Whether it has the keyboard, for something the user opened.
    pub fn is_open(&self) -> bool {
        self.opened.is_some()
    }

    /// Tells that an agent asks, is done or failed.
    pub fn tell_of(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        self.news = Some((pane, Instant::now()));
        self.look_again_after(TELLS_FOR, cx);
        cx.notify();
    }

    fn look_again_after(&self, time: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn remember_focus(&mut self, window: &Window, cx: &App) {
        if self.opened.is_none() {
            self.before = window.focused(cx);
        }
    }

    fn open(&mut self, opened: Opened, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_focus(window, cx);
        self.opened = Some(opened);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Closes what the user opened, and gives the keyboard back to where they were.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened.take().is_some() {
            if let Some(before) = self.before.take() {
                before.focus(window, cx);
            }
            cx.emit(DismissEvent);
            cx.notify();
        }
    }

    /// The agents that ask for the user elsewhere, the one that waits longest first.
    fn asking(&self, state: &State) -> Vec<PaneId> {
        let asks = |pane: &PaneId| state.panes[pane].agent_state() == Some(AgentState::Blocked);
        state.waiting().into_iter().filter(|pane| asks(pane) && Some(*pane) != self.around.pane).collect()
    }

    fn face(&self, state: &State, is_lost: bool) -> Face {
        let news = self.news.filter(|(_, at)| at.elapsed() < TELLS_FOR);
        let news = news.and_then(|(pane, _)| Some((pane, state.panes.get(&pane)?.agent_state()?)));
        let reasons = Reasons {
            is_open: self.opened.is_some(),
            is_lost,
            is_above: self.around.sessions.is_some(),
            has_note: !self.notes.is_empty(),
            is_pointed_at: self.pointing.is_there,
            is_beside: self.around.is_beside,
            asking: self.asking(state).first().copied(),
            news,
        };
        reasons.face()
    }

    /// Follows the pointer. While its card is open below the top, the island's room there still counts as the island, or
    /// it would leave the pointer that opened it, and close again.
    fn follow_pointer(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let has_moved = self.pointing.last.replace(at) != Some(at);
        let (room, wide) = self.around.room;
        let is_below = self.place.top() > px(TOP);
        let in_room = at.y < top::HEIGHT && (px(room)..px(room + wide)).contains(&at.x);
        let is_over = (self.place.contains(&at) || is_below && in_room) && !cx.has_active_drag();
        match (is_over, self.pointing.is_there) {
            (true, true) => (self.pointing.wants, self.pointing._changing) = (true, None),
            // One that rests where the island grows has not come to it.
            (true, false) if has_moved && !self.pointing.wants => {
                self.pointing.wants = true;
                self.point_after(true, OPENS_AFTER, cx);
            }
            (false, _) if self.pointing.wants => {
                self.pointing.wants = false;
                self.point_after(false, CLOSES_AFTER, cx);
            }
            _ => {}
        }
    }

    fn point_after(&mut self, is_there: bool, time: Duration, cx: &mut Context<Self>) {
        self.pointing._changing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| {
                this.pointing.is_there = is_there;
                this.retire_notes(cx);
                cx.notify();
            });
        }));
    }
}

/// Where the island is, and how large.
struct Shape {
    center: f32,
    top: f32,
    size: Size<Pixels>,
    corner: f32,
}

impl Island {
    fn is_tight(&self) -> bool {
        self.around.room.1 < TIGHT
    }

    /// How wide a line may be.
    fn line_width(&self) -> Pixels {
        px(self.around.room.1 - BEFORE - AFTER)
    }

    /// How wide a card may be.
    fn card_width(&self, most: f32, window: &Window) -> Pixels {
        let below_top = window.viewport_size().width - px(2.0 * FROM_SIDES);
        px(most).min(if self.is_tight() { below_top } else { self.line_width() })
    }

    fn shape(&self, face: Face, window: &Window) -> Shape {
        let width = f32::from(window.viewport_size().width);
        let is_card = matches!(face, Face::Ask(_) | Face::List) || face == Face::Note && self.pointing.is_there;
        let is_below = self.is_tight() && is_card;
        // Over the middle of the panes, if the tabs leave room for it there. What the user opened lies over the tabs.
        let middle = (width + if self.around.is_beside { f32::from(sidebar::WIDTH) } else { 0.0 }) / 2.0;
        let half = f32::from(self.size.width) / 2.0;
        let (room, wide) = self.around.room;
        let is_over = matches!(face, Face::Opened | Face::Above);
        let (low, high) = if is_below || is_over {
            (FROM_SIDES + half, width - FROM_SIDES - half)
        } else {
            (room + BEFORE + half, room + wide - AFTER - half)
        };
        Shape {
            center: middle.min(high).max(low),
            top: if is_below { BELOW_TOP } else { TOP },
            size: self.size,
            corner: if is_card || face == Face::Opened { 21.0 } else { 17.0 },
        }
    }

    /// Whose light it burns in. While the user looks for something, it does not draw them to who waits.
    fn burns(&self, face: Face, state: &State) -> Option<AgentState> {
        match face {
            Face::Opened => None,
            Face::News(pane) => state.panes[&pane].agent_state(),
            _ => state
                .panes
                .values()
                .any(|pane| pane.agent_state() == Some(AgentState::Blocked))
                .then_some(AgentState::Blocked),
        }
    }
}

impl Focusable for Island {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Island {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = state(cx);
        let face = self.face(&state, Hub::of(cx).read(cx).is_lost());
        let shape = self.shape(face, window);
        let burns = self.burns(face, &state);
        let is_open = face == Face::Opened;
        // What a key opens is there sooner than what comes on its own.
        let policy = if is_open { motion::QUICK } else { motion::MORPH };
        let mut to = |id: &'static str, value: f32, policy: Spring| spring(id, value, policy, window, cx);
        let (center, top) = (to("center", shape.center, policy), to("top", shape.top, policy));
        let (width, height) = (
            to("width", shape.size.width.into(), policy).max(0.0),
            to("height", shape.size.height.into(), policy).max(0.0),
        );
        let corner = px(to("corner", shape.corner, policy).min(height / 2.0));
        let shares = [AgentState::Blocked, AgentState::Done, AgentState::Failed]
            .map(|state| (state, fade(("burns", state as usize), burns == Some(state), motion::LAMP, window, cx)));
        let shines = Shines(shares.to_vec());
        let spread = fade("spread", is_open, policy, window, cx);

        let lamp = rise("lamp", motion::DAWN, window, cx);

        let content = self.render_face(face, &state, window, cx);
        let this = cx.weak_entity();
        let content = div()
            .flex_none()
            .child(content)
            .on_prepaint(move |bounds, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.size != bounds.size {
                        this.size = bounds.size;
                        cx.notify();
                    }
                });
            })
            .with_animation(
                ElementId::Name(format!("{face:?}").into()),
                Animation::new(motion::APPEARS).with_easing(ease_out_quint()),
                // What a key opened is there at once.
                move |content, share| content.opacity(if is_open { 1.0 } else { share }),
            );
        let tones = *cx.tones();
        let is_card = shape.corner > 17.0;
        let bounds = Bounds::new(point(px(center - width / 2.0), px(top)), size(px(width), px(height)));
        let island = placed(bounds)
            .id("island")
            .rounded(corner)
            .bg(tones.island.paint())
            .text_color(tones.ink.text)
            .shadow(light::around_island(&shines, is_card, cx))
            // While something is dragged the pointer goes through it.
            .when(!cx.has_active_drag(), |island| island.occlude())
            .child(
                div()
                    .size_full()
                    .rounded(corner)
                    .overflow_hidden()
                    .flex()
                    .justify_center()
                    .items_start()
                    .child(content),
            );
        self.place = bounds;
        let this = cx.weak_entity();
        let follows = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = this.update(cx, |this, cx| this.follow_pointer(event.position, cx));
                }
            });
        };
        div()
            .absolute()
            .inset_0()
            .child(light::from_island(center, spread, &shines, cx).opacity(lamp))
            .when(is_open, |all| {
                let away = div().id("away").absolute().inset_0().occlude();
                all.child(
                    away.on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close(window, cx))),
                )
            })
            .child(island)
            .child(canvas(|_, _, _| (), follows).absolute().size_0())
    }
}

impl Island {
    fn render_face(&mut self, face: Face, state: &State, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match face {
            Face::Opened => match &self.opened {
                Some(Opened::Find(find)) => find.clone().into_any_element(),
                Some(Opened::Tools(chosen)) => self.render_tools(*chosen, cx).into_any_element(),
                Some(Opened::Question(question)) => question.render(&self.focus, cx).into_any_element(),
                Some(Opened::Pairing(pairing)) => pairing.render(&self.focus, cx).into_any_element(),
                None => div().into_any_element(),
            },
            Face::Lost => render_lost(cx).into_any_element(),
            Face::Above => render_above(self.around.sessions.unwrap_or_default(), cx).into_any_element(),
            Face::Note => self.render_note(window, cx).into_any_element(),
            Face::Ask(pane) => self.render_ask(pane, state, window, cx).into_any_element(),
            Face::Asking(pane) => self.render_asking(pane, state, cx).into_any_element(),
            Face::News(pane) => self.render_news(pane, state, cx).into_any_element(),
            Face::List => self.render_list(state, window, cx).into_any_element(),
            Face::Rest => self.render_rest(state, cx).into_any_element(),
        }
    }
}

/// The island of a window, wherever in it something happens.
pub fn of(window: &Window, cx: &App) -> Option<Entity<Island>> {
    super::windows::island_of(window.window_handle(), cx)
}

#[cfg(test)]
mod tests {
    use casterm_proto::AgentState;

    use super::{Face, Reasons};

    #[test]
    fn a_question_opens_draws_back_and_opens_again_when_pointed_at() {
        let asks = Reasons { asking: Some(1), news: Some((1, AgentState::Blocked)), ..Reasons::default() };
        assert_eq!(asks.face(), Face::Ask(1));
        let later = Reasons { news: None, ..asks };
        assert_eq!(later.face(), Face::Asking(1));
        assert_eq!(Reasons { is_pointed_at: true, ..later }.face(), Face::Ask(1));
        // What another agent has to say comes between, and what the user opened before everything.
        assert_eq!(Reasons { news: Some((2, AgentState::Done)), ..asks }.face(), Face::News(2));
        assert_eq!(Reasons { is_open: true, has_note: true, ..asks }.face(), Face::Opened);
    }

    #[test]
    fn nothing_is_said_twice_while_the_sidebar_is_there() {
        let beside = Reasons { is_beside: true, asking: Some(1), ..Reasons::default() };
        assert_eq!(Reasons { news: Some((1, AgentState::Blocked)), ..beside }.face(), Face::Rest);
        assert_eq!(Reasons { news: Some((2, AgentState::Done)), ..beside }.face(), Face::Rest);
        assert_eq!(Reasons { is_pointed_at: true, ..beside }.face(), Face::Ask(1));
        assert_eq!(Reasons { is_pointed_at: true, asking: None, ..beside }.face(), Face::Rest);
        assert_eq!(Reasons { has_note: true, ..beside }.face(), Face::Note);
    }
}
