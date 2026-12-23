//! The window's root: it shows the daemon's active tab and turns commands into requests.

use std::collections::HashMap;
use std::path::PathBuf;

use casterm_proto::request::{Kind, Open, Step};
use casterm_proto::{Event, PaneId, Request, Side};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use super::commands::*;
use super::hub::{Hub, HubEvent};
use super::palette::{self, Mode};
use super::remote::Pairing;
use super::text_scale::TextScale;
use super::theme::ActiveTones;
use super::tiles::{Resizing, SplitBounds};
use crate::panes::PaneView;

pub struct Workspace {
    pub hub: Entity<Hub>,
    views: HashMap<PaneId, PaneView>,
    pub palette: Option<Entity<palette::Palette>>,
    pub pairing: Option<Pairing>,
    pub sidebar: bool,
    pub resizing: Option<Resizing>,
    pub splits: SplitBounds,
    pub drop_side: Option<(PaneId, Side)>,
    /// The pane the window's focus last followed the daemon's to.
    focused: Option<PaneId>,
    focus: FocusHandle,
    folder: Option<PathBuf>,
    /// Advances while agents work, for their spinners.
    pub tick: usize,
    ticking: bool,
    focus_watches: HashMap<PaneId, Subscription>,
    /// What the debugger ran and where it stopped, as last told.
    debugged: Option<String>,
    stopped_at: Option<(PathBuf, u32)>,
    _subscriptions: Vec<Subscription>,
}

const SPIN: std::time::Duration = std::time::Duration::from_millis(120);

impl Workspace {
    pub fn new(hub: Entity<Hub>, folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.subscribe_in(&hub, window, Self::told),
            cx.observe(&hub, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |this, window, cx| {
                let config = cx.global::<super::config::Config>().clone();
                super::theme::apply(&config, Some(window), &this.hub, cx);
            }),
        ];
        Self {
            hub,
            views: HashMap::new(),
            palette: None,
            pairing: None,
            sidebar: true,
            resizing: None,
            splits: SplitBounds::default(),
            drop_side: None,
            focused: None,
            focus: cx.focus_handle(),
            folder,
            tick: 0,
            ticking: false,
            focus_watches: HashMap::new(),
            debugged: None,
            stopped_at: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn request(&self, request: Request, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
    }

    fn told(&mut self, _: &Entity<Hub>, event: &HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HubEvent::Failed(error) => {
                window.push_notification((NotificationType::Error, SharedString::from(error.clone())), cx);
            }
            HubEvent::Daemon(Event::State(_)) => self.state_changed(window, cx),
            HubEvent::Daemon(Event::Clipboard { text }) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            }
            HubEvent::Daemon(Event::Notification { pane, title, body }) => {
                self.notify_user(*pane, title, body, window, cx);
            }
            HubEvent::Daemon(Event::Ask { id, request }) => self.answer(*id, request, window, cx),
            HubEvent::Daemon(Event::Debugger(state)) => self.debugger_changed(state, cx),
            HubEvent::Daemon(_) => {}
            HubEvent::Choose { title, places } => {
                self.show_palette(Mode::Places { title, places: places.clone() }, window, cx);
            }
            HubEvent::AskText { title, text, act } => {
                self.show_palette(
                    Mode::Text { title: title.clone(), text: text.clone(), act: act.clone() },
                    window,
                    cx,
                );
            }
        }
    }

    /// Answers what the daemon can only ask a window: about the page in a browser pane.
    fn answer(&mut self, id: u64, request: &Request, window: &mut Window, cx: &mut Context<Self>) {
        let (Request::BrowserRead { pane } | Request::BrowserAct { pane, .. } | Request::BrowserEval { pane, .. }) =
            request
        else {
            return;
        };
        let state = &self.hub.read(cx).state;
        let is_browser = |id: &PaneId| {
            matches!(state.panes.get(id).map(|pane| &pane.content), Some(casterm_proto::PaneContent::Browser { .. }))
        };
        let near = state.active().map(|session| session.panes()).unwrap_or_default();
        let pane = pane.or_else(|| near.into_iter().chain(state.panes.keys().copied()).find(is_browser));
        let view = pane.and_then(|pane| self.pane_view(pane, window, cx)).and_then(|view| view.browser);
        let answer = match view {
            Some(browser) => browser.update(cx, |browser, cx| browser.answer(request, cx)),
            None => Task::ready(Err("no browser pane is open; open one with `casterm open <address>`".into())),
        };
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| this.request(Request::Answer { id, result }, cx));
        })
        .detach();
    }

    /// Shows the web views of the tab that shows, and hides the others, which are the system's to draw.
    fn show_browsers(&self, shown: &[PaneId], cx: &mut Context<Self>) {
        for (id, browser) in self.views.iter().filter_map(|(id, view)| Some((id, view.browser.clone()?))) {
            browser.update(cx, |browser, cx| browser.set_visible(shown.contains(id), cx));
        }
    }

    /// Shows the debugger as a program starts under it, and the line where it stops.
    fn debugger_changed(&mut self, debugger: &casterm_proto::request::DebuggerState, cx: &mut Context<Self>) {
        let state = &self.hub.read(cx).state;
        let shown = state.active().is_some_and(|session| {
            session.panes().iter().any(|id| state.panes[id].content == casterm_proto::PaneContent::Debug)
        });
        if debugger.run.is_some() && self.debugged != debugger.run && !shown {
            let open = Open { kind: Some(Kind::Debug), background: true, ..Open::default() };
            self.request(Request::Split { pane: state.focused(), side: Side::Down, open }, cx);
        }
        self.debugged.clone_from(&debugger.run);
        let stopped = debugger.frames.first().and_then(|frame| Some((frame.path.clone()?, frame.line)));
        if stopped != self.stopped_at {
            self.stopped_at = stopped.clone();
            if let Some((path, line)) = stopped {
                let target = path.to_string_lossy().into_owned();
                self.request(Request::Open { target, line: Some(line), pane: self.active_pane(cx), cwd: None }, cx);
            }
        }
    }

    fn state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.hub.read(cx).state;
        if let Some(folder) = self.folder.take() {
            self.request(Request::OpenSession { path: folder, name: None, command: Vec::new() }, cx);
        } else if state.sessions.is_empty() {
            self.request(
                Request::OpenSession { path: casterm_proto::paths::user_home(), name: None, command: Vec::new() },
                cx,
            );
        }
        let state = &self.hub.read(cx).state;
        self.views.retain(|id, _| state.panes.contains_key(id));
        self.focus_watches.retain(|id, _| state.panes.contains_key(id));
        let works = state
            .panes
            .values()
            .any(|pane| pane.agent.as_ref().is_some_and(|agent| agent.state == casterm_proto::AgentState::Working));
        if works && !self.ticking {
            self.spin(cx);
        }
        self.follow_focus(window, cx);
        cx.notify();
    }

    /// Puts the window's focus where the daemon says the user is.
    fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.hub.read(cx).state.focused();
        if focused == self.focused || self.palette.is_some() {
            return;
        }
        let Some(pane) = focused else { return };
        if let Some(view) = self.pane_view(pane, window, cx) {
            self.focused = focused;
            view.focus.focus(window, cx);
        }
    }

    /// Advances the spinners while any agent works, and stops with the last one.
    fn spin(&mut self, cx: &mut Context<Self>) {
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SPIN).await;
                let goes_on = this.update(cx, |this, cx| {
                    this.tick = this.tick.wrapping_add(1);
                    this.ticking = this.hub.read(cx).state.panes.values().any(|pane| {
                        pane.agent.as_ref().is_some_and(|agent| agent.state == casterm_proto::AgentState::Working)
                    });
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

    fn notify_user(
        &mut self,
        pane: Option<PaneId>,
        title: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() {
            crate::system::notify(title, body, cx);
            return;
        }
        let hub = self.hub.clone();
        let note = Notification::new()
            .title(SharedString::from(title.to_owned()))
            .message(SharedString::from(body.to_owned()));
        window.push_notification(
            note.on_click(move |_, _, cx| {
                if let Some(pane) = pane {
                    hub.update(cx, |hub, cx| hub.request(Request::Focus { pane }, cx));
                }
            }),
            cx,
        );
    }

    /// A pane's view, made as it is first shown.
    pub fn pane_view(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) -> Option<PaneView> {
        let pane = self.hub.read(cx).state.panes.get(&id)?.clone();
        let hub = self.hub.clone();
        match self.views.get_mut(&id) {
            Some(view) => {
                view.update(&pane, &hub, window, cx);
                Some(view.clone())
            }
            None => {
                let view = PaneView::new(&pane, &hub, window, cx);
                // A click in a pane, or anything else that focuses it, tells the daemon where the user is.
                let watch = cx.on_focus_in(&view.focus, window, move |this, _, cx| {
                    this.focused = Some(id);
                    if this.hub.read(cx).state.focused() != Some(id) {
                        this.request(Request::Focus { pane: id }, cx);
                    }
                });
                self.focus_watches.insert(id, watch);
                self.views.insert(id, view.clone());
                Some(view)
            }
        }
    }

    pub fn show_palette(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let palette = cx.new(|cx| palette::Palette::new(mode, hub, window, cx));
        cx.subscribe_in(&palette, window, |this, _, _: &DismissEvent, window, cx| this.close_palette(window, cx))
            .detach();
        self.palette = Some(palette);
        cx.notify();
    }

    pub fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.focused = None;
            self.follow_focus(window, cx);
            cx.notify();
        }
    }

    fn active_pane(&self, cx: &App) -> Option<PaneId> {
        self.hub.read(cx).state.focused()
    }

    fn split(&self, side: Side, cx: &mut Context<Self>) {
        self.request(Request::Split { pane: self.active_pane(cx), side, open: Open::default() }, cx);
    }

    fn focus_beside(&self, side: Side, cx: &mut Context<Self>) {
        let state = &self.hub.read(cx).state;
        let Some(pane) = state.focused() else { return };
        let tab = state.place(pane).and_then(|(_, tab)| state.tab(tab));
        if let Some(pane) = tab.and_then(|tab| tab.layout.neighbour(pane, side)) {
            self.request(Request::Focus { pane }, cx);
        }
    }

    /// Goes to the tab some steps away in the session, around its ends.
    fn step_tab(&self, by: isize, cx: &mut Context<Self>) {
        let Some(session) = self.hub.read(cx).state.active() else { return };
        let at = session.tabs.iter().position(|tab| tab.id == session.active_tab).unwrap_or(0);
        self.go_to_tab((at as isize + by).rem_euclid(session.tabs.len() as isize) as usize, cx);
    }

    fn go_to_tab(&self, place: usize, cx: &mut Context<Self>) {
        let session = self.hub.read(cx).state.active();
        if let Some(pane) = session.and_then(|session| session.tabs.get(place)).map(|tab| tab.active_pane) {
            self.request(Request::Focus { pane }, cx);
        }
    }

    fn step_session(&self, by: isize, cx: &mut Context<Self>) {
        let state = &self.hub.read(cx).state;
        let at = state.sessions.iter().position(|session| session.id == state.active_session).unwrap_or(0);
        self.go_to_session((at as isize + by).rem_euclid(state.sessions.len().max(1) as isize) as usize, cx);
    }

    pub fn go_to_session(&self, place: usize, cx: &mut Context<Self>) {
        let session = self.hub.read(cx).state.sessions.get(place);
        let tab = session.and_then(|session| session.tab(session.active_tab).or(session.tabs.first()));
        if let Some(pane) = tab.map(|tab| tab.active_pane) {
            self.request(Request::Focus { pane }, cx);
        }
    }

    pub fn go_to_waiting(&self, cx: &mut Context<Self>) {
        let state = &self.hub.read(cx).state;
        let here = state.focused();
        if let Some(pane) = state.waiting().into_iter().find(|pane| Some(*pane) != here) {
            self.request(Request::Focus { pane }, cx);
        }
    }

    /// Opens a tool of the project beside the user, or goes to the one the session has.
    pub fn open_tool(&self, kind: Kind, cx: &mut Context<Self>) {
        let state = &self.hub.read(cx).state;
        let same = |content: &casterm_proto::PaneContent| {
            use casterm_proto::PaneContent as Content;
            matches!(
                (kind, content),
                (Kind::Files, Content::Files)
                    | (Kind::Git, Content::Git)
                    | (Kind::Board, Content::Board { .. })
                    | (Kind::Notes, Content::Notes { .. })
                    | (Kind::Canvas, Content::Canvas { .. })
                    | (Kind::Browser, Content::Browser { .. })
                    | (Kind::Debug, Content::Debug)
            )
        };
        let open = state.active().and_then(|session| {
            session.panes().into_iter().find(|id| state.panes.get(id).is_some_and(|pane| same(&pane.content)))
        });
        match open {
            Some(pane) if Some(pane) == state.focused() => self.request(Request::Close { pane: Some(pane) }, cx),
            Some(pane) => self.request(Request::Focus { pane }, cx),
            None => {
                let open = Open { kind: Some(kind), ..Open::default() };
                self.request(Request::Split { pane: state.focused(), side: Side::Right, open }, cx);
            }
        }
    }

    fn debug(&self, step: Step, cx: &mut Context<Self>) {
        self.request(Request::Debug { step }, cx);
    }

    fn with_active_tab(&self, cx: &mut Context<Self>, request: impl FnOnce(casterm_proto::TabId) -> Request) {
        let state = &self.hub.read(cx).state;
        if let Some(tab) = state.active().map(|session| session.active_tab) {
            self.request(request(tab), cx);
        }
    }

    /// Registers what each command does; the panes' own are registered in the panes.
    fn with_commands(&self, root: Div, cx: &mut Context<Self>) -> Div {
        macro_rules! on {
            ($root:ident, $($action:ident => |$this:ident, $window:ident, $cx:ident| $body:expr;)*) => {
                $root$(.on_action(cx.listener(|$this, _: &$action, $window, $cx| { $body; })))*
            };
        }
        on! { root,
            Palette => |this, window, cx| this.show_palette(Mode::Everything, window, cx);
            GoToFile => |this, window, cx| this.show_palette(Mode::Files, window, cx);
            FindInFiles => |this, window, cx| this.show_palette(Mode::Lines, window, cx);
            Cast => |this, window, cx| this.show_palette(Mode::Cast, window, cx);
            OpenFolder => |this, window, cx| this.show_palette(Mode::Folders, window, cx);
            Run => |this, window, cx| this.show_palette(Mode::Runs { debug: false }, window, cx);
            DebugRun => |this, window, cx| this.show_palette(Mode::Runs { debug: true }, window, cx);
            ChooseTheme => |this, window, cx| this.show_palette(Mode::Themes, window, cx);
            RenameTab => |this, window, cx| this.rename_tab(window, cx);
            RenameSession => |this, window, cx| this.rename_session(window, cx);

            NewTerminal => |this, _window, cx| this.request(Request::NewTab {
                session: None, name: None, pane: this.active_pane(cx), open: Open::default(),
            }, cx);
            NewAgent => |this, _window, cx| this.request(Request::NewAgent {
                agent: None, prompt: None, cwd: None, worktree: None, background: false,
            }, cx);
            SplitRight => |this, _window, cx| this.split(Side::Right, cx);
            SplitDown => |this, _window, cx| this.split(Side::Down, cx);
            ClosePane => |this, _window, cx| this.request(Request::Close { pane: this.active_pane(cx) }, cx);
            CloseTab => |this, _window, cx| this.with_active_tab(cx, |tab| Request::CloseTab { tab });
            ZoomPane => |this, _window, cx| this.request(Request::Zoom { pane: this.active_pane(cx) }, cx);
            BalancePanes => |this, _window, cx| this.with_active_tab(cx, |tab| Request::Balance { tab });
            PaneToTab => |this, _window, cx| if let Some(pane) = this.active_pane(cx) {
                this.request(Request::PaneToTab { pane }, cx);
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
            CloseSession => |this, _window, cx| {
                let session = this.hub.read(cx).state.active_session;
                this.request(Request::CloseSession { session }, cx)
            };
            ToggleSidebar => |this, _window, cx| { this.sidebar = !this.sidebar; cx.notify() };

            OpenGit => |this, _window, cx| this.open_tool(Kind::Git, cx);
            OpenFiles => |this, _window, cx| this.open_tool(Kind::Files, cx);
            OpenBoard => |this, _window, cx| this.open_tool(Kind::Board, cx);
            OpenNotes => |this, _window, cx| this.open_tool(Kind::Notes, cx);
            OpenCanvas => |this, _window, cx| this.open_tool(Kind::Canvas, cx);
            OpenBrowser => |this, _window, cx| this.open_tool(Kind::Browser, cx);
            OpenDebugger => |this, _window, cx| this.open_tool(Kind::Debug, cx);
            DebugContinue => |this, _window, cx| this.debug(Step::Continue, cx);
            DebugOver => |this, _window, cx| this.debug(Step::Over, cx);
            DebugInto => |this, _window, cx| this.debug(Step::Into, cx);
            DebugOut => |this, _window, cx| this.debug(Step::Out, cx);
            DebugStop => |this, _window, cx| this.debug(Step::Stop, cx);

            BiggerText => |_this, _window, cx| TextScale::change(1, cx);
            SmallerText => |_this, _window, cx| TextScale::change(-1, cx);
            ResetText => |_this, _window, cx| TextScale::reset(cx);
            ToggleRemote => |this, _window, cx| this.show_remote(cx);
            Settings => |this, _window, cx| this.open_settings(cx);
            Minimize => |_this, window, _cx| window.minimize_window();
        }
        .on_action(cx.listener(|this, action: &GoToTab, _, cx| this.go_to_tab(action.0, cx)))
        .on_action(cx.listener(|this, action: &GoToSession, _, cx| this.go_to_session(action.0, cx)))
    }

    pub fn rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.hub.read(cx).state.active();
        let Some(tab) = session.and_then(|session| session.tab(session.active_tab)).cloned() else { return };
        let hub = self.hub.clone();
        let title = "The tab's name; empty to name it after its pane".to_owned();
        super::ask_for_text(title, tab.name.unwrap_or_default(), window, cx, move |name, _, cx| {
            let request = Request::RenameTab { tab: tab.id, name: Some(name) };
            hub.update(cx, |hub, cx| hub.request(request, cx));
        });
    }

    fn rename_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.hub.read(cx).state.active().cloned() else { return };
        let hub = self.hub.clone();
        super::ask_for_text("The session's name".into(), session.name, window, cx, move |name, _, cx| {
            if !name.is_empty() {
                let request = Request::RenameSession { session: session.id, name };
                hub.update(cx, |hub, cx| hub.request(request, cx));
            }
        });
    }

    fn open_settings(&self, cx: &mut Context<Self>) {
        let path = casterm_proto::paths::config();
        if !path.exists() {
            let _ = std::fs::write(&path, super::config::TEMPLATE);
        }
        let target = path.to_string_lossy().into_owned();
        self.request(Request::Open { target, line: None, pane: self.active_pane(cx), cwd: None }, cx);
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus(window, cx);
        let state = &self.hub.read(cx).state;
        let tab = state.active().and_then(|session| session.tab(session.active_tab)).cloned();
        let tiles = match &tab {
            Some(tab) => self.render_tiles(tab, window, cx),
            None => div().size_full().into_any_element(),
        };
        let shown = tab.as_ref().map(|tab| tab.zoomed.map_or_else(|| tab.layout.panes(), |pane| vec![pane]));
        self.show_browsers(&shown.unwrap_or_default(), cx);
        let sidebar = self.sidebar.then(|| self.render_sidebar(cx).into_any_element());
        let tab_bar = self.render_tab_bar(window, cx).into_any_element();
        let status_bar = self.render_status_bar(cx).into_any_element();
        let root = div().track_focus(&self.focus).key_context("Workspace");
        self.with_commands(root, cx)
            .size_full()
            .relative()
            .bg(cx.tones().base)
            .text_color(cx.theme().foreground)
            .text_size(super::interface_size(cx))
            .child(
                h_flex().size_full().items_start().children(sidebar).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(tab_bar)
                        .child(div().flex_1().min_h_0().child(tiles))
                        .child(status_bar),
                ),
            )
            // Deferred, so they are drawn over web pages too.
            .children(self.render_remote(cx).map(|card| deferred(card).with_priority(1)))
            .children(self.palette.clone().map(|palette| deferred(palette).with_priority(1)))
    }
}
