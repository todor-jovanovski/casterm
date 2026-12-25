//! The daemon's core: one thread that owns the state and the terminals and takes one message at a time, so nothing
//! in it is locked and every client sees the same order of events. It sleeps until a message or a deadline comes.
//!
//! What it does for each request is in [`crate::requests`].

use std::collections::HashMap;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use casterm_lang::{Debugger, Languages};
use casterm_proto::terminal::{Colors, Size};
use casterm_proto::{Event, Location, PaneId, Request, State, paths};
use flume::{Receiver, RecvTimeoutError, Sender};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::agents::Agents;
use crate::config::Config;
use crate::disk::Disk;
use crate::locations::Locations;
use crate::pty::FromProgram;
use crate::remote::Remote;
use crate::reviews::Proposal;
use crate::terminals::{DEFAULT_SIZE, Terminal, Viewer};
use crate::waits::Wait;

pub(crate) type Answer = oneshot::Sender<Result<Value, String>>;

pub(crate) enum Message {
    Request(Request, Answer),
    Subscribe(Subscriber),
    Unsubscribe(u64),
    View(PaneId, Viewer, oneshot::Sender<Result<Sender<Vec<u8>>, String>>),
    Unview(PaneId, u64),
    Resize(PaneId, Size),
    /// The user looks at a pane in one of its viewers, or no longer does.
    Focus(PaneId, u64, bool),
    /// What a pane's program wrote or how it ended, with the run it was, since a pane's program can start again.
    Program(PaneId, u64, FromProgram),
    /// Work done elsewhere that ends on the core's thread.
    Then(Box<dyn FnOnce(&mut Core) + Send>),
}

pub(crate) struct Subscriber {
    pub id: u64,
    pub events: UnboundedSender<Event>,
    /// Set for a window, which can answer what only a window can.
    pub window: Option<Speaks>,
    /// Set for a client that hears only where the user is in the editor beside an agent.
    pub agent: Option<Listener>,
}

/// Whether a window speaks the daemon's own protocol, which one that was open during an upgrade does not.
#[derive(Clone, Copy)]
pub(crate) struct Speaks {
    pub ours: bool,
}

pub(crate) struct Listener {
    pub pane: PaneId,
    /// What it was told last, once it was.
    pub told: Option<Option<Location>>,
}

pub(crate) struct Core {
    pub state: State,
    /// The state as the windows know it.
    told: State,
    pub terminals: HashMap<PaneId, Terminal>,
    pub config: Config,
    pub agents: Agents,
    pub colors: Colors,
    /// A cell's size in the terminal a window showed last, which one that none has shown yet has too: a program that
    /// starts in it asks what form its images take.
    pub cell: (u16, u16),
    pub messages: Sender<Message>,
    pub runtime: tokio::runtime::Handle,
    /// The socket, for a daemon that takes over.
    pub listener: UnixListener,
    pub disk: Disk,
    pub waits: Vec<Wait>,
    pub languages: Languages,
    pub debugger: Debugger,
    pub remote: Option<Remote>,
    pub locations: Locations,
    pub proposals: HashMap<PaneId, Proposal>,
    pub subscribers: Vec<Subscriber>,
    /// What a window has been asked, with which one it is.
    asked: HashMap<u64, (u64, Answer)>,
    last_ask: u64,
    pub last_run: u64,
    /// When to look what changed, and when to save it.
    tell_at: Option<Instant>,
    save_at: Option<Instant>,
    pub ended: bool,
}

/// Longer than anything a window does for an agent takes.
const WINDOW_ANSWERS_WITHIN: Duration = Duration::from_secs(120);
/// Changes that come together are told together.
const TELL_AFTER: Duration = Duration::from_millis(8);
const SAVE_AFTER: Duration = Duration::from_secs(1);

impl Core {
    pub fn new(
        messages: Sender<Message>,
        runtime: tokio::runtime::Handle,
        config: Config,
        listener: UnixListener,
    ) -> Result<Self> {
        let (languages, debugger) = crate::code::start(&messages, &runtime, &config);
        Ok(Self {
            state: State::default(),
            told: State::default(),
            terminals: HashMap::new(),
            agents: Agents::new(config.agents.clone())?,
            config,
            colors: Colors::default(),
            cell: DEFAULT_SIZE.cell,
            messages,
            runtime,
            listener,
            disk: Disk::start(),
            waits: Vec::new(),
            languages,
            debugger,
            remote: None,
            locations: Locations::default(),
            proposals: HashMap::new(),
            subscribers: Vec::new(),
            asked: HashMap::new(),
            last_ask: 0,
            last_run: 0,
            tell_at: None,
            save_at: None,
            ended: false,
        })
    }

    pub fn run(&mut self, messages: &Receiver<Message>) {
        while !self.ended {
            let message = match self.next_deadline() {
                Some(deadline) => messages.recv_deadline(deadline),
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(message) => self.take(message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.act_on_deadlines();
        }
    }

    fn take(&mut self, message: Message) {
        match message {
            Message::Request(request, answer) => self.request(request, answer),
            Message::Subscribe(subscriber) => {
                if subscriber.agent.is_none() {
                    let _ = subscriber.events.send(Event::State(self.state.clone()));
                }
                self.subscribers.push(subscriber);
                self.tell_locations();
            }
            Message::Unsubscribe(id) => {
                self.subscribers.retain(|subscriber| subscriber.id != id);
                for (_, (_, answer)) in self.asked.extract_if(|_, (window, _)| *window == id) {
                    let _ = answer.send(Err("the Casterm window was closed".into()));
                }
                if !self.subscribers.iter().any(|subscriber| subscriber.window.is_some()) {
                    // What only a window knows went with the last one.
                    self.languages.release(None);
                    self.locations = Locations::default();
                    self.tell_locations();
                }
            }
            Message::View(pane, viewer, answer) => {
                let input = self.terminals.get_mut(&pane).map(|terminal| {
                    terminal.add_viewer(viewer);
                    terminal.pty.input()
                });
                let _ = answer.send(input.ok_or_else(|| format!("pane {pane} has no terminal")));
            }
            Message::Unview(pane, viewer) => {
                if let Some(terminal) = self.terminals.get_mut(&pane) {
                    terminal.remove_viewer(viewer);
                }
            }
            Message::Resize(pane, size) => {
                if size.cell.0 > 0 {
                    self.cell = size.cell;
                }
                if let Some(terminal) = self.terminals.get_mut(&pane) {
                    terminal.resize(size);
                }
            }
            Message::Focus(pane, viewer, focused) => self.pane_focused(pane, viewer, focused),
            Message::Program(pane, run, from) => self.program_said(pane, run, from),
            Message::Then(then) => then(self),
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let terminals = self.terminals.values().filter_map(Terminal::due);
        let waits = self.waits.iter().map(Wait::due);
        self.tell_at.into_iter().chain(self.save_at).chain(terminals).chain(waits).min()
    }

    fn act_on_deadlines(&mut self) {
        let now = Instant::now();
        let due = self.terminals.iter().filter(|(_, terminal)| terminal.due().is_some_and(|at| at <= now));
        let due: Vec<PaneId> = due.map(|(id, _)| *id).collect();
        due.into_iter().for_each(|id| self.attend(id, now));
        if self.waits.iter().any(|wait| wait.due() <= now) {
            self.settle_waits();
        }
        if self.tell_at.is_some_and(|at| at <= now) {
            self.tell_state();
        }
        if self.save_at.take_if(|at| *at <= now).is_some() {
            self.save();
        }
    }

    /// Says that the state may have changed, which the windows and the file that keeps it are then told.
    pub fn changed(&mut self) {
        self.tell_at.get_or_insert_with(|| Instant::now() + TELL_AFTER);
    }

    fn tell_state(&mut self) {
        self.tell_at = None;
        if self.told != self.state {
            self.end_unseen();
            self.told.clone_from(&self.state);
            self.save_at.get_or_insert_with(|| Instant::now() + SAVE_AFTER);
            self.tell(&Event::State(self.state.clone()));
        }
        self.tell_locations();
    }

    pub fn tell(&mut self, event: &Event) {
        self.subscribers
            .retain(|subscriber| subscriber.agent.is_some() || subscriber.events.send(event.clone()).is_ok());
    }

    pub fn notify(&mut self, pane: Option<PaneId>, title: String, body: String) {
        self.tell(&Event::Notification { pane, title, body, of_agent: false });
    }

    /// Hands a request to the last window that opened, which answers with [`Request::Answer`]. Whoever asks always hears
    /// something, whatever becomes of the window.
    pub fn ask_window(&mut self, request: Request, answer: Answer) {
        // What is asked may be about a pane that has only just opened.
        self.tell_state();
        self.last_ask += 1;
        let id = self.last_ask;
        let event = Event::Ask { id, request };
        let mut windows = self.subscribers.iter().rev().filter_map(|it| Some((it, it.window?)));
        let asked = windows.find(|(window, speaks)| speaks.ours && window.events.send(event.clone()).is_ok());
        let Some((window, _)) = asked else {
            let is_old = self.subscribers.iter().any(|subscriber| subscriber.window.is_some());
            let why = if is_old {
                "Casterm was upgraded, and its window is still of the version before; ask the user to quit it with ⌘Q, \
                 which ends no program, and to open it again"
            } else {
                "this needs an open Casterm window"
            };
            return drop(answer.send(Err(why.into())));
        };
        self.asked.insert(id, (window.id, answer));
        let core = self.messages.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(WINDOW_ANSWERS_WITHIN).await;
            Self::then(&core, move |core| core.window_answered(id, Err("the Casterm window does not answer".into())))
                .await
        });
    }

    pub fn window_answered(&mut self, id: u64, result: Result<Value, String>) {
        if let Some((_, asked)) = self.asked.remove(&id) {
            let _ = asked.send(result);
        }
    }

    /// Does something on the core's thread, from work that runs elsewhere.
    pub async fn then<T: Send + 'static>(
        core: &Sender<Message>,
        act: impl FnOnce(&mut Self) -> T + Send + 'static,
    ) -> Result<T> {
        let (done, result) = oneshot::channel();
        let message = Message::Then(Box::new(move |core| drop(done.send(act(core)))));
        core.send_async(message).await.map_err(|_| anyhow!("the daemon is ending"))?;
        Ok(result.await?)
    }

    /// The folder a path in a request starts from: the one it gives, its pane's, or the user's pane's.
    pub fn folder(&self, cwd: Option<PathBuf>, pane: Option<PaneId>) -> PathBuf {
        cwd.or_else(|| self.state.panes.get(&pane.or_else(|| self.state.focused())?).map(|pane| pane.cwd.clone()))
            .unwrap_or_else(paths::user_home)
    }

    pub fn pane_or_focused(&self, pane: Option<PaneId>) -> Result<PaneId> {
        pane.filter(|pane| self.state.panes.contains_key(pane))
            .or_else(|| self.state.focused())
            .context("no pane is open")
    }

    pub fn terminal(&mut self, pane: PaneId) -> Result<&mut Terminal> {
        self.terminals.get_mut(&pane).with_context(|| format!("pane {pane} has no terminal"))
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
