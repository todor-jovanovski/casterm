//! The app's windows: which tab each shows, and which of them the user is in.
//!
//! A tab is in one window at a time, and the views of its panes with it: a terminal has one size, and a page or a text
//! that is open twice would be two. The daemon knows of one user and of no windows, so the window the user was in last
//! goes where the daemon says they are, unless another one shows that already.

use std::path::PathBuf;

use casterm_proto::request::{Kind, Open};
use casterm_proto::{Event, PaneId, Request, SessionId, State, TabId, paths};
use gpui_kit::*;

use super::hub::{self, Hub, HubEvent, ask, fail, request, state};
use super::workspace::Workspace;
use crate::panes::Left;
use crate::panes::editor::ask_to_save;
use crate::ui::ask_which;

#[derive(Default)]
struct Windows {
    /// The one the user was in last is at the end.
    open: Vec<Shown>,
    /// The tab and the pane the user was in when the windows last followed them.
    user: Option<(TabId, PaneId)>,
    /// Panes that get a window of their own as soon as the state has them.
    opening: Vec<PaneId>,
    /// The folder the app was opened on, until the daemon has it.
    folder: Option<PathBuf>,
}

impl Global for Windows {}

#[derive(Clone)]
struct Shown {
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    /// Nothing while there is no session.
    place: Option<Place>,
}

/// Where a window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    tab: TabId,
    /// The tab's session, where the window stays when the tab goes.
    session: SessionId,
    /// Whether the window opened for the tab and never left it, and so closes with it.
    own: bool,
}

impl Place {
    fn at(tab: TabId, own: bool, state: &State) -> Option<Self> {
        let session = state.sessions.iter().find(|session| session.tab(tab).is_some())?;
        Some(Self { tab, session: session.id, own })
    }
}

impl Shown {
    /// Does something with the window, unless it is gone or in the middle of something itself.
    fn update<T>(
        &self,
        cx: &mut App,
        act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> T,
    ) -> Option<T> {
        self.window.update(cx, |_, window, cx| self.workspace.update(cx, |it, cx| act(it, window, cx))).ok()
    }

    /// The pane the user is in when they are in this window.
    fn pane(&self, state: &State) -> Option<PaneId> {
        state.tab(self.place?.tab).map(|tab| tab.active_pane)
    }
}

/// Opens the first window, on a folder's session when one is given, and has the windows follow the daemon.
pub fn start(folder: Option<PathBuf>, cx: &mut App) {
    cx.set_global(Windows { folder, ..Windows::default() });
    cx.subscribe(&Hub::of(cx), |_, event, cx| match event {
        HubEvent::State => follow(cx),
        HubEvent::Daemon(Event::Ask { id, request }) => answer(*id, request, cx),
        // Said once, where the user sees it.
        event => {
            if let Some(users) = users(cx) {
                users.update(cx, |it, window, cx| it.told(event, window, cx));
            }
        }
    })
    .detach();
    show(None, cx);
}

/// Opens another window with a terminal of its own, in the folder the user is in.
pub fn open_another(cx: &mut App) {
    let pane = users(cx).and_then(|users| users.pane(&state(cx)));
    let opened = ask(Request::new_tab(pane, Open { background: true, ..Open::default() }), cx);
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| match opened {
            Ok(opened) => {
                cx.global_mut::<Windows>().opening.extend(opened["pane"].as_u64());
                follow(cx);
            }
            Err(error) => fail(error, cx),
        });
    })
    .detach();
}

fn show(place: Option<Place>, cx: &mut App) {
    let first = || WindowBounds::centered(None, size(px(1440.0), px(900.0)), cx);
    let options = WindowOptions {
        // Another one is as large as the one the user is in, and a little below it to the right.
        window_bounds: place.is_none().then(first),
        window_min_size: Some(size(px(640.0), px(400.0))),
        titlebar: Some(TitlebarOptions {
            title: Some("Casterm".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(15.0))),
        }),
        ..WindowOptions::default()
    };
    open_window(options, cx, move |window, cx| {
        let (workspace, window_handle) = (cx.new(|cx| Workspace::new(window, cx)), window.window_handle());
        window.on_window_should_close(cx, move |_, cx| {
            close(window_handle, cx);
            false
        });
        let shown = Shown { window: window_handle, workspace: workspace.clone(), place };
        cx.global_mut::<Windows>().open.push(shown);
        // Deferred, since the window cannot be reached before it is made.
        cx.defer(follow);
        workspace
    })
    .detach_and_log_err(cx);
}

/// The window the user is in, or was in last.
fn users(cx: &App) -> Option<Shown> {
    cx.global::<Windows>().open.last().cloned()
}

/// The tab a window shows.
pub fn tab_of(window: AnyWindowHandle, cx: &App) -> Option<TabId> {
    let shown = cx.global::<Windows>().open.iter().find(|shown| shown.window == window)?;
    shown.place.map(|place| place.tab)
}

/// The tabs that windows show but this one.
pub fn elsewhere(window: AnyWindowHandle, cx: &App) -> Vec<TabId> {
    let others = cx.global::<Windows>().open.iter().filter(|shown| shown.window != window);
    others.filter_map(|shown| Some(shown.place?.tab)).collect()
}

/// Takes note of the window the user is in now.
pub fn entered(window: AnyWindowHandle, cx: &mut App) {
    let open = &mut cx.global_mut::<Windows>().open;
    if let Some(at) = open.iter().position(|shown| shown.window == window) {
        open[at..].rotate_left(1);
        // Deferred, since the window is still busy with becoming the active one.
        cx.defer(tell_where);
    }
}

/// Tells the daemon where the user is when it thinks they are elsewhere, as after an agent opened something in a window
/// they are not in.
fn tell_where(cx: &mut App) {
    let Some(users) = users(cx) else { return };
    let active = users.window.update(cx, |_, window, _| window.is_window_active()).unwrap_or_default();
    let state = state(cx);
    if let Some(pane) = users.pane(&state).filter(|pane| active && state.focused() != Some(*pane)) {
        hub::focus(pane, cx);
    }
}

/// Takes the user to a pane: to the window that shows its tab, or there in the window they are in.
pub fn go_to(pane: PaneId, cx: &mut App) {
    let state = state(cx);
    let place = state.place(pane).and_then(|(_, tab)| Place::at(tab, false, &state));
    let open = &mut cx.global_mut::<Windows>().open;
    if let (Some(place), Some(users)) = (place, open.len().checked_sub(1)) {
        match open.iter().position(|shown| shown.place.is_some_and(|it| it.tab == place.tab)) {
            Some(at) if at < users => {
                let window = open[at].window;
                open[at..].rotate_left(1);
                cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.activate_window())));
            }
            Some(_) => {}
            None => open[users].place = Some(place),
        }
    }
    hub::focus(pane, cx);
}

/// Opens something for the user and takes them there, which may be in another window.
pub fn open(wanted: Request, cx: &mut App) {
    let opened = ask(wanted, cx);
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| match opened {
            Ok(opened) => {
                if let Some(pane) = opened["pane"].as_u64() {
                    go_to(pane, cx);
                } else if let Some((session, users)) = opened["session"].as_u64().zip(users(cx)) {
                    users.update(cx, |it, _, cx| it.go_to_session(session, cx));
                }
            }
            Err(error) => fail(error, cx),
        });
    })
    .detach();
}

/// Brings the windows to what the daemon says now, and closes those with nothing left to show.
fn follow(cx: &mut App) {
    if !Hub::of(cx).read(cx).knows_state {
        return;
    }
    let state = state(cx);
    let windows = cx.global_mut::<Windows>();
    let user = state.focused().and_then(|pane| Some((state.place(pane)?.1, pane)));
    let went = std::mem::replace(&mut windows.user, user) != user;
    let mut places: Vec<Option<Place>> = windows.open.iter().map(|shown| shown.place).collect();
    settle(&mut places, user.map(|(tab, _)| tab), went, &state);
    windows.open.iter_mut().zip(places).for_each(|(shown, place)| shown.place = place);
    let ready: Vec<PaneId> = windows.opening.extract_if(.., |pane| state.panes.contains_key(pane)).collect();
    let (open, folder) = (windows.open.clone(), windows.folder.take());

    for shown in &open {
        shown.update(cx, Workspace::follow);
    }
    // Without a session every window is empty, and the last one waits for the next.
    let stays = open.iter().rposition(|shown| shown.place.is_some()).unwrap_or(open.len().saturating_sub(1));
    for (_, shown) in open.iter().enumerate().filter(|(index, shown)| shown.place.is_none() && *index != stays) {
        close(shown.window, cx);
    }
    if let Some(folder) = folder.or_else(|| state.sessions.is_empty().then(paths::user_home)) {
        request(Request::open_session(folder), cx);
    }
    for pane in ready {
        let place = state.place(pane).and_then(|(_, tab)| Place::at(tab, true, &state));
        show(place, cx);
    }
    tell_where(cx);
}

/// Finds where the windows are now, the one the user was in last being at the end. `focused` is the tab the daemon has
/// the user in, and `went` says that it had them elsewhere before. A window without a place has nothing left to show.
fn settle(places: &mut [Option<Place>], focused: Option<TabId>, went: bool, state: &State) {
    let Some(user) = places.len().checked_sub(1) else { return };
    // Where the windows were whose tab is gone. A tab that is there may have moved to another session.
    let gone: Vec<Option<Place>> = places
        .iter_mut()
        .map(|place| {
            let before = place.take()?;
            *place = Place::at(before.tab, before.own, state);
            place.is_none().then_some(before)
        })
        .collect();
    let others_stay = places.iter().any(Option::is_some);
    let closes = |index: usize| others_stay && gone[index].is_some_and(|place| place.own);
    let is_free = |tab: TabId, places: &[Option<Place>]| !places.iter().flatten().any(|place| place.tab == tab);

    if let Some(tab) = focused.filter(|tab| went && !closes(user) && is_free(*tab, places)) {
        places[user] = Place::at(tab, false, state);
    }
    for index in (0..places.len()).rev().filter(|index| !closes(*index)) {
        if let Some(session) = gone[index].and_then(|place| state.session(place.session))
            && places[index].is_none()
        {
            let tabs = std::iter::once(session.active_tab).chain(session.tabs.iter().map(|tab| tab.id));
            let next = tabs.filter(|tab| is_free(*tab, places)).find_map(|tab| Place::at(tab, false, state));
            places[index] = next;
        }
    }
    if places.iter().all(Option::is_none) {
        places[user] = focused.and_then(|tab| Place::at(tab, false, state));
    }
}

/// Takes what the user has in a pane alone from the window that had it, for the one that shows it now.
pub fn take_over(pane: PaneId, window: AnyWindowHandle, cx: &mut App) -> Option<Left> {
    let others = cx.global::<Windows>().open.iter().filter(|shown| shown.window != window);
    let others: Vec<_> = others.map(|shown| shown.workspace.clone()).collect();
    others.into_iter().find_map(|other| other.update(cx, |other, _| other.give_up(pane)))?.leave(cx)
}

/// Has a browser pane answer what an agent asks of its page, in the window that has it or else in the user's.
fn answer(id: u64, asked: &Request, cx: &mut App) {
    let (Request::BrowserRead { pane } | Request::BrowserAct { pane, .. } | Request::BrowserEval { pane, .. }) = asked
    else {
        return;
    };
    let state = state(cx);
    let is_browser = |id: &PaneId| state.panes.get(id).is_some_and(|pane| pane.content.kind() == Kind::Browser);
    // The one asked for, or the one in the session of who asks.
    let session = pane.and_then(|pane| state.place(pane)).map_or(state.active_session, |(session, _)| session);
    let near = state.session(session).map(|session| session.panes()).unwrap_or_default();
    let browser = pane.iter().copied().chain(near).find(is_browser);
    let answer = browser.and_then(|browser| {
        let open = cx.global::<Windows>().open.clone();
        let tab = state.place(browser).map(|(_, tab)| tab);
        let has = open.iter().find(|shown| shown.workspace.read(cx).has(browser));
        let shows = open.iter().find(|shown| shown.place.is_some_and(|place| Some(place.tab) == tab));
        let window = has.or(shows).or(open.last())?;
        window.update(cx, |it, window, cx| it.answer(browser, asked.clone(), window, cx))
    });
    let answer = answer.unwrap_or_else(|| {
        Task::ready(Err("this session has no browser pane; open one with `casterm open <address>`".into()))
    });
    cx.spawn(async move |cx| {
        let result = answer.await;
        cx.update(|cx| request(Request::Answer { id, result }, cx));
    })
    .detach();
}

/// Closes a window, and quits with the last one. Everything in it goes on, and what the user has in it alone goes to the
/// window they were in before.
pub fn close(window: AnyWindowHandle, cx: &mut App) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let open = &mut cx.global_mut::<Windows>().open;
        let Some(at) = open.iter().position(|shown| shown.window == window) else { return };
        if open.len() == 1 {
            return quit(cx);
        }
        let closing = open.remove(at);
        let left = closing.workspace.update(cx, Workspace::leave);
        if let Some(next) = users(cx) {
            next.update(cx, |it, window, cx| {
                left.into_iter().for_each(|(pane, left)| it.receive(pane, left, window, cx));
            });
        }
        let _ = window.update(cx, |_, window, _| window.remove_window());
        follow(cx);
    });
}

/// Closes the window the user is in.
pub fn close_users(cx: &mut App) {
    if let Some(users) = users(cx) {
        close(users.window, cx);
    }
}

/// Quits. The daemon keeps every program running.
pub fn quit(cx: &mut App) {
    end(|cx| cx.quit(), cx);
}

/// Quits, and ends the daemon with every program in it once the user has said so.
pub fn quit_all(cx: &mut App) {
    let detail = "What runs in your terminals ends, agents included. When you open Casterm again, your sessions come \
                  back and agents pick up their conversations.";
    let ask = move |window: &mut Window, cx: &mut App| {
        ask_which("End every program and quit?".into(), detail, &["End them and quit"], window, cx)
    };
    let then = |answer: Option<usize>, cx: &mut App| {
        if answer.is_some() {
            end(end_daemon, cx);
        }
    };
    ask_user(ask, then, cx);
}

/// Quits or restarts, once the user has said what becomes of text that cannot be saved.
pub fn end(act: fn(&mut App), cx: &mut App) {
    once_settled(|_| true, act, cx);
}

/// Does something that takes panes away, once the text in them is saved or the user has said what becomes of what cannot
/// be.
pub fn once_settled(goes: impl Fn(PaneId) -> bool + 'static, act: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let open = cx.global::<Windows>().open.clone();
        let unsaved = open.iter().filter_map(|shown| shown.update(cx, |it, window, cx| it.save(&goes, window, cx)));
        let (editors, files): (Vec<_>, Vec<_>) = unsaved.flatten().unzip();
        if editors.is_empty() {
            return act(cx);
        }
        let files = files.concat().join(", ");
        let then = move |save: Option<bool>, cx: &mut App| {
            let Some(save) = save else { return };
            if !save || editors.iter().all(|editor| editor.update(cx, |editor, cx| editor.save_anyway(cx))) {
                act(cx);
            }
        };
        ask_user(move |window, cx| ask_to_save(&files, window, cx), then, cx);
    });
}

/// Asks the user something in the window they are in, which comes forward should it be minimized, and goes on with their
/// answer.
fn ask_user<T: 'static, A: Future<Output = T> + 'static>(
    ask: impl FnOnce(&mut Window, &mut App) -> A + 'static,
    then: impl FnOnce(T, &mut App) + 'static,
    cx: &mut App,
) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let Some(users) = users(cx) else { return };
        let asked = users.window.update(cx, |_, window, cx| {
            window.activate_window();
            ask(window, cx)
        });
        let Ok(answer) = asked else { return };
        cx.spawn(async move |cx| {
            let answer = answer.await;
            cx.update(|cx| then(answer, cx));
        })
        .detach();
    });
}

/// Quits as soon as the daemon has ended.
fn end_daemon(cx: &mut App) {
    let ended = ask(Request::Shutdown, cx);
    cx.spawn(async move |cx| {
        // A daemon that is gone before its answer arrives has ended as well.
        let _ = ended.await;
        cx.update(|cx| {
            // Or the window would start another one.
            Hub::of(cx).update(cx, |hub, _| hub.disconnect());
            cx.quit();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use casterm_proto::event::Envelope;
    use casterm_proto::{Event, Pane, PaneContent, PaneId, Reply, Request, Session, Side, State, TabId};
    use gpui_kit::component::WindowExt;
    use gpui_kit::{AnyWindowHandle, App, Context, Entity, TestAppContext, Window};
    use serde_json::{Value, json};

    use super::{Windows, close, start, tab_of, users};
    use crate::panes::editor::EditorPane;
    use crate::window::config::Config;
    use crate::window::hub::{FromDaemon, Hub};
    use crate::window::text_scale::TextScale;
    use crate::window::workspace::Workspace;
    use crate::window::{commands, take_app_commands, theme};

    /// Windows on a daemon that has sessions, tabs and panes, and runs nothing in them.
    struct Desk {
        cx: TestAppContext,
        state: State,
        asked: flume::Receiver<Envelope>,
        says: flume::Sender<FromDaemon>,
    }

    impl Desk {
        /// Opens the app on two sessions: 1 with the tabs 11 and 12, of the panes 110 and 120, and 2 with 21, of 210.
        fn new() -> Self {
            let session = |id| {
                let name = format!("session {id}");
                Session { id, name, root: "/".into(), tabs: Vec::new(), active_tab: 0, branch: None }
            };
            let mut state = State { sessions: vec![session(1), session(2)], active_session: 1, ..State::default() };
            for (session, tab, pane) in [(1, 11, 110), (1, 12, 120), (2, 21, 210)] {
                add_pane(&mut state, pane, PaneContent::Debug);
                state.last_id = tab - 1;
                state.add_tab(session, None, None, pane).unwrap();
            }
            state.last_id = 1000;
            let cx = TestAppContext::single();
            let ((requests, asked), (says, received)) = (flume::unbounded(), flume::unbounded());
            cx.update(|cx| {
                gpui_kit::init(cx);
                let config = Config::default();
                cx.set_global(TextScale::default());
                cx.set_global(config.clone());
                commands::bind(&config, cx);
                Hub::listen(requests, received, cx);
                theme::apply(&config, None, cx);
                take_app_commands(cx);
                start(None, cx);
            });
            let mut desk = Self { cx, state, asked, says };
            desk.tell();
            desk.settle();
            desk.activate(0);
            desk
        }

        /// Says what the state is now, as the daemon does whenever it changed.
        fn tell(&self) {
            let event = Box::new(Event::State(self.state.clone()));
            self.says.send(FromDaemon::Reply(Reply::Event { event })).unwrap();
        }

        /// Lets the windows and the daemon talk until neither has anything more to say.
        fn settle(&mut self) {
            for _ in 0..50 {
                self.cx.run_until_parked();
                let asked: Vec<Envelope> = self.asked.drain().collect();
                if asked.is_empty() {
                    return;
                }
                for Envelope { id, request } in asked {
                    let result = self.act(request);
                    self.says.send(FromDaemon::Reply(Reply::Result { id, result })).unwrap();
                }
                self.tell();
            }
            panic!("the windows and the daemon never agree where the user is");
        }

        fn act(&mut self, request: Request) -> Value {
            let state = &mut self.state;
            match request {
                Request::Focus { pane } => state.focus(pane).unwrap(),
                Request::NewTab { pane, open, .. } => {
                    let id = state.next_id();
                    add_pane(state, id, PaneContent::Debug);
                    let (session, tab) = state.place(pane.unwrap()).unwrap();
                    state.add_tab(session, Some(tab), None, id).unwrap();
                    if !open.background {
                        state.focus(id).unwrap();
                    }
                    return json!({ "pane": id });
                }
                Request::Split { pane, side, .. } => {
                    let id = state.next_id();
                    add_pane(state, id, PaneContent::Debug);
                    state.put_beside(pane.unwrap(), side, id).unwrap().active_pane = id;
                }
                Request::PaneToTab { pane } => state.pane_to_tab(pane).unwrap(),
                Request::Close { pane: Some(pane) } => {
                    state.take_out(pane);
                    state.panes.remove(&pane);
                }
                Request::CloseSession { session } => state.remove_session(session),
                Request::Shows { pane, content, title } => {
                    let pane = state.panes.get_mut(&pane).unwrap();
                    (pane.content, pane.title) = (content, title);
                }
                Request::OpenSession { .. } => panic!("there are sessions already"),
                _ => {}
            }
            Value::Null
        }

        /// Does something as the user or an agent, and lets everybody take note of it.
        fn act_as(&mut self, act: impl FnOnce(&mut App)) {
            self.cx.update(act);
            self.settle();
        }

        fn change(&mut self, change: impl FnOnce(&mut State)) {
            change(&mut self.state);
            self.tell();
            self.settle();
        }

        fn windows(&self) -> Vec<AnyWindowHandle> {
            self.cx.windows()
        }

        /// Presses keys in the window the user is in.
        fn press(&mut self, keys: &str) {
            let window = self.windows()[self.users()];
            self.cx.simulate_keystrokes(window, keys);
            self.settle();
        }

        fn activate(&mut self, window: usize) {
            let window = self.windows()[window];
            self.act_as(|cx| window.update(cx, |_, window, _| window.activate_window()).unwrap());
        }

        /// The tab each window shows, in the order they opened.
        fn tabs(&self) -> Vec<TabId> {
            self.windows().into_iter().map(|window| self.cx.read(|cx| tab_of(window, cx)).unwrap()).collect()
        }

        /// The window the user is in, by the order they opened in.
        fn users(&self) -> usize {
            let active = self.cx.read(App::active_window).unwrap();
            assert_eq!(self.cx.read(|cx| users(cx).unwrap().window), active);
            self.windows().iter().position(|window| *window == active).unwrap()
        }

        /// Does something with a window's root.
        fn within<T>(
            &mut self,
            window: usize,
            act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> T,
        ) -> T {
            let window = self.windows()[window];
            let done = self.cx.update(|cx| {
                let shown = cx.global::<Windows>().open.iter().find(|shown| shown.window == window).cloned();
                shown.unwrap().update(cx, act).unwrap()
            });
            self.settle();
            done
        }

        fn editor(&mut self, window: usize, pane: PaneId) -> Entity<EditorPane> {
            self.within(window, |it, window, cx| it.pane_view(pane, window, cx).unwrap().as_a().unwrap())
        }
    }

    fn add_pane(state: &mut State, id: PaneId, content: PaneContent) {
        let pane = Pane { id, content, title: format!("pane {id}"), cwd: "/".into(), agent: None, exited: None };
        state.panes.insert(id, pane);
    }

    #[test]
    fn another_window_has_a_tab_of_its_own_and_closes_with_it() {
        let mut desk = Desk::new();
        assert_eq!(desk.tabs(), [11]);
        desk.press("cmd-n");
        assert_eq!((desk.tabs()[0], desk.windows().len()), (11, 2));
        let (own, pane) = (desk.tabs()[1], desk.state.last_id - 1);
        desk.activate(1);
        assert_eq!((desk.state.focused(), desk.users()), (Some(pane), 1));

        // What the user does goes by the window they are in.
        desk.activate(0);
        assert_eq!(desk.state.focused(), Some(110));
        desk.press("cmd-3");
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![12, own], Some(120)));

        // The daemon goes on to the next tab, which no window shows.
        desk.activate(1);
        desk.press("cmd-w");
        assert_eq!(desk.tabs(), [12]);
    }

    #[test]
    fn a_tab_is_in_one_window_and_the_user_goes_there() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        let own = desk.tabs()[1];

        // Around the session's tabs, but for the one in the other window.
        desk.press("ctrl-tab");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, 12], 1));
        desk.press("cmd-alt-2");
        assert_eq!(desk.tabs(), [11, 21]);
        // Back to where the window was, and not to where the other one is.
        desk.activate(0);
        desk.activate(1);
        desk.press("cmd-alt-1");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, 12], 1));

        desk.press("cmd-1");
        assert_eq!((desk.tabs(), desk.users(), desk.state.focused()), (vec![11, 12], 0, Some(110)));

        // Around the sessions too, but for one that only the other window shows.
        desk.press("cmd-alt-2");
        desk.activate(1);
        desk.press("cmd-alt-]");
        assert_eq!((desk.tabs(), desk.users()), (vec![21, 12], 1));
        desk.activate(0);
        desk.press("cmd-alt-1");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, 12], 0));

        // Its tab gone, a window shows another one of the session, and closes when there is none.
        desk.activate(1);
        desk.press("cmd-w");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, own], 1));
        desk.press("cmd-w");
        assert_eq!(desk.tabs(), [11]);
        // The last window stays, and goes on to what there is.
        desk.activate(0);
        desk.press("cmd-w");
        assert_eq!(desk.tabs(), [21]);
    }

    #[test]
    fn a_new_tab_shows_in_the_window_it_was_asked_for_in() {
        let mut desk = Desk::new();
        desk.press("cmd-d");
        let (window, pane) = (desk.windows()[0], desk.state.focused());
        // The user stays in the pane, which goes to another tab.
        desk.cx.dispatch_action(window, commands::PaneToTab);
        desk.settle();
        let first = desk.state.last_id;
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![first], pane));

        desk.press("cmd-n");
        desk.activate(1);
        desk.press("cmd-t");
        assert_eq!((desk.tabs(), desk.users()), (vec![first, desk.state.last_id], 1));
    }

    #[test]
    fn a_state_from_before_the_user_went_somewhere_does_not_take_them_back() {
        let mut desk = Desk::new();
        let window = desk.windows()[0];
        desk.cx.simulate_keystrokes(window, "cmd-2");
        assert_eq!(desk.tabs(), [12]);
        desk.tell();
        desk.cx.run_until_parked();
        assert_eq!(desk.tabs(), [12]);
        desk.settle();
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![12], Some(120)));
    }

    #[test]
    fn what_an_agent_opens_in_a_window_leaves_the_user_in_theirs() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        let (tabs, pane) = (desk.tabs(), desk.state.focused());
        desk.change(|state| {
            add_pane(state, 111, PaneContent::Debug);
            state.put_beside(110, Side::Right, 111).unwrap().active_pane = 111;
            state.focus(111).unwrap();
        });
        assert_eq!((desk.tabs(), desk.users(), desk.state.focused()), (tabs, 1, pane));
        assert_eq!(desk.within(0, |it, _, cx| it.pane(cx)), Some(111));

        // One that no window shows comes to the one the user is in, as with a single window.
        desk.change(|state| state.focus(210).unwrap());
        assert_eq!((desk.tabs(), desk.users()), (vec![11, 21], 1));

        // A session goes with the window that showed it.
        desk.change(|state| {
            state.remove_session(1);
            state.panes.retain(|pane, _| *pane == 210);
        });
        assert_eq!(desk.tabs(), [21]);
    }

    #[test]
    fn text_that_is_not_saved_goes_from_window_to_window() {
        let folder = tempfile::tempdir().unwrap();
        let (one, two) = (folder.path().join("one.txt"), folder.path().join("two.txt"));
        std::fs::write(&one, "one\n").unwrap();
        std::fs::write(&two, "two\n").unwrap();
        let mut desk = Desk::new();
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = PaneContent::Editor { path: one.clone() });
        desk.press("cmd-2");
        let show = |desk: &mut Desk, window, path: &Path| {
            let editor = desk.editor(window, 120);
            desk.within(window, |_, window, cx| editor.update(cx, |editor, cx| editor.show(path, window, cx)));
        };
        show(&mut desk, 0, &two);
        // The user and an agent change the same line, so nothing is saved without a word from the user.
        let write = |desk: &mut Desk, window, text: &'static str| {
            let editor = desk.editor(window, 120);
            desk.within(window, |_, window, cx| editor.update(cx, |editor, cx| editor.write(text, window, cx)));
        };
        write(&mut desk, 0, "mine\n");
        std::fs::write(&two, "theirs\n").unwrap();

        desk.press("cmd-1 cmd-n");
        desk.activate(1);
        desk.press("cmd-3");
        assert!(!desk.within(0, |it, _, _| it.has(120)) && desk.within(1, |it, _, _| it.has(120)));
        let has = |desk: &mut Desk, window| {
            let editor = desk.editor(window, 120);
            desk.within(window, |_, _, cx| editor.read(cx).texts(cx))
        };
        let expected = [(one, "one\n".to_owned(), false), (two.clone(), "mine\n".to_owned(), true)];
        assert_eq!(has(&mut desk, 1), expected);

        // Closing a window asks nothing, since the text goes on in the other one.
        let window = desk.windows()[1];
        desk.act_as(|cx| close(window, cx));
        assert_eq!((desk.tabs(), has(&mut desk, 0)), (vec![11], expected.to_vec()));
        assert_eq!(std::fs::read_to_string(two).unwrap(), "theirs\n");
        // Quitting would lose it.
        desk.activate(0);
        desk.press("cmd-q");
        assert!(desk.within(0, |_, window, cx| window.has_active_dialog(cx)));
    }
}
