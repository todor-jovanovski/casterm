//! The window's side of the daemon: its state, kept current, and requests with their answers. Every view reaches it
//! through the functions here.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::io::BufRead;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::bail;
use casterm_proto::client::{Connection, exchange, write_line};
use casterm_proto::debugger::{DebuggerState, Program};
use casterm_proto::event::{Envelope, protocol};
use casterm_proto::{Event, PaneId, Reply, Request, State, paths};
use futures::channel::oneshot;
use gpui_kit::*;
use serde_json::Value;

use super::island::Note;
use super::windows;
use crate::search::Place;

pub struct Hub {
    pub state: Rc<State>,
    /// Whether the daemon has said yet what its state is.
    pub knows_state: bool,
    pub debugger: Rc<DebuggerState>,
    /// What each language server that is not ready does.
    pub servers: BTreeMap<String, ServerState>,
    /// A line to show in a file whose editor may still be opening.
    pub reveal: Option<(PathBuf, u32)>,
    /// Since when there is no daemon to talk to.
    lost_since: Option<Instant>,
    /// Where the user went last, and the request that says so, until the daemon has answered it.
    going: Option<(u64, PaneId)>,
    requests: flume::Sender<Envelope>,
    asked: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    last_id: u64,
    /// Takes what the daemon says; the connection lasts as long as this.
    receiving: Task<()>,
}

#[derive(Clone, Debug)]
pub struct ServerState {
    pub languages: Vec<String>,
    pub status: String,
    /// The command that installs it, when it is missing.
    pub install: Option<String>,
}

pub type TakesText = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub enum HubEvent {
    /// The daemon is there, or there again, and knows nothing yet of what the window holds.
    Connected,
    /// The state changed.
    State,
    /// What else the daemon tells.
    Daemon(Event),
    /// A program starts under the debugger, or stops at another line.
    Debugging {
        program: Program,
        starts: bool,
    },
    /// The user is to choose one of some places.
    Choose {
        title: &'static str,
        places: Vec<Place>,
    },
    /// The user is to type a line, which `act` takes.
    AskText {
        title: String,
        text: String,
        act: TakesText,
    },
    /// Something happened that the user did or should know.
    Told(Note),
    Failed(String),
    /// The daemon became another version, which this window may not understand.
    Outdated,
}

impl EventEmitter<HubEvent> for Hub {}

struct TheHub(Entity<Hub>);

impl Global for TheHub {}

/// The daemon's state as the window knows it.
pub fn state(cx: &App) -> Rc<State> {
    Hub::of(cx).read(cx).state.clone()
}

/// Asks the daemon to do something; a failure is shown to the user.
pub fn request(request: Request, cx: &mut App) {
    Hub::of(cx).update(cx, |hub, _| hub.send(request));
}

/// Asks the daemon for an answer.
pub fn ask(request: Request, cx: &mut App) -> impl Future<Output = Result<Value, String>> + use<> {
    let (asked, answer) = oneshot::channel();
    Hub::of(cx).update(cx, |hub, _| {
        let id = hub.send(request);
        hub.asked.insert(id, asked);
    });
    async move { answer.await.unwrap_or_else(|_| Err("the daemon went away".into())) }
}

/// Goes to a pane, as [`windows::go_to`] does with the window that shows it. The state has it at once, and the daemon
/// says the same a moment later.
pub fn focus(pane: PaneId, cx: &mut App) {
    Hub::of(cx).update(cx, |hub, cx| {
        hub.going = Some((hub.send(Request::Focus { pane }), pane));
        if hub.go() {
            cx.emit(HubEvent::State);
            cx.notify();
        }
    });
}

/// Tells the user what happened.
pub fn tell(note: Note, cx: &mut App) {
    emit(HubEvent::Told(note), cx);
}

/// Tells the user what went wrong.
pub fn fail(error: impl Display, cx: &mut App) {
    emit(HubEvent::Failed(error.to_string()), cx);
}

/// Lets the user choose one of some places, and goes there.
pub fn choose(title: &'static str, places: Vec<Place>, cx: &mut App) {
    emit(HubEvent::Choose { title, places }, cx);
}

/// Asks the user for a line of text over the window, and does something with it.
pub fn ask_for_text(
    title: impl Into<String>,
    text: impl Into<String>,
    cx: &mut App,
    act: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    emit(HubEvent::AskText { title: title.into(), text: text.into(), act: Rc::new(act) }, cx);
}

/// Types something into the prompt of the agent nearest to a pane, and goes there.
pub fn tell_agent_near(pane: PaneId, text: String, cx: &mut App) {
    match state(cx).agent_near(pane) {
        Some(agent) => {
            request(Request::Send { pane: agent, text, enter: false }, cx);
            windows::go_to(agent, cx);
        }
        None => fail("No agent is open in this session", cx),
    }
}

fn emit(event: HubEvent, cx: &mut App) {
    Hub::of(cx).update(cx, |_, cx| cx.emit(event));
}

pub enum FromDaemon {
    Connected,
    Newer,
    Lost,
    Reply(Reply),
}

/// A daemon that is away for less than this is only replaced by a newer one.
const LOST_AFTER: Duration = Duration::from_millis(800);
const RETRY: Duration = Duration::from_millis(150);

impl Hub {
    /// Connects the windows to the daemon.
    pub fn start(cx: &mut App) {
        let (requests, to_send) = flume::unbounded();
        let (replies, received) = flume::unbounded();
        std::thread::Builder::new()
            .name("daemon".into())
            .spawn(move || connect(&to_send, &replies))
            .expect("a thread for the daemon's connection");
        Self::listen(requests, received, cx);
    }

    /// Asks a daemon through one channel, and hears from it through the other.
    pub fn listen(requests: flume::Sender<Envelope>, received: flume::Receiver<FromDaemon>, cx: &mut App) {
        let hub = cx.new(|cx| {
            let mut hub = Self::new(requests, received, cx);
            hub.lose(cx);
            hub
        });
        cx.set_global(TheHub(hub));
    }

    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<TheHub>().0.clone()
    }

    fn new(requests: flume::Sender<Envelope>, received: flume::Receiver<FromDaemon>, cx: &mut Context<Self>) -> Self {
        let receiving = cx.spawn(async move |hub, cx| {
            while let Ok(message) = received.recv_async().await {
                if hub.update(cx, |hub, cx| hub.receive(message, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            state: Rc::default(),
            knows_state: false,
            debugger: Rc::default(),
            servers: BTreeMap::new(),
            reveal: None,
            lost_since: None,
            going: None,
            requests,
            asked: HashMap::new(),
            last_id: 0,
            receiving,
        }
    }

    fn lose(&mut self, cx: &mut Context<Self>) {
        self.lost_since = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOST_AFTER).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Whether the daemon is away for longer than it takes to replace itself.
    pub fn is_lost(&self) -> bool {
        self.lost_since.is_some_and(|since| since.elapsed() >= LOST_AFTER)
    }

    /// Leaves the daemon alone from now on, whether it runs or not.
    pub fn disconnect(&mut self) {
        self.receiving = Task::ready(());
    }

    fn receive(&mut self, message: FromDaemon, cx: &mut Context<Self>) {
        match message {
            FromDaemon::Connected => {
                self.lost_since = None;
                cx.emit(HubEvent::Connected);
            }
            FromDaemon::Newer => cx.emit(HubEvent::Outdated),
            FromDaemon::Lost => {
                self.lose(cx);
                self.going = None;
                // Whoever waits for an answer from a daemon that is gone should not wait for ever.
                self.asked.clear();
            }
            FromDaemon::Reply(Reply::Event { event }) => self.told(*event, cx),
            // An answer changes nothing here, so nothing is drawn for it.
            FromDaemon::Reply(Reply::Result { id, result }) => {
                self.going.take_if(|(going, _)| *going == id);
                if let Some(asked) = self.asked.remove(&id) {
                    let _ = asked.send(Ok(result));
                }
                return;
            }
            FromDaemon::Reply(Reply::Error { id, error }) => {
                self.going.take_if(|(going, _)| *going == id);
                match self.asked.remove(&id) {
                    Some(asked) => drop(asked.send(Err(error))),
                    None => cx.emit(HubEvent::Failed(error)),
                }
                return;
            }
        }
        cx.notify();
    }

    fn told(&mut self, event: Event, cx: &mut Context<Self>) {
        match &event {
            Event::Debugger(state) => {
                let before = std::mem::replace(&mut self.debugger, Rc::new(state.clone()));
                for program in &state.programs {
                    let known = before.programs.iter().find(|known| known.root == program.root && known.runs);
                    let starts = program.runs && known.is_none();
                    let stops = program.place().is_some() && known.and_then(Program::place) != program.place();
                    if starts || stops {
                        cx.emit(HubEvent::Debugging { program: program.clone(), starts });
                    }
                }
            }
            Event::Reveal { path, line } => self.reveal = Some((path.clone(), *line)),
            Event::LanguageServer { name, languages, status: Some(status), install } => {
                let state =
                    ServerState { languages: languages.clone(), status: status.clone(), install: install.clone() };
                self.servers.insert(name.clone(), state);
            }
            Event::LanguageServer { name, status: None, .. } => drop(self.servers.remove(name)),
            _ => {}
        }
        cx.emit(match event {
            Event::State(state) => {
                (self.state, self.knows_state) = (Rc::new(state), true);
                self.go();
                HubEvent::State
            }
            event => HubEvent::Daemon(event),
        });
    }

    /// Puts the user where they went in a state that may be from before that, unless it does not know the pane yet.
    fn go(&mut self) -> bool {
        self.going.is_some_and(|(_, pane)| Rc::make_mut(&mut self.state).focus(pane).is_ok())
    }

    fn send(&mut self, request: Request) -> u64 {
        self.last_id += 1;
        let _ = self.requests.send(Envelope { id: self.last_id, request });
        self.last_id
    }
}

/// Keeps a connection to the daemon, starting it when none runs and connecting again when it restarts.
fn connect(to_send: &flume::Receiver<Envelope>, replies: &flume::Sender<FromDaemon>) {
    let mut first = true;
    while !replies.is_disconnected() {
        let connection = Connection::open_or_start(&paths::socket()).and_then(|mut connection| {
            let first = std::mem::replace(&mut first, false);
            if connection.ask(Request::Protocol).ok() != Some(protocol().into()) {
                // Of a window that has just opened and a daemon that runs already, the daemon is the older one.
                if first {
                    connection.ask(Request::Upgrade { program: std::env::current_exe().ok() })?;
                    bail!("the daemon becomes this version");
                }
                let _ = replies.send(FromDaemon::Newer);
            }
            connection.send(Request::Subscribe { window: true, pane: None, protocol: Some(protocol()) })?;
            Ok(connection)
        });
        if let Ok(connection) = connection {
            let _ = replies.send(FromDaemon::Connected);
            let (read, write) = connection.split();
            exchange(
                write,
                to_send,
                |write, envelope| write_line(write, &envelope).is_ok(),
                || {
                    for line in read.lines().map_while(Result::ok) {
                        match serde_json::from_str(&line) {
                            Ok(reply) => drop(replies.send(FromDaemon::Reply(reply))),
                            Err(error) => eprintln!("the daemon said something else: {error}: {line}"),
                        }
                    }
                },
            );
            let _ = replies.send(FromDaemon::Lost);
        }
        std::thread::sleep(RETRY);
    }
}
