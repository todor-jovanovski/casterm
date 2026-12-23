//! The window's root: it shows the daemon's active tab and turns commands into requests.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use casterm_proto::request::{Kind, NewAgent as StartAgent, Open, Step};
use casterm_proto::{Event, PaneId, Request, Side, TabId, paths};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use super::commands::*;
use super::config::{self, Config};
use super::hub::{Hub, HubEvent, ask, ask_for_text, request, state};
use super::palette::{Mode, Palette};
use super::remote::Pairing;
use super::text_scale::TextScale;
use super::theme::{self, ActiveTones};
use super::tiles::{Resizing, SplitBounds};
use crate::panes::PaneView;
use crate::panes::browser::BrowserPane;
use crate::panes::editor::EditorPane;
use crate::ui::ask_which;

pub struct Workspace {
    views: HashMap<PaneId, PaneView>,
    /// Tell the daemon where the user is, as a pane gets the focus.
    focus_watches: HashMap<PaneId, Subscription>,
    pub palette: Option<Entity<Palette>>,
    pub pairing: Option<Pairing>,
    pub sidebar: bool,
    pub resizing: Option<Resizing>,
    pub splits: SplitBounds,
    pub drop_side: Option<(PaneId, Side)>,
    /// The pane the window's focus last followed the daemon's to.
    focused: Option<PaneId>,
    focus: FocusHandle,
    /// The folder the window was opened on, until the daemon has it.
    folder: Option<PathBuf>,
    /// Advances while agents work, for their spinners.
    pub tick: usize,
    ticking: bool,
    /// What the debugger ran and where it stopped, as last told.
    debugged: Option<String>,
    stopped_at: Option<(PathBuf, u32)>,
    _subscriptions: [Subscription; 5],
}

const SPIN: Duration = Duration::from_millis(120);

impl Workspace {
    pub fn new(folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (hub, focus) = (Hub::of(cx), cx.focus_handle());
        let subscriptions = [
            cx.subscribe_in(&hub, window, Self::told),
            cx.observe(&hub, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(&cx.global::<Config>().clone(), Some(window), cx);
            }),
            // Nobody types into the window itself.
            cx.on_focus(&focus, window, Self::focus_pane),
            cx.on_focus_lost(window, Self::focus_pane),
        ];
        Self {
            views: HashMap::new(),
            focus_watches: HashMap::new(),
            palette: None,
            pairing: None,
            sidebar: true,
            resizing: None,
            splits: SplitBounds::default(),
            drop_side: None,
            focused: None,
            focus,
            folder,
            tick: 0,
            ticking: false,
            debugged: None,
            stopped_at: None,
            _subscriptions: subscriptions,
        }
    }

    fn told(&mut self, _: &Entity<Hub>, event: &HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HubEvent::Failed(error) => {
                window.push_notification((NotificationType::Error, SharedString::from(error.clone())), cx);
            }
            HubEvent::Outdated => {
                let this = cx.weak_entity();
                let note = Notification::new()
                    .title("Casterm is another version now")
                    .message("Click here to start the window again. Every program keeps running.")
                    .autohide(false);
                let note = note.on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.leave(window, cx, App::restart));
                });
                window.push_notification(note, cx);
            }
            HubEvent::State => self.state_changed(window, cx),
            HubEvent::Daemon(Event::Clipboard { text }) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            }
            HubEvent::Daemon(Event::Notification { pane, title, body }) => {
                let note = Notification::new().title(title.clone()).message(body.clone());
                // In another app, the user sees only what the system shows.
                let note = if window.is_window_active() { note } else { note.system() };
                let pane = *pane;
                let note = note.on_click(move |_, _, cx| {
                    if let Some(pane) = pane {
                        request(Request::Focus { pane }, cx);
                    }
                });
                window.push_notification(note, cx);
            }
            HubEvent::Daemon(Event::Ask { id, request }) => self.answer(*id, request, window, cx),
            HubEvent::Daemon(Event::Debugger(_)) => self.debugger_changed(cx),
            HubEvent::Daemon(_) | HubEvent::Connected => {}
            HubEvent::Choose { title, places } => {
                self.show_palette(Mode::Places { title, places: places.clone() }, window, cx);
            }
            HubEvent::AskText { title, text, act } => {
                let mode = Mode::Text { title: title.clone(), text: text.clone(), act: act.clone() };
                self.show_palette(mode, window, cx);
            }
        }
    }

    /// Answers what the daemon can only ask a window: about the page in a browser pane.
    fn answer(&mut self, id: u64, asked: &Request, window: &mut Window, cx: &mut Context<Self>) {
        let (Request::BrowserRead { pane } | Request::BrowserAct { pane, .. } | Request::BrowserEval { pane, .. }) =
            asked
        else {
            return;
        };
        let state = state(cx);
        let is_browser = |id: &PaneId| state.panes.get(id).is_some_and(|pane| pane.content.kind() == Kind::Browser);
        // The one asked for, or the one in the session of who asks.
        let session = pane.and_then(|pane| state.place(pane)).map_or(state.active_session, |(session, _)| session);
        let near = state.session(session).map(|session| session.panes()).unwrap_or_default();
        let pane = pane.iter().copied().chain(near).find(is_browser);
        let view = pane.and_then(|pane| self.pane_view(pane, window, cx)).and_then(|view| view.as_a::<BrowserPane>());
        let answer = match view {
            Some(browser) => browser.update(cx, |browser, cx| browser.answer(asked.clone(), cx)),
            None => Task::ready(Err("this session has no browser pane; open one with `casterm open <address>`".into())),
        };
        cx.spawn(async move |_, cx| {
            let result = answer.await;
            cx.update(|cx| request(Request::Answer { id, result }, cx));
        })
        .detach();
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
    fn debugger_changed(&mut self, cx: &mut Context<Self>) {
        let (state, debugger) = (state(cx), Hub::of(cx).read(cx).debugger.clone());
        let starts = debugger.run.is_some() && self.debugged != debugger.run;
        if starts && self.pane_of(Kind::Debug, cx).is_none() {
            let open = Open { kind: Some(Kind::Debug), background: true, ..Open::default() };
            request(Request::Split { pane: state.focused(), side: Side::Down, open }, cx);
        }
        self.debugged.clone_from(&debugger.run);
        let stopped = debugger.frames.first().and_then(|frame| Some((frame.path.clone()?, frame.line)));
        if let Some((path, line)) = stopped.as_ref().filter(|_| stopped != self.stopped_at) {
            request(Request::open(path, Some(*line), state.focused()), cx);
        }
        self.stopped_at = stopped;
    }

    fn state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = state(cx);
        let home = || state.sessions.is_empty().then(paths::user_home);
        if let Some(folder) = self.folder.take().or_else(home) {
            request(Request::open_session(folder), cx);
        }
        self.views.retain(|id, view| {
            let stays = state.panes.contains_key(id);
            // Whoever closed it, what the user typed last is kept.
            if let Some(editor) = view.as_a::<EditorPane>().filter(|_| !stays) {
                editor.update(cx, |editor, cx| drop(editor.save_all(window, cx)));
            }
            stays
        });
        self.focus_watches.retain(|id, _| state.panes.contains_key(id));
        if state.is_busy() && !self.ticking {
            self.spin(cx);
        }
        self.follow_focus(window, cx);
        cx.notify();
    }

    /// Puts the window's focus where the daemon says the user is.
    fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = state(cx).focused();
        if focused == self.focused || self.palette.is_some() {
            return;
        }
        if let Some(view) = focused.and_then(|pane| self.pane_view(pane, window, cx)) {
            self.focused = focused;
            view.focus.focus(window, cx);
        }
    }

    /// Gives the keyboard back to the pane the user is in.
    fn focus_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = None;
        self.follow_focus(window, cx);
    }

    /// Advances the spinners while any agent works, and stops with the last one.
    fn spin(&mut self, cx: &mut Context<Self>) {
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SPIN).await;
                let goes_on = this.update(cx, |this, cx| {
                    this.tick = this.tick.wrapping_add(1);
                    this.ticking = state(cx).is_busy();
                    cx.notify();
                    this.ticking
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// A pane's view, made as it is first shown.
    pub fn pane_view(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) -> Option<PaneView> {
        let state = state(cx);
        let pane = state.panes.get(&id)?;
        if let Some(view) = self.views.get_mut(&id) {
            view.update(pane, window, cx);
            return Some(view.clone());
        }
        let view = PaneView::new(pane, window, cx);
        // A click in a pane, or anything else that focuses it, tells the daemon where the user is.
        let watch = cx.on_focus_in(&view.focus, window, move |this, _, cx| {
            this.focused = Some(id);
            if super::hub::state(cx).focused() != Some(id) {
                request(Request::Focus { pane: id }, cx);
            }
        });
        self.focus_watches.insert(id, watch);
        self.views.insert(id, view.clone());
        Some(view)
    }

    pub fn show_palette(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let palette = cx.new(|cx| Palette::new(mode, window, cx));
        cx.subscribe_in(&palette, window, |this, _, _: &DismissEvent, window, cx| {
            this.palette = None;
            this.focus_pane(window, cx);
            cx.notify();
        })
        .detach();
        self.palette = Some(palette);
        cx.notify();
    }

    fn split(&self, side: Side, cx: &mut Context<Self>) {
        request(Request::Split { pane: state(cx).focused(), side, open: Open::default() }, cx);
    }

    fn focus_beside(&self, side: Side, cx: &mut Context<Self>) {
        let state = state(cx);
        let Some(pane) = state.focused() else { return };
        let tab = state.place(pane).and_then(|(_, tab)| state.tab(tab));
        if let Some(pane) = tab.and_then(|tab| tab.layout.neighbour(pane, side)) {
            request(Request::Focus { pane }, cx);
        }
    }

    /// Goes to the tab some steps away in the session, around its ends.
    fn step_tab(&self, by: isize, cx: &mut Context<Self>) {
        let state = state(cx);
        let Some(session) = state.active() else { return };
        let at = session.tabs.iter().position(|tab| tab.id == session.active_tab).unwrap_or(0);
        self.go_to_tab((at as isize + by).rem_euclid(session.tabs.len().max(1) as isize) as usize, cx);
    }

    fn go_to_tab(&self, place: usize, cx: &mut Context<Self>) {
        let state = state(cx);
        if let Some(tab) = state.active().and_then(|session| session.tabs.get(place)) {
            request(Request::Focus { pane: tab.active_pane }, cx);
        }
    }

    fn step_session(&self, by: isize, cx: &mut Context<Self>) {
        let state = state(cx);
        let at = state.sessions.iter().position(|session| session.id == state.active_session).unwrap_or(0);
        self.go_to_session((at as isize + by).rem_euclid(state.sessions.len().max(1) as isize) as usize, cx);
    }

    pub fn go_to_session(&self, place: usize, cx: &mut Context<Self>) {
        let state = state(cx);
        let session = state.sessions.get(place);
        if let Some(tab) = session.and_then(|session| session.tab(session.active_tab)) {
            request(Request::Focus { pane: tab.active_pane }, cx);
        }
    }

    pub fn go_to_waiting(&self, cx: &mut Context<Self>) {
        let state = state(cx);
        let here = state.focused();
        if let Some(pane) = state.waiting().into_iter().find(|pane| Some(*pane) != here) {
            request(Request::Focus { pane }, cx);
        }
    }

    /// The session's pane of a kind.
    fn pane_of(&self, kind: Kind, cx: &App) -> Option<PaneId> {
        let state = state(cx);
        state.active()?.panes().into_iter().find(|id| state.panes[id].content.kind() == kind)
    }

    /// Opens a tool of the project beside the user, goes to the one the session has, or closes it when they are in it.
    pub fn open_tool(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let here = state(cx).focused();
        match self.pane_of(kind, cx) {
            Some(pane) if Some(pane) == here => self.close(Request::Close { pane: here }, window, cx),
            Some(pane) => request(Request::Focus { pane }, cx),
            None => {
                let open = Open { kind: Some(kind), ..Open::default() };
                request(Request::Split { pane: here, side: Side::Right, open }, cx);
            }
        }
    }

    fn with_active_tab(&self, cx: &mut Context<Self>, wanted: impl FnOnce(TabId) -> Request) {
        if let Some(tab) = state(cx).active().map(|session| session.active_tab) {
            request(wanted(tab), cx);
        }
    }

    /// Closes a pane, a tab or a session, once the user has said what becomes of text in it that cannot be saved.
    pub fn close(&mut self, closing: Request, window: &mut Window, cx: &mut Context<Self>) {
        let state = state(cx);
        let panes = match &closing {
            Request::Close { pane } => pane.iter().copied().collect(),
            Request::CloseTab { tab } => state.tab(*tab).map(|tab| tab.layout.panes()).unwrap_or_default(),
            Request::CloseSession { session } => state.session(*session).map(|it| it.panes()).unwrap_or_default(),
            _ => Vec::new(),
        };
        self.once_settled(&panes, window, cx, move |cx| request(closing, cx));
    }

    /// Quits. The daemon keeps every program running.
    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, |cx| cx.quit());
    }

    /// Quits, and ends the daemon with every program in it once the user has said so.
    pub fn quit_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = "What runs in your terminals ends, agents included. When you open Casterm again, your sessions come \
                      back and agents pick up their conversations.";
        let answer = ask_which("End every program and quit?".into(), detail, &["End them and quit"], window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.is_some() {
                let _ = this.update_in(cx, |this, window, cx| this.leave(window, cx, end_daemon));
            }
        })
        .detach();
    }

    /// Quits or restarts, once the user has said what becomes of text that cannot be saved.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>, act: fn(&mut App)) {
        let panes: Vec<PaneId> = self.views.keys().copied().collect();
        self.once_settled(&panes, window, cx, act);
    }

    fn once_settled(
        &mut self,
        panes: &[PaneId],
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut App) + 'static,
    ) {
        let editors = panes.iter().filter_map(|pane| self.views.get(pane)?.as_a::<EditorPane>());
        let mut unsaved = Vec::new();
        let editors: Vec<_> = editors
            .filter(|editor| {
                let left = editor.update(cx, |editor, cx| editor.save_all(window, cx));
                unsaved.extend_from_slice(&left);
                !left.is_empty()
            })
            .collect();
        if unsaved.is_empty() {
            return act(cx);
        }
        let answer = crate::panes::editor::ask_to_save(&unsaved.join(", "), window, cx);
        cx.spawn(async move |_, cx| {
            let Some(save) = answer.await else { return };
            cx.update(|cx| {
                if !save || editors.iter().all(|editor| editor.update(cx, |editor, cx| editor.save_anyway(cx))) {
                    act(cx);
                }
            });
        })
        .detach();
    }

    /// Registers what each command does; the panes' own are registered in the panes.
    fn with_commands(&self, root: Div, cx: &mut Context<Self>) -> Div {
        macro_rules! on {
            ($root:ident, $($action:ident => |$this:ident, $window:ident, $cx:ident| $body:expr;)*) => {
                $root$(.on_action(cx.listener(|$this, _: &$action, $window, $cx| { $body; })))*
            };
        }
        on! { root,
            ShowPalette => |this, window, cx| this.show_palette(Mode::Everything, window, cx);
            GoToFile => |this, window, cx| this.show_palette(Mode::Files, window, cx);
            FindInFiles => |this, window, cx| this.show_palette(Mode::Lines, window, cx);
            Cast => |this, window, cx| this.show_palette(Mode::Cast, window, cx);
            OpenFolder => |this, window, cx| this.show_palette(Mode::Folders, window, cx);
            Run => |this, window, cx| this.show_palette(Mode::Runs { debug: false }, window, cx);
            DebugRun => |this, window, cx| this.show_palette(Mode::Runs { debug: true }, window, cx);
            ChooseTheme => |this, window, cx| this.show_palette(Mode::Themes, window, cx);
            RenameTab => |_this, _window, cx| rename_tab(cx);
            RenameSession => |_this, _window, cx| rename_session(cx);

            NewTerminal => |_this, _window, cx| {
                let pane = state(cx).focused();
                request(Request::NewTab { session: None, name: None, pane, open: Open::default() }, cx)
            };
            NewAgent => |_this, _window, cx| request(Request::NewAgent(StartAgent::default()), cx);
            SplitRight => |this, _window, cx| this.split(Side::Right, cx);
            SplitDown => |this, _window, cx| this.split(Side::Down, cx);
            ClosePane => |this, window, cx| {
                let pane = state(cx).focused();
                this.close(Request::Close { pane }, window, cx)
            };
            CloseTab => |this, window, cx| if let Some(tab) = state(cx).active().map(|session| session.active_tab) {
                this.close(Request::CloseTab { tab }, window, cx)
            };
            CloseSession => |this, window, cx| if let Some(session) = state(cx).active().map(|session| session.id) {
                this.close(Request::CloseSession { session }, window, cx)
            };
            ZoomPane => |_this, _window, cx| request(Request::Zoom { pane: None }, cx);
            BalancePanes => |this, _window, cx| this.with_active_tab(cx, |tab| Request::Balance { tab });
            PaneToTab => |_this, _window, cx| if let Some(pane) = state(cx).focused() {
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
            ToggleSidebar => |this, _window, cx| { this.sidebar = !this.sidebar; cx.notify() };

            OpenGit => |this, window, cx| this.open_tool(Kind::Git, window, cx);
            OpenFiles => |this, window, cx| this.open_tool(Kind::Files, window, cx);
            OpenBoard => |this, window, cx| this.open_tool(Kind::Board, window, cx);
            OpenNotes => |this, window, cx| this.open_tool(Kind::Notes, window, cx);
            OpenCanvas => |this, window, cx| this.open_tool(Kind::Canvas, window, cx);
            OpenBrowser => |this, window, cx| this.open_tool(Kind::Browser, window, cx);
            OpenDebugger => |this, window, cx| this.open_tool(Kind::Debug, window, cx);
            DebugContinue => |_this, _window, cx| request(Request::Debug { step: Step::Continue }, cx);
            DebugOver => |_this, _window, cx| request(Request::Debug { step: Step::Over }, cx);
            DebugInto => |_this, _window, cx| request(Request::Debug { step: Step::Into }, cx);
            DebugOut => |_this, _window, cx| request(Request::Debug { step: Step::Out }, cx);
            DebugStop => |_this, _window, cx| request(Request::Debug { step: Step::Stop }, cx);

            BiggerText => |_this, _window, cx| TextScale::change(1, cx);
            SmallerText => |_this, _window, cx| TextScale::change(-1, cx);
            ResetText => |_this, _window, cx| TextScale::reset(cx);
            ToggleRemote => |this, _window, cx| this.show_remote(cx);
            Settings => |_this, _window, cx| open_settings(cx);
            Minimize => |_this, window, _cx| window.minimize_window();
            ZoomWindow => |_this, window, _cx| window.zoom_window();
        }
        .on_action(cx.listener(|this, action: &GoToTab, _, cx| this.go_to_tab(action.0, cx)))
        .on_action(cx.listener(|this, action: &GoToSession, _, cx| this.go_to_session(action.0, cx)))
    }
}

pub fn rename_tab(cx: &mut App) {
    let state = state(cx);
    let Some(tab) = state.active().and_then(|session| session.tab(session.active_tab)) else { return };
    let id = tab.id;
    let title = "The tab's name; empty to name it after its pane";
    ask_for_text(title, tab.name.clone().unwrap_or_default(), cx, move |name, _, cx| {
        request(Request::RenameTab { tab: id, name: Some(name) }, cx);
    });
}

fn rename_session(cx: &mut App) {
    let state = state(cx);
    let Some(session) = state.active() else { return };
    let id = session.id;
    ask_for_text("The session's name", session.name.clone(), cx, move |name, _, cx| {
        if !name.is_empty() {
            request(Request::RenameSession { session: id, name }, cx);
        }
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

fn open_settings(cx: &mut App) {
    let path = paths::config();
    if !path.exists()
        && let Err(error) = paths::write(&path, config::TEMPLATE)
    {
        return super::hub::fail(format!("The settings cannot be made: {error}"), cx);
    }
    let beside = state(cx).focused();
    request(Request::open(&path, None, beside), cx);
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
        let tab = state.active().and_then(|session| session.tab(session.active_tab));
        let shown = tab.map(|tab| tab.zoomed.map_or_else(|| tab.layout.panes(), |pane| vec![pane]));
        self.show_browsers(&shown.unwrap_or_default(), cx);
        let tiles = tab.map(|tab| self.render_tiles(tab, window, cx));
        let sidebar = self.sidebar.then(|| self.render_sidebar(cx).into_any_element());
        let tab_bar = self.render_tab_bar(window, cx).into_any_element();
        let status_bar = self.render_status_bar(cx).into_any_element();
        // A click beside the panes leaves the keyboard where it is.
        let root = div().on_any_mouse_down(|_, window, _| window.prevent_default());
        let root = root.track_focus(&self.focus).key_context("Workspace");
        self.with_commands(root, cx)
            .size_full()
            .relative()
            .bg(cx.tones().base)
            .text_color(cx.theme().foreground)
            .text_size(cx.theme().font_size)
            .child(
                h_flex().size_full().items_start().children(sidebar).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(tab_bar)
                        .child(div().flex_1().min_h_0().children(tiles))
                        .child(status_bar),
                ),
            )
            // Deferred, so they are drawn over web pages too.
            .children(self.render_remote(cx).map(|card| deferred(card).with_priority(1)))
            .children(self.palette.clone().map(|palette| deferred(palette).with_priority(1)))
    }
}
