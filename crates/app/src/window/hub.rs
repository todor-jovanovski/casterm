//! The window's side of the daemon: its state, kept current, and requests with their answers. Every view reaches it
//! through the functions here.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::io::BufRead;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use anyhow::bail;
use casterm_proto::client::{Connection, exchange, write_line};
use casterm_proto::debugger::DebuggerState;
use casterm_proto::event::{Envelope, protocol};
use casterm_proto::{Event, PaneId, Reply, Request, State, paths};
use futures::channel::oneshot;
use gpui_kit::*;
use serde_json::Value;

use crate::search::Place;

pub struct Hub {
    pub state: Rc<State>,
    pub debugger: Rc<DebuggerState>,
    /// What each language server that is not ready does.
    pub servers: BTreeMap<String, ServerState>,
    /// A line to show in a file whose editor may still be opening.
    pub reveal: Option<(PathBuf, u32)>,
    pub connected: bool,
    requests: flume::Sender<Envelope>,
    asked: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    last_id: u64,
    /// Takes what the daemon says; the connection lasts as long as this.
    receiving: Task<()>,
}

#[derive(Clone, Debug)]
pub struct ServerState {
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
            request(Request::Focus { pane: agent }, cx);
        }
        None => fail("No agent is open in this session", cx),
    }
}

fn emit(event: HubEvent, cx: &mut App) {
    Hub::of(cx).update(cx, |_, cx| cx.emit(event));
}

enum FromDaemon {
    Connected,
    Newer,
    Lost,
    Reply(Reply),
}

const RETRY: Duration = Duration::from_millis(150);

impl Hub {
    /// Connects the window to the daemon.
    pub fn start(cx: &mut App) {
        let hub = cx.new(Self::new);
        cx.set_global(TheHub(hub));
    }

    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<TheHub>().0.clone()
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let (requests, to_send) = flume::unbounded::<Envelope>();
        let (replies, received) = flume::unbounded();
        std::thread::Builder::new()
            .name("daemon".into())
            .spawn(move || connect(&to_send, &replies))
            .expect("a thread for the daemon's connection");
        let receiving = cx.spawn(async move |hub, cx| {
            while let Ok(message) = received.recv_async().await {
                if hub.update(cx, |hub, cx| hub.receive(message, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            state: Rc::default(),
            debugger: Rc::default(),
            servers: BTreeMap::new(),
            reveal: None,
            connected: false,
            requests,
            asked: HashMap::new(),
            last_id: 0,
            receiving,
        }
    }

    /// Leaves the daemon alone from now on, whether it runs or not.
    pub fn disconnect(&mut self) {
        self.receiving = Task::ready(());
    }

    fn receive(&mut self, message: FromDaemon, cx: &mut Context<Self>) {
        match message {
            FromDaemon::Connected => {
                self.connected = true;
                cx.emit(HubEvent::Connected);
            }
            FromDaemon::Newer => cx.emit(HubEvent::Outdated),
            FromDaemon::Lost => {
                self.connected = false;
                // Whoever waits for an answer from a daemon that is gone should not wait for ever.
                self.asked.clear();
            }
            FromDaemon::Reply(Reply::Event { event }) => self.told(*event, cx),
            // An answer changes nothing here, so nothing is drawn for it.
            FromDaemon::Reply(Reply::Result { id, result }) => {
                if let Some(asked) = self.asked.remove(&id) {
                    let _ = asked.send(Ok(result));
                }
                return;
            }
            FromDaemon::Reply(Reply::Error { id, error }) => {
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
            Event::Debugger(state) => self.debugger = Rc::new(state.clone()),
            Event::Reveal { path, line } => self.reveal = Some((path.clone(), *line)),
            Event::LanguageServer { name, status: Some(status), install } => {
                let state = ServerState { status: status.clone(), install: install.clone() };
                self.servers.insert(name.clone(), state);
            }
            Event::LanguageServer { name, status: None, .. } => drop(self.servers.remove(name)),
            _ => {}
        }
        cx.emit(match event {
            Event::State(state) => {
                self.state = Rc::new(state);
                HubEvent::State
            }
            event => HubEvent::Daemon(event),
        });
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
            connection.send(Request::Subscribe { window: true, pane: None })?;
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
