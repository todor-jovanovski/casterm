//! The window's side of the daemon: its state, kept current, and requests with their answers.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use casterm_proto::client::{Connection, write_line};
use casterm_proto::request::{DebuggerState, Envelope, Reply};
use casterm_proto::{Event, Request, State, paths};
use futures::channel::oneshot;
use gpui_kit::*;
use serde_json::Value;

type Asked = oneshot::Sender<Result<Value, String>>;

pub type TakesText = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Takes edits to a file if it has the file open.
type TakesEdits = Rc<dyn Fn(&Path, &crate::panes::editor::Offered, &mut App)>;

pub struct Hub {
    pub state: State,
    pub debugger: DebuggerState,
    /// What each language server that is not ready does.
    pub servers: BTreeMap<String, ServerState>,
    pub editors: Vec<TakesEdits>,
    /// A line to show in a file whose editor may still be opening.
    pub reveal: Option<(PathBuf, u32)>,
    pub connected: bool,
    requests: flume::Sender<Envelope>,
    asked: HashMap<u64, Asked>,
    last_id: u64,
}

#[derive(Clone, Debug)]
pub struct ServerState {
    pub status: String,
    /// The command that installs it, when it is missing.
    pub install: Option<String>,
}

/// A line of a file, as a list of them shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub line: u32,
    pub text: String,
}

pub enum HubEvent {
    Daemon(Event),
    /// The user is to choose one of some places.
    Choose { title: &'static str, places: Vec<Place> },
    /// The user is to type a line, which `act` takes.
    AskText { title: String, text: String, act: TakesText },
    /// A request nobody waited for failed.
    Failed(String),
}

impl EventEmitter<HubEvent> for Hub {}

enum FromDaemon {
    Connected,
    Lost,
    Reply(Reply),
}

const RETRY: Duration = Duration::from_millis(150);

impl Hub {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (requests, to_send) = flume::unbounded::<Envelope>();
        let (replies, received) = flume::unbounded();
        std::thread::Builder::new()
            .name("daemon".into())
            .spawn(move || connect(&to_send, &replies))
            .expect("a thread for the daemon's connection");
        cx.spawn(async move |hub, cx| {
            while let Ok(message) = received.recv_async().await {
                if hub.update(cx, |hub, cx| hub.receive(message, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            state: State::default(),
            debugger: DebuggerState::default(),
            servers: BTreeMap::new(),
            editors: Vec::new(),
            reveal: None,
            connected: false,
            requests,
            asked: HashMap::new(),
            last_id: 0,
        }
    }

    fn receive(&mut self, message: FromDaemon, cx: &mut Context<Self>) {
        match message {
            FromDaemon::Connected => self.connected = true,
            FromDaemon::Lost => {
                self.connected = false;
                // Whoever waits for an answer from a daemon that is gone should not wait for ever.
                self.asked.clear();
            }
            FromDaemon::Reply(Reply::Event { event }) => {
                match &*event {
                    Event::State(state) => self.state = state.clone(),
                    Event::Debugger(state) => self.debugger = state.clone(),
                    Event::Reveal { path, line } => self.reveal = Some((path.clone(), *line)),
                    Event::LanguageServer { name, status: Some(status), install } => {
                        let state = ServerState { status: status.clone(), install: install.clone() };
                        self.servers.insert(name.clone(), state);
                    }
                    Event::LanguageServer { name, status: None, .. } => drop(self.servers.remove(name)),
                    _ => {}
                }
                cx.emit(HubEvent::Daemon(*event));
            }
            FromDaemon::Reply(Reply::Result { id, result }) => {
                if let Some(asked) = self.asked.remove(&id) {
                    let _ = asked.send(Ok(result));
                }
                return;
            }
            FromDaemon::Reply(Reply::Error { id, error }) => match self.asked.remove(&id) {
                Some(asked) => drop(asked.send(Err(error))),
                None => cx.emit(HubEvent::Failed(error)),
            },
        }
        cx.notify();
    }

    fn send(&mut self, request: Request) -> u64 {
        self.last_id += 1;
        let _ = self.requests.send(Envelope { id: self.last_id, request });
        self.last_id
    }

    /// Asks for something to be done; a failure is shown to the user.
    pub fn request(&mut self, request: Request, _: &mut Context<Self>) {
        self.send(request);
    }

    /// Asks for an answer.
    pub fn ask(&mut self, request: Request) -> impl Future<Output = Result<Value, String>> + use<> {
        let (asked, answer) = oneshot::channel();
        let id = self.send(request);
        self.asked.insert(id, asked);
        async move { answer.await.unwrap_or_else(|_| Err("the daemon went away".into())) }
    }
}

/// Keeps a connection to the daemon, starting it when none runs and connecting again when it restarts.
fn connect(to_send: &flume::Receiver<Envelope>, replies: &flume::Sender<FromDaemon>) {
    loop {
        let connection = Connection::open_or_start(&paths::socket()).and_then(|mut connection| {
            connection.send(Request::Subscribe { window: true })?;
            Ok(connection)
        });
        let Ok(connection) = connection else {
            std::thread::sleep(RETRY);
            continue;
        };
        if replies.send(FromDaemon::Connected).is_err() {
            return;
        }
        let (mut read, mut write) = connection.split();
        let (ended, end) = flume::bounded::<()>(0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // The reader's end closes `ended`, which stops this too.
                loop {
                    let next = flume::Selector::new()
                        .recv(to_send, Result::ok)
                        .recv(&end, |_| None)
                        .wait();
                    let Some(envelope) = next else { break };
                    if write_line(&mut write, &envelope).is_err() {
                        break;
                    }
                }
            });
            let mut line = String::new();
            while std::io::BufRead::read_line(&mut read, &mut line).is_ok_and(|length| length > 0) {
                match serde_json::from_str(&line) {
                    Ok(reply) => drop(replies.send(FromDaemon::Reply(reply))),
                    Err(error) => eprintln!("the daemon said something else: {error}: {}", line.trim()),
                }
                line.clear();
            }
            drop(ended);
        });
        if replies.send(FromDaemon::Lost).is_err() {
            return;
        }
        std::thread::sleep(RETRY);
    }
}
