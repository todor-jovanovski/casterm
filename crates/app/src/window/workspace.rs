//! A window's root: it shows the window's tab and turns commands into requests.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use casterm_proto::request::{Kind, NewAgent as StartAgent, NewReview, Open, Step};
use casterm_proto::{
    AgentState, Ask, Event, Pane, PaneId, Request, Session, SessionId, Side, State, Tab, TabId, paths,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, WindowExt};

use gpui_kit::*;
use serde_json::Value;

use super::above::Above;
use super::agents;
use super::commands::*;
use super::config::{self, Config};
use super::hub::{self, Hub, HubEvent, ask_for_text, request, state};
use super::island::{Around, Island, Mode, Note};
use super::motion::{self, fade};
use super::sidebar::{self, Sidebar};
use super::text_scale::TextScale;
use super::theme::{self, ActiveTones};
use super::tiles::{Drawn, GAP, Resizing, space_in};
use super::top::{self, Strip};
use super::windows;
use crate::panes::browser::BrowserPane;
use crate::panes::editor::EditorPane;
use crate::panes::{Left, PaneView};

pub struct Workspace {
    pub window: AnyWindowHandle,
    /// The system's name for the window, as last set.
    title: String,
    views: HashMap<PaneId, PaneView>,
    /// Tell the daemon where the user is, as a pane gets the focus.
    focus_watches: HashMap<PaneId, Subscription>,
    pub island: Entity<Island>,
    pub sidebar: Sidebar,
    pub above: Above,
    pub drawn: Drawn,
    pub strip: Strip,
    /// Where the island's room begins in the top, and how wide it is.
    pub room: (f32, f32),
    pub resizing: Option<Resizing>,
    /// The pane that was picked up last, and where it would go now.
    pub held: Option<PaneId>,
    pub drop_side: Option<(PaneId, Side)>,
    /// The pane the window's focus last followed the tab's to.
    focused: Option<PaneId>,
    focus: FocusHandle,
    /// The tab it showed last in each session.
    been: HashMap<SessionId, TabId>,
    /// The question a key would answer, and since when that is the one.
    asked: Option<(PaneId, Ask, Instant)>,
    _subscriptions: [Subscription; 7],
}

/// How often the window is drawn for what says since when something is so.
const TIME_SHOWS_EVERY: Duration = Duration::from_secs(30);
/// A question that is in view for less than this has not been read.
const READ_AFTER: Duration = Duration::from_millis(500);
/// How far away the user still is when a tab's own panes begin to take the place of its picture.
const NEARLY_IN: f32 = 0.012;

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let mut is_there = true;
            while is_there {
                cx.background_executor().timer(TIME_SHOWS_EVERY).await;
                is_there = this.update(cx, |_, cx| cx.notify()).is_ok();
            }
        })
        .detach();
        let (focus, island) = (cx.focus_handle(), cx.new(Island::new));
        let subscriptions = [
            cx.observe(&Hub::of(cx), |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(&cx.global::<Config>().clone(), Some(window), cx);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    windows::entered(this.window, cx);
                }
            }),
            cx.observe_window_bounds(window, |_, _, cx| windows::keep_soon(cx)),
            cx.subscribe_in(&island, window, |this, _, _: &DismissEvent, window, cx| this.focus_pane(window, cx)),
            // Nobody types into the window itself.
            cx.on_focus(&focus, window, Self::focus_pane),
            cx.on_focus_lost(window, Self::focus_pane),
        ];
        Self {
            window: window.window_handle(),
            title: String::new(),
            views: HashMap::new(),
            focus_watches: HashMap::new(),
            island,
            sidebar: Sidebar::default(),
            above: Above::new(cx),
            drawn: Drawn::default(),
            strip: Strip::default(),
            room: (0.0, 0.0),
            resizing: None,
            held: None,
            drop_side: None,
            focused: None,
            focus,
            been: HashMap::new(),
            asked: None,
            _subscriptions: subscriptions,
        }
    }

    /// The session and the tab the window shows.
    pub fn here<'a>(&self, state: &'a State, cx: &App) -> Option<(&'a Session, &'a Tab)> {
        let tab = windows::tab_of(self.window, cx)?;
        state.sessions.iter().find_map(|session| Some((session, session.tab(tab)?)))
    }

    /// The sessions with tabs in this window.
    pub fn sessions<'a>(&self, state: &'a State, cx: &App) -> Vec<&'a Session> {
        state.sessions.iter().filter(|session| !self.tabs(session, cx).is_empty()).collect()
    }

    /// A session's tabs in this window.
    pub fn tabs<'a>(&self, session: &'a Session, cx: &App) -> Vec<&'a Tab> {
        let own = windows::tabs_of(self.window, cx);
        session.tabs.iter().filter(|tab| own.contains(&tab.id)).collect()
    }

    /// The panes in a session's tabs in this window.
    pub fn panes(&self, session: &Session, cx: &App) -> Vec<PaneId> {
        self.tabs(session, cx).into_iter().flat_map(|tab| tab.layout.panes()).collect()
    }

    /// The pane the user is in here.
    pub fn pane(&self, cx: &App) -> Option<PaneId> {
        self.here(&state(cx), cx).map(|(_, tab)| tab.active_pane)
    }

    /// Shows the user what there is to say or to ask.
    pub fn told(&mut self, event: &HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HubEvent::Told(note) => self.say(note.clone(), cx),
            HubEvent::Failed(error) => self.say(Note::failure(error.clone()), cx),
            HubEvent::Outdated => {
                let note = Note::new("Casterm is another version now. Every program keeps running.");
                self.say(
                    note.offering("Start the window again", |_, cx| windows::end(App::restart, cx)).that_stays(),
                    cx,
                );
            }
            HubEvent::Daemon(Event::Clipboard { text }) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            }
            HubEvent::Daemon(Event::Notification { pane, title, body, of_agent }) => {
                // In another app, the user sees only what the system shows.
                if !window.is_window_active() {
                    let (note, pane) = (Notification::new().title(title.clone()).message(body.clone()), *pane);
                    let go = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        if let Some(pane) = pane {
                            windows::go_to(pane, cx);
                        }
                    };
                    window.push_notification(note.system().on_click(go), cx);
                }
                match pane.filter(|_| *of_agent) {
                    Some(pane) => self.island.update(cx, |island, cx| island.tell_of(pane, cx)),
                    None => self.say(told(*pane, title, body), cx),
                }
            }
            HubEvent::Daemon(Event::LanguageServer { name, install: Some(install), .. }) => {
                let (install, beside) = (install.clone(), self.pane(cx));
                let note = Note::new(format!("{name} is missing, which knows this language"));
                self.say(note.offering("Install it", move |_, cx| windows::install(&install, beside, cx)), cx);
            }
            HubEvent::Debugging { starts, at } => self.debugging(*starts, at.as_ref(), cx),
            HubEvent::Choose { title, places } => {
                self.find(Mode::Places { title, places: places.clone() }, window, cx);
            }
            HubEvent::AskText { title, text, act } => {
                let mode = Mode::Text { title: title.clone(), text: text.clone(), act: act.clone() };
                self.find(mode, window, cx);
            }
            HubEvent::State | HubEvent::Connected | HubEvent::Daemon(_) => {}
        }
    }

    fn say(&self, note: Note, cx: &mut Context<Self>) {
        self.island.update(cx, |island, cx| island.say(note, cx));
    }

    /// Whether the window has a view of a pane.
    pub fn has(&self, pane: PaneId) -> bool {
        self.views.contains_key(&pane)
    }

    /// Has the page in a browser pane answer an agent.
    pub fn answer(
        &mut self,
        pane: PaneId,
        asked: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<Value, String>> {
        match self.pane_view(pane, window, cx).and_then(|view| view.as_a::<BrowserPane>()) {
            Some(browser) => browser.update(cx, |browser, cx| browser.answer(asked, cx)),
            None => Task::ready(Err("the browser pane was closed".into())),
        }
    }

    /// Shows the web views of the tab that shows, and hides the others, which are the system's to draw.
    fn show_browsers(&self, shown: &[PaneId], cx: &mut Context<Self>) {
        for (id, view) in &self.views {
            if let Some(browser) = view.as_a::<BrowserPane>() {
                browser.update(cx, |browser, cx| browser.set_visible(shown.contains(id), cx));
            }
        }
    }

    /// Shows the debugger as a program starts under it, and the line where it stops.
    fn debugging(&self, starts: bool, at: Option<&(PathBuf, u32)>, cx: &mut Context<Self>) {
        let pane = self.pane(cx);
        if starts && self.pane_of(Kind::Debug, cx).is_none() {
            let open = Open { kind: Some(Kind::Debug), background: true, ..Open::default() };
            request(Request::Split { pane, side: Side::Down, whole: true, open }, cx);
        }
        if let Some((path, line)) = at {
            let state = Hub::of(cx).read(cx).debugger.clone();
            let (run, why) = (state.run.as_deref().unwrap_or("The program"), state.stopped.as_deref());
            self.say(Note::new(format!("{run} stopped: {}", why.unwrap_or("at a line"))), cx);
            windows::open(Request::open(path, Some(*line), pane), cx);
        }
    }

    /// Brings the window to what the daemon says now.
    pub fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = state(cx);
        self.views.retain(|id, view| {
            let stays = state.panes.contains_key(id);
            // Whoever closed it, what the user typed last is kept.
            if let Some(editor) = view.as_a::<EditorPane>().filter(|_| !stays) {
                editor.update(cx, |editor, cx| drop(editor.save_all(window, cx)));
            }
            stays
        });
        self.focus_watches.retain(|id, _| state.panes.contains_key(id));
        if let Some((session, tab)) = self.here(&state, cx) {
            self.been.insert(session.id, tab.id);
            let title = format!("{} - {}", top::title(tab, &state), session.name);
            if self.title != title {
                window.set_window_title(&title);
                self.title = title;
            }
        }
        self.follow_from_above(&state, window, cx);
        self.follow_focus(window, cx);
        self.follow_asked(&state, cx);
        cx.notify();
    }

    /// Takes note of the question a key would answer now.
    fn follow_asked(&mut self, state: &State, cx: &Context<Self>) {
        let pane = agents::next_to_answer(state, self.pane(cx));
        let asked = pane.and_then(|pane| Some((pane, agents::ask_of(&state.panes[&pane])?)));
        if asked != self.asked.as_ref().map(|(pane, ask, _)| (*pane, ask)) {
            self.asked = asked.map(|(pane, ask)| (pane, ask.clone(), cx.background_executor().now()));
        }
    }

    /// Puts the window's focus where the user is in its tab.
    fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.pane(cx);
        if focused == self.focused || self.island.read(cx).is_open() || self.above.is_open {
            return;
        }
        if let Some(view) = focused.and_then(|pane| self.pane_view(pane, window, cx)) {
            self.focused = focused;
            // Whatever has it in the pane keeps it, such as the message of a commit.
            if !view.focus.contains_focused(window, cx) {
                view.focus.focus(window, cx);
            }
        }
    }

    /// Gives the keyboard back to the pane the user is in.
    pub fn focus_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = None;
        self.follow_focus(window, cx);
    }

    /// The part of the window a tab has: all below the top, but for the sidebar.
    pub fn stage(&self, window: &Window) -> Bounds<Pixels> {
        let left = if self.sidebar.is_open { sidebar::WIDTH - GAP } else { px(0.0) };
        Bounds::from_corners(point(left, top::HEIGHT), window.viewport_size().into())
    }

    /// Whether the sidebar is beside the panes. From above it steps aside, since every session is in view then.
    pub fn is_beside(&self) -> bool {
        self.sidebar.is_open && !self.above.is_open
    }

    /// Has editors and browsers keep what is in view, to be drawn small.
    pub fn take_pictures(&self, cx: &mut Context<Self>) {
        for editor in self.views.values().filter_map(|view| view.as_a::<EditorPane>()) {
            editor.update(cx, |editor, cx| editor.take_picture(cx));
        }
        for browser in self.views.values().filter_map(|view| view.as_a::<BrowserPane>()) {
            browser.update(cx, |browser, cx| browser.take_picture(cx));
        }
    }

    /// A pane's view, if it was shown before.
    pub fn known_view(&self, id: PaneId) -> Option<PaneView> {
        self.views.get(&id).cloned()
    }

    /// A pane's view, made as it is first shown.
    pub fn pane_view(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) -> Option<PaneView> {
        let state = state(cx);
        let pane = state.panes.get(&id)?;
        if let Some(view) = self.views.get_mut(&id) {
            view.update(pane, window, cx);
            return Some(view.clone());
        }
        let left = windows::take_over(id, self.window, cx);
        Some(self.add_view(pane, left, window, cx))
    }

    fn add_view(&mut self, pane: &Pane, left: Option<Left>, window: &mut Window, cx: &mut Context<Self>) -> PaneView {
        let (id, view) = (pane.id, PaneView::new(pane, left, window, cx));
        // A click in a pane, or anything else that focuses it, tells the daemon where the user is.
        let watch = cx.on_focus_in(&view.focus, window, move |this, _, cx| {
            this.focused = Some(id);
            if state(cx).focused() != Some(id) {
                hub::focus(id, cx);
            }
        });
        self.focus_watches.insert(id, watch);
        self.views.insert(id, view.clone());
        view
    }

    /// Lets go of a pane, which another window shows from now on.
    pub fn give_up(&mut self, pane: PaneId) -> Option<PaneView> {
        self.focus_watches.remove(&pane);
        self.views.remove(&pane)
    }

    /// Lets go of every pane, with what the user has in them alone.
    pub fn leave(&mut self, cx: &mut Context<Self>) -> Vec<(PaneId, Left)> {
        self.focus_watches.clear();
        self.views.drain().filter_map(|(pane, view)| Some((pane, view.leave(cx)?))).collect()
    }

    /// Takes over a pane from a window that closes, with what the user has in it alone.
    pub fn receive(&mut self, pane: PaneId, left: Left, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = state(cx).panes.get(&pane) {
            self.add_view(pane, Some(left), window, cx);
        }
    }

    /// Saves the texts of some panes, and gives the editors that cannot save all of theirs, with the names of those.
    pub fn save(
        &self,
        of: &dyn Fn(PaneId) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Entity<EditorPane>, Vec<String>)> {
        let editors =
            self.views.iter().filter(|(pane, _)| of(**pane)).filter_map(|(_, view)| view.as_a::<EditorPane>());
        let saved = editors.map(|editor| {
            let left = editor.update(cx, |editor, cx| editor.save_all(window, cx));
            (editor, left)
        });
        saved.filter(|(_, left)| !left.is_empty()).collect()
    }

    pub fn find(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let state = state(cx);
        let root = self.here(&state, cx).map_or_else(paths::user_home, |(session, _)| session.root.clone());
        let beside = self.pane(cx);
        self.island.update(cx, |island, cx| island.find(mode, root, beside, window, cx));
    }

    fn split(&self, side: Side, cx: &mut Context<Self>) {
        request(Request::Split { pane: self.pane(cx), side, whole: false, open: Open::default() }, cx);
    }

    fn focus_beside(&self, side: Side, cx: &mut Context<Self>) {
        let state = state(cx);
        let beside = self.here(&state, cx).and_then(|(_, tab)| tab.layout.neighbour(tab.active_pane, side));
        if let Some(pane) = beside {
            windows::go_to(pane, cx);
        }
    }

    /// Goes to the tab some steps away in the session, around its ends.
    fn step_tab(&self, by: isize, cx: &mut Context<Self>) {
        let state = state(cx);
        let Some((session, here)) = self.here(&state, cx) else { return };
        if let Some(tab) = stepped(&self.tabs(session, cx), by, |tab| tab.id == here.id) {
            windows::go_to(tab.active_pane, cx);
        }
    }

    fn go_to_tab(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        let state = state(cx);
        let tabs = self.here(&state, cx).map(|(session, _)| self.tabs(session, cx)).unwrap_or_default();
        if let Some(tab) = tabs.get(place) {
            windows::go_to(tab.active_pane, cx);
            self.step_in(window, cx);
        }
    }

    /// Goes to the session some steps away, around the ends.
    fn step_session(&self, by: isize, cx: &mut Context<Self>) {
        let state = state(cx);
        let Some((here, _)) = self.here(&state, cx) else { return };
        if let Some(session) = stepped(&self.sessions(&state, cx), by, |session| session.id == here.id) {
            self.go_to_session(session.id, cx);
        }
    }

    /// Goes to the tab the user was in last in a session, in this window if it has any of them.
    pub fn go_to_session(&self, session: SessionId, cx: &mut Context<Self>) {
        let state = state(cx);
        let Some(session) = state.session(session) else { return };
        let own = self.tabs(session, cx);
        let last = [Some(session.active_tab), self.been.get(&session.id).copied()];
        let last = last.into_iter().flatten().find_map(|last| own.iter().find(|tab| tab.id == last));
        if let Some(tab) = last.or(own.first()).copied().or_else(|| session.tab(session.active_tab)) {
            windows::go_to(tab.active_pane, cx);
        }
    }

    pub fn go_to_waiting(&self, cx: &mut Context<Self>) {
        let here = self.pane(cx);
        if let Some(pane) = state(cx).waiting().into_iter().find(|pane| Some(*pane) != here) {
            windows::go_to(pane, cx);
        }
    }

    /// Gives the agent that asks its first answer, if that lets it go on. Any other question is the user's to look at.
    fn let_go_on(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some((pane, ask, since)) = &mut self.asked else { return };
        // A key that is held, or was meant for the question before, answers nothing.
        if now.duration_since(std::mem::replace(since, now)) < READ_AFTER {
            return;
        }
        let pane = *pane;
        if ask.is_yes_or_no() {
            request(Request::Reply { pane, answer: 1 }, cx);
        } else {
            windows::go_to(pane, cx);
        }
    }

    /// The session's pane of a kind in this window, the one in the tab that shows before others.
    fn pane_of(&self, kind: Kind, cx: &App) -> Option<PaneId> {
        let state = state(cx);
        let (session, tab) = self.here(&state, cx)?;
        let mut panes = tab.layout.panes().into_iter().chain(self.panes(session, cx));
        panes.find(|id| state.panes[id].content.kind() == kind)
    }

    /// Opens a tool of the project beside the user, goes to the one the session has, or closes it when they are in it.
    pub fn open_tool(&self, kind: Kind, cx: &mut Context<Self>) {
        let here = self.pane(cx);
        match self.pane_of(kind, cx) {
            Some(pane) if Some(pane) == here => self.close(Request::Close { pane: here }, cx),
            Some(pane) => windows::go_to(pane, cx),
            None => {
                let open = Open { kind: Some(kind), ..Open::default() };
                request(
                    match kind {
                        Kind::Review => {
                            let (base, title) = ("HEAD".into(), Some("Uncommitted changes".into()));
                            Request::Review(NewReview { base, title, pane: here, ..NewReview::default() })
                        }
                        // Beside everything in the tab, where it has room to be of use.
                        _ => Request::Split { pane: here, side: Side::Right, whole: true, open },
                    },
                    cx,
                );
            }
        }
    }

    /// Does something with the session and the tab that show, if any do.
    fn with_here(&self, cx: &mut Context<Self>, act: impl FnOnce(&Self, SessionId, TabId, &mut Context<Self>)) {
        if let Some((session, tab)) = self.here(&state(cx), cx).map(|(session, tab)| (session.id, tab.id)) {
            act(self, session, tab, cx);
        }
    }

    /// Closes the tab that is chosen from above.
    fn close_picked(&self, cx: &mut Context<Self>) {
        if let Some(tab) = self.above.picked() {
            self.close(Request::CloseTab { tab }, cx);
        }
    }

    /// Closes a pane, a tab or what this window has of a session, once the user has said that an agent at work in it may
    /// end, and what becomes of text in it that cannot be saved.
    pub fn close(&self, closing: Request, cx: &mut Context<Self>) {
        let state = state(cx);
        let (panes, closing) = match closing {
            Request::Close { pane } => (pane.into_iter().collect(), vec![closing]),
            Request::CloseTab { tab } => {
                (state.tab(tab).map(|tab| tab.layout.panes()).unwrap_or_default(), vec![closing])
            }
            Request::CloseSession { session } => {
                let Some(session) = state.session(session) else { return };
                let (panes, tabs) = (self.panes(session, cx), self.tabs(session, cx));
                let is_whole = tabs.len() == session.tabs.len();
                let tabs = tabs.into_iter().map(|tab| Request::CloseTab { tab: tab.id });
                (panes, if is_whole { vec![closing] } else { tabs.collect() })
            }
            _ => (Vec::new(), vec![closing]),
        };
        let at_work = panes.iter().filter_map(|pane| state.panes.get(pane)?.agent.as_ref());
        let at_work = at_work.filter(|agent| matches!(agent.state, AgentState::Working | AgentState::Blocked));
        let at_work: Vec<SharedString> = at_work.map(agents::name).collect();
        let close = move |cx: &mut App| closing.into_iter().for_each(|closing| request(closing, cx));
        let close = move |cx: &mut App| windows::once_settled(move |pane| panes.contains(&pane), close, cx);
        let question = match at_work.as_slice() {
            [] => return close(cx),
            [name] => format!("{name} is not done yet. Close it anyway?"),
            names => format!("{} agents are not done yet. Close them anyway?", names.len()),
        };
        windows::once_agreed(
            question,
            "Closing ends an agent in the middle of its work.",
            &["Close anyway"],
            close,
            cx,
        );
    }

    /// Registers what each command does; the panes' own are registered in the panes.
    fn with_commands(&self, root: Div, cx: &mut Context<Self>) -> Div {
        macro_rules! on {
            ($root:ident, $($action:ident => |$this:ident, $window:ident, $cx:ident| $body:expr;)*) => {
                $root$(.on_action(cx.listener(|$this, _: &$action, $window, $cx| { $body; })))*
            };
        }
        on! { root,
            FindAnything => |this, window, cx| this.find(Mode::Everything, window, cx);
            GoToFile => |this, window, cx| this.find(Mode::Files, window, cx);
            FindInFiles => |this, window, cx| this.find(Mode::Lines, window, cx);
            Cast => |this, window, cx| this.island.update(cx, |island, cx| island.show_tools(window, cx));
            OpenFolder => |this, window, cx| this.find(Mode::Folders, window, cx);
            Run => |this, window, cx| this.find(Mode::Runs { debug: false }, window, cx);
            DebugRun => |this, window, cx| this.find(Mode::Runs { debug: true }, window, cx);
            ChooseTheme => |this, window, cx| this.find(Mode::Themes, window, cx);
            RenameTab => |this, _window, cx| this.with_here(cx, |_, _, tab, cx| rename_tab(tab, cx));
            RenameSession => |this, _window, cx| this.with_here(cx, |_, session, _, cx| rename_session(session, cx));

            NewTerminal => |this, _window, cx| request(Request::new_tab(this.pane(cx), Open::default()), cx);
            NewAgent => |_this, _window, cx| request(Request::NewAgent(StartAgent::default()), cx);
            SplitRight => |this, _window, cx| this.split(Side::Right, cx);
            SplitDown => |this, _window, cx| this.split(Side::Down, cx);
            ClosePane => |this, _window, cx| if this.above.is_open {
                this.close_picked(cx)
            } else {
                this.close(Request::Close { pane: this.pane(cx) }, cx)
            };
            CloseTab => |this, _window, cx| if this.above.is_open {
                this.close_picked(cx)
            } else {
                this.with_here(cx, |this, _, tab, cx| this.close(Request::CloseTab { tab }, cx))
            };
            CloseSession => |this, _window, cx| {
                this.with_here(cx, |this, session, _, cx| this.close(Request::CloseSession { session }, cx))
            };
            ZoomPane => |this, _window, cx| request(Request::Zoom { pane: this.pane(cx) }, cx);
            BalancePanes => |this, _window, cx| {
                this.with_here(cx, |_, _, tab, cx| request(Request::Balance { tab }, cx))
            };
            PaneToTab => |this, _window, cx| if let Some(pane) = this.pane(cx) {
                request(Request::PaneToTab { pane }, cx)
            };
            FocusLeft => |this, _window, cx| this.focus_beside(Side::Left, cx);
            FocusRight => |this, _window, cx| this.focus_beside(Side::Right, cx);
            FocusUp => |this, _window, cx| this.focus_beside(Side::Up, cx);
            FocusDown => |this, _window, cx| this.focus_beside(Side::Down, cx);
            NextTab => |this, _window, cx| this.step_tab(1, cx);
            PreviousTab => |this, _window, cx| this.step_tab(-1, cx);
            NextSession => |this, _window, cx| this.step_session(1, cx);
            PreviousSession => |this, _window, cx| this.step_session(-1, cx);
            NextWaiting => |this, _window, cx| this.go_to_waiting(cx);
            Answer => |this, _window, cx| this.let_go_on(cx);
            SeeAll => |this, window, cx| this.toggle_above(window, cx);
            ToggleSidebar => |this, _window, cx| {
                this.sidebar.is_open = !this.sidebar.is_open;
                windows::keep_soon(cx);
                cx.notify()
            };

            OpenGit => |this, _window, cx| this.open_tool(Kind::Git, cx);
            OpenReview => |this, _window, cx| this.open_tool(Kind::Review, cx);
            OpenFiles => |this, _window, cx| this.open_tool(Kind::Files, cx);
            OpenBoard => |this, _window, cx| this.open_tool(Kind::Board, cx);
            OpenNotes => |this, _window, cx| this.open_tool(Kind::Notes, cx);
            OpenCanvas => |this, _window, cx| this.open_tool(Kind::Canvas, cx);
            OpenBrowser => |this, _window, cx| this.open_tool(Kind::Browser, cx);
            OpenDebugger => |this, _window, cx| this.open_tool(Kind::Debug, cx);
            DebugContinue => |_this, _window, cx| request(Request::Debug { step: Step::Continue }, cx);
            DebugOver => |_this, _window, cx| request(Request::Debug { step: Step::Over }, cx);
            DebugInto => |_this, _window, cx| request(Request::Debug { step: Step::Into }, cx);
            DebugOut => |_this, _window, cx| request(Request::Debug { step: Step::Out }, cx);
            DebugStop => |_this, _window, cx| request(Request::Debug { step: Step::Stop }, cx);

            BiggerText => |_this, _window, cx| TextScale::change(1, cx);
            SmallerText => |_this, _window, cx| TextScale::change(-1, cx);
            ResetText => |_this, _window, cx| TextScale::reset(cx);
            ToggleRemote => |this, window, cx| this.island.update(cx, |island, cx| island.show_remote(window, cx));
            Settings => |this, _window, cx| open_settings(this.pane(cx), cx);
            Minimize => |_this, window, _cx| window.minimize_window();
            ZoomWindow => |_this, window, _cx| window.zoom_window();
        }
        .on_action(cx.listener(|this, action: &GoToTab, window, cx| this.go_to_tab(action.0, window, cx)))
        .on_action(cx.listener(|this, action: &GoToSession, window, cx| {
            if let Some(session) = this.sessions(&state(cx), cx).get(action.0) {
                this.go_to_session(session.id, cx);
                this.step_in(window, cx);
            }
        }))
    }
}

/// What a program or an agent has to say, with the way to it.
fn told(pane: Option<PaneId>, title: &str, body: &str) -> Note {
    let words = [title, body].into_iter().filter(|words| !words.is_empty()).collect::<Vec<_>>().join(": ");
    match pane {
        Some(pane) => Note::new(words).offering("Go there", move |_, cx| windows::go_to(pane, cx)),
        None => Note::new(words),
    }
}

/// What is some steps away from where the user is, around the ends.
fn stepped<'a, T>(all: &[&'a T], by: isize, is_here: impl Fn(&T) -> bool) -> Option<&'a T> {
    let at = all.iter().position(|it| is_here(it))?;
    all.get((at as isize + by).rem_euclid(all.len() as isize) as usize).copied()
}

pub fn rename_tab(id: TabId, cx: &mut App) {
    let name = state(cx).tab(id).and_then(|tab| tab.name.clone()).unwrap_or_default();
    ask_for_text("The tab's name; empty to name it after its pane", name, cx, move |name, _, cx| {
        request(Request::RenameTab { tab: id, name: Some(name) }, cx);
    });
}

pub fn rename_session(id: SessionId, cx: &mut App) {
    let name = state(cx).session(id).map(|session| session.name.clone()).unwrap_or_default();
    ask_for_text("The session's name", name, cx, move |name, _, cx| {
        if !name.is_empty() {
            request(Request::RenameSession { session: id, name }, cx);
        }
    });
}

fn open_settings(beside: Option<PaneId>, cx: &mut App) {
    let path = paths::config();
    if !path.exists()
        && let Err(error) = paths::write(&path, config::TEMPLATE)
    {
        return hub::fail(format!("The settings cannot be made: {error}"), cx);
    }
    windows::open(Request::open(&path, None, beside), cx);
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus(window, cx);
        let state = state(cx);
        let tab = self.here(&state, cx).map(|(_, tab)| tab);
        // How far the user has stepped back, which is none once they are in a tab again.
        let away = fade("away", self.above.is_open, motion::STEP, window, cx);
        let is_in = away == 0.0 && !self.above.is_open;
        let shown = tab.filter(|_| is_in).map(|tab| tab.zoomed.map_or_else(|| tab.layout.panes(), |pane| vec![pane]));
        self.show_browsers(&shown.unwrap_or_default(), cx);
        // While the user steps in, the panes are there already, or keys would have nowhere to go until then. They are seen
        // once the picture of their tab has about their size.
        let seen = 1.0 - (away / NEARLY_IN).min(1.0);
        let tiles = tab.filter(|_| !self.above.is_open);
        let tiles = tiles.map(|tab| self.render_tiles(tab, space_in(self.stage(window)), seen, window, cx));
        let above = (!is_in).then(|| self.render_above(away, window, cx));
        if is_in {
            self.above.forget();
        }
        let sessions = self.above.is_open.then(|| self.sessions(&state, cx).len());
        let sidebar = self.render_sidebar(window, cx);
        let top = self.render_top(window, cx).into_any_element();
        let around = Around { room: self.room, is_beside: self.is_beside(), sessions, pane: self.pane(cx) };
        self.island.update(cx, |island, _| island.stand(around));
        // A click beside the panes leaves the keyboard where it is.
        let root = div().on_any_mouse_down(|_, window, _| window.prevent_default());
        let root = root.track_focus(&self.focus).key_context("Workspace");
        self.with_commands(root, cx)
            .size_full()
            .relative()
            .bg(cx.tones().ground.paint())
            .text_color(cx.tones().cool.text)
            .text_size(cx.theme().font_size)
            .children(above)
            .children(tiles)
            .children(sidebar)
            .child(top)
            // Deferred, so they are drawn over web pages too.
            .child(deferred(self.island.clone()).with_priority(1))
    }
}
