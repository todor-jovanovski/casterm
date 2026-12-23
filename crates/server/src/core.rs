//! The daemon's core: one thread that owns the state and the terminals and takes one message at a time, so nothing
//! in it is locked and every client sees the same order of events. It sleeps until a message or a deadline comes.

use std::collections::HashMap;
use std::pin::Pin;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use casterm_lang::{Debugger, Languages};
use casterm_proto::request::Open;
use casterm_proto::{Event, PaneId, Request, State, paths};
use casterm_term::{Colors, Rgb};
use flume::{Receiver, RecvTimeoutError, Sender};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::agents::Agents;
use crate::config::Config;
use crate::pty::FromProgram;
use crate::remote::Remote;
use crate::terminals::{Terminal, Viewer};
use crate::waits::Wait;

pub(crate) type Answer = oneshot::Sender<Result<Value, String>>;

pub(crate) enum Message {
    Request(Request, Answer),
    Subscribe(Subscriber),
    Unsubscribe(u64),
    View(PaneId, Viewer, oneshot::Sender<Result<Sender<Vec<u8>>, String>>),
    Unview(PaneId, u64),
    Resize(PaneId, u16, u16, (u16, u16)),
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
    /// Whether it is a window, which can answer what only a window can.
    pub window: bool,
}

/// Work that runs elsewhere and ends with an answer.
pub(crate) type Work = Pin<Box<dyn Future<Output = Result<Value>> + Send>>;

enum Now {
    Answered(Result<Value>),
    Later(Work),
}

pub(crate) struct Core {
    pub state: State,
    pub terminals: HashMap<PaneId, Terminal>,
    pub config: Config,
    pub agents: Agents,
    pub colors: Colors,
    pub messages: Sender<Message>,
    pub runtime: tokio::runtime::Handle,
    pub waits: Vec<Wait>,
    pub languages: Languages,
    pub debugger: Debugger,
    pub remote: Option<Remote>,
    subscribers: Vec<Subscriber>,
    asked: HashMap<u64, Answer>,
    last_ask: u64,
    pub last_run: u64,
    pub state_changed: bool,
    tell_at: Option<Instant>,
    save_at: Option<Instant>,
    screens_saved: Instant,
    pub ended: bool,
}

/// Changes that come together are told together.
const TELL_AFTER: Duration = Duration::from_millis(8);
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// Screens are written at most this often, for a restart that nobody announced.
const SAVE_SCREENS_AFTER: Duration = Duration::from_secs(60);
const VIEWER_RETRY: Duration = Duration::from_millis(50);

impl Core {
    pub fn new(messages: Sender<Message>, runtime: tokio::runtime::Handle, config: Config) -> Result<Self> {
        let (languages, debugger) = crate::code::start(&messages, &runtime, &config)?;
        Ok(Self {
            state: State::default(),
            terminals: HashMap::new(),
            agents: Agents::new(config.agents.clone())?,
            config,
            colors: default_colors(),
            messages,
            runtime,
            waits: Vec::new(),
            languages,
            debugger,
            remote: None,
            subscribers: Vec::new(),
            asked: HashMap::new(),
            last_ask: 0,
            last_run: 0,
            state_changed: false,
            tell_at: None,
            save_at: None,
            screens_saved: Instant::now(),
            ended: false,
        })
    }

    pub fn run(&mut self, messages: &Receiver<Message>) {
        while !self.ended {
            let message = match self.next_deadline() {
                Some(deadline) => match messages.recv_deadline(deadline) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match messages.recv() {
                    Ok(message) => Some(message),
                    Err(_) => return,
                },
            };
            if let Some(message) = message {
                self.take(message);
            }
            self.act_on_deadlines();
        }
    }

    fn take(&mut self, message: Message) {
        match message {
            Message::Request(request, answer) => self.request(request, answer),
            Message::Subscribe(subscriber) => {
                let _ = subscriber.events.send(Event::State(self.state.clone()));
                self.subscribers.push(subscriber);
            }
            Message::Unsubscribe(id) => self.subscribers.retain(|subscriber| subscriber.id != id),
            Message::View(pane, viewer, answer) => {
                let input = match self.terminals.get_mut(&pane) {
                    Some(terminal) => {
                        terminal.add_viewer(viewer);
                        Ok(terminal.pty.input())
                    }
                    None => Err(format!("pane {pane} has no terminal")),
                };
                let _ = answer.send(input);
            }
            Message::Unview(pane, viewer) => {
                if let Some(terminal) = self.terminals.get_mut(&pane) {
                    terminal.remove_viewer(viewer);
                }
            }
            Message::Resize(pane, cols, rows, cell) => {
                if let Some(terminal) = self.terminals.get_mut(&pane) {
                    terminal.resize(cols, rows, cell);
                }
            }
            Message::Focus(pane, viewer, focused) => self.pane_focused(pane, viewer, focused),
            Message::Program(pane, run, from) => self.program_said(pane, run, from),
            Message::Then(then) => then(self),
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let terminals = self.terminals.values().filter_map(|terminal| {
            let behind = terminal.has_viewer_behind().then(|| Instant::now() + VIEWER_RETRY);
            terminal.check_at.into_iter().chain(behind).min()
        });
        let waits = self.waits.iter().map(Wait::due);
        self.tell_at.into_iter().chain(self.save_at).chain(terminals).chain(waits).min()
    }

    fn act_on_deadlines(&mut self) {
        let now = Instant::now();
        let due: Vec<PaneId> = self
            .terminals
            .iter()
            .filter(|(_, terminal)| terminal.check_at.is_some_and(|at| at <= now))
            .map(|(id, _)| *id)
            .collect();
        due.into_iter().for_each(|id| self.check(id));
        self.terminals.values_mut().filter(|terminal| terminal.has_viewer_behind()).for_each(Terminal::catch_up);
        if self.waits.iter().any(|wait| wait.due() <= now) {
            self.settle_waits();
        }
        if std::mem::take(&mut self.state_changed) {
            self.tell_at.get_or_insert(now + TELL_AFTER);
            self.save_at.get_or_insert(now + SAVE_AFTER);
        }
        if self.tell_at.is_some_and(|at| at <= now) {
            self.tell_at = None;
            self.tell(&Event::State(self.state.clone()));
        }
        if self.save_at.is_some_and(|at| at <= now) {
            self.save_at = None;
            self.save();
            if self.screens_saved.elapsed() > SAVE_SCREENS_AFTER {
                self.screens_saved = now;
                self.save_screens();
            }
        }
    }

    /// Marks the state changed, for the windows and the file that keeps it.
    pub fn changed(&mut self) {
        self.state_changed = true;
    }

    pub fn tell(&mut self, event: &Event) {
        self.subscribers.retain(|subscriber| subscriber.events.send(event.clone()).is_ok());
    }

    pub fn notify(&mut self, pane: Option<PaneId>, title: String, body: String) {
        self.tell(&Event::Notification { pane, title, body });
    }

    /// Hands a request to the last window that opened, which answers with [`Request::Answer`].
    pub fn ask_window(&mut self, request: Request, answer: Answer) {
        self.last_ask += 1;
        let id = self.last_ask;
        let event = Event::Ask { id, request };
        let asked =
            self.subscribers.iter().rev().any(|window| window.window && window.events.send(event.clone()).is_ok());
        if asked {
            self.asked.insert(id, answer);
        } else {
            let _ = answer.send(Err("this needs an open Casterm window".into()));
        }
    }

    fn request(&mut self, request: Request, answer: Answer) {
        match request {
            Request::Wait { pane, until, text, timeout } => self.wait(pane, until, text, timeout, answer),
            Request::Answer { id, result } => {
                if let Some(asked) = self.asked.remove(&id) {
                    let _ = asked.send(result);
                }
                let _ = answer.send(Ok(Value::Null));
            }
            Request::Upgrade => {
                // Answered first: a daemon that becomes another one has nothing left to say.
                let _ = answer.send(Ok(Value::Null));
                let messages = self.messages.clone();
                self.runtime.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = messages
                        .send_async(Message::Then(Box::new(|core| {
                            if let Err(error) = core.upgrade() {
                                core.notify(None, "Casterm is not upgraded".into(), format!("{error:#}"));
                            }
                        })))
                        .await;
                });
            }
            Request::BrowserRead { .. } | Request::BrowserAct { .. } | Request::BrowserEval { .. } => {
                self.ask_window(request, answer);
            }
            request => match self.answer(request) {
                Now::Answered(result) => drop(answer.send(result.map_err(|error| format!("{error:#}")))),
                Now::Later(work) => {
                    self.runtime.spawn(async move {
                        let _ = answer.send(work.await.map_err(|error| format!("{error:#}")));
                    });
                }
            },
        }
    }

    fn answer(&mut self, request: Request) -> Now {
        let request = match request {
            Request::RemoteOn { bind } => return Now::Later(self.remote(Some(true), bind)),
            Request::RemoteOff => return Now::Later(self.remote(Some(false), None)),
            Request::Remote => return Now::Later(self.remote(None, None)),
            request => request,
        };
        let request = match self.about_code(request) {
            Ok(work) => return Now::Later(work),
            Err(request) => *request,
        };
        Now::Answered(self.answer_now(request))
    }

    /// Does something on the core's thread, from work that runs elsewhere.
    pub async fn then<T: Send + 'static>(
        core: &Sender<Message>,
        act: impl FnOnce(&mut Core) -> T + Send + 'static,
    ) -> Result<T> {
        let (done, result) = oneshot::channel();
        let message = Message::Then(Box::new(move |core| drop(done.send(act(core)))));
        core.send_async(message).await.map_err(|_| anyhow!("the daemon is ending"))?;
        Ok(result.await?)
    }

    fn answer_now(&mut self, request: Request) -> Result<Value> {
        let done = Ok(Value::Null);
        match request {
            Request::State => return Ok(serde_json::to_value(&self.state)?),
            Request::OpenSession { path, name, command } => {
                let open = Open { command, ..Open::default() };
                return Ok(json!({ "session": self.open_session(&path, name, open)? }));
            }
            Request::CloseSession { session } => self.close_session(session)?,
            Request::RenameSession { session, name } => {
                self.state.session_mut(session).context("no such session")?.name = name;
                self.changed();
            }
            Request::MoveSession { session, index } => self.move_session(session, index)?,
            Request::NewTab { session, name, pane, open } => {
                return Ok(json!({ "pane": self.new_tab(session, pane, name, open)? }));
            }
            Request::CloseTab { tab } => self.close_tab(tab)?,
            Request::RenameTab { tab, name } => {
                self.state.tab_mut(tab).context("no such tab")?.name = name.filter(|name| !name.trim().is_empty());
                self.changed();
            }
            Request::MoveTab { tab, index, session } => self.move_tab(tab, index, session)?,
            Request::Split { pane, side, open } => return Ok(json!({ "pane": self.split(pane, side, open)? })),
            Request::MovePane { pane, target, side } => self.move_pane(pane, target, side)?,
            Request::PaneToTab { pane } => self.pane_to_tab(pane)?,
            Request::SwapPanes { a, b } => self.swap_panes(a, b)?,
            Request::Close { pane } => {
                let pane = self.pane_or_focused(pane)?;
                self.close_pane(pane);
            }
            Request::Restart { pane } => self.restart(pane)?,
            Request::Clear { pane } => {
                let terminal = self.terminals.get_mut(&pane).context("no such terminal")?;
                terminal.clear();
            }
            Request::Focus { pane } => self.focus(pane)?,
            Request::Zoom { pane } => self.zoom(pane)?,
            Request::Resize { tab, path, index, share } => {
                self.state.tab_mut(tab).context("no such tab")?.layout.resize(&path, index, share);
                self.changed();
            }
            Request::Balance { tab } => {
                self.state.tab_mut(tab).context("no such tab")?.layout.balance();
                self.changed();
            }
            Request::Open { target, line, pane, cwd } => {
                return Ok(json!({ "pane": self.open_target(&target, line, pane, cwd)? }));
            }
            Request::Send { pane, text, enter } => {
                let terminal = self.terminals.get(&pane).context("no such terminal")?;
                terminal.pty.write(terminal.engine.encode_paste(&text)?);
                if enter {
                    terminal.pty.write(*b"\r");
                }
            }
            Request::Read { pane, lines, ansi } => {
                let terminal = self.terminals.get(&pane).context("no such terminal")?;
                return Ok(json!({ "text": terminal.engine.text(lines, ansi)? }));
            }
            Request::Report { pane, state, name, message, progress, resume } => {
                let pane = pane.context("which pane?")?;
                self.report(pane, name, state, message, progress, resume);
            }
            Request::Notify { title, body, pane } => self.notify(pane, title, body),
            Request::NewAgent { agent, prompt, cwd, worktree, background } => {
                return Ok(json!({ "pane": self.new_agent(agent, prompt, cwd, worktree, background)? }));
            }
            Request::Shows { pane, content, title } => {
                let pane = self.state.panes.get_mut(&pane).context("no such pane")?;
                if (&pane.content, &pane.title) != (&content, &title) {
                    (pane.content, pane.title) = (content, title);
                    self.changed();
                }
            }
            Request::Colors { colors, dark } => self.set_colors(&colors, dark)?,
            Request::Shutdown => {
                self.save_screens();
                self.save();
                self.terminals.values().for_each(|terminal| terminal.pty.hang_up());
                self.ended = true;
            }
            other => return self.about_paper(other),
        }
        done
    }

    fn set_colors(&mut self, colors: &[[u8; 3]], dark: bool) -> Result<()> {
        let rgb = |[r, g, b]: [u8; 3]| Rgb { r, g, b };
        let [foreground, background, cursor, ansi @ ..] = colors else { bail!("19 colors") };
        let ansi: [[u8; 3]; 16] = ansi.try_into().context("16 ANSI colors")?;
        self.colors = Colors {
            foreground: rgb(*foreground),
            background: rgb(*background),
            cursor: rgb(*cursor),
            ansi: ansi.map(rgb),
            dark,
        };
        for terminal in self.terminals.values_mut() {
            terminal.engine.set_colors(&self.colors)?;
        }
        Ok(())
    }

    /// The folder a path in a request starts from: the one it gives, its pane's, or the user's pane's.
    pub fn folder(&self, cwd: Option<std::path::PathBuf>, pane: Option<PaneId>) -> std::path::PathBuf {
        cwd.or_else(|| self.state.panes.get(&pane.or_else(|| self.state.focused())?).map(|pane| pane.cwd.clone()))
            .unwrap_or_else(paths::user_home)
    }

    pub fn pane_or_focused(&self, pane: Option<PaneId>) -> Result<PaneId> {
        pane.filter(|pane| self.state.panes.contains_key(pane))
            .or_else(|| self.state.focused())
            .context("no pane is open")
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// What programs are told until a window gives its theme's colors.
fn default_colors() -> Colors {
    let rgb = |hex: u32| Rgb { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 };
    Colors {
        foreground: rgb(0xe8e3dc),
        background: rgb(0x161412),
        cursor: rgb(0xff8a3d),
        ansi: [
            0x2a2623, 0xf0655a, 0x9cc069, 0xf2b45c, 0x7aa7e0, 0xc792d8, 0x6fc3b2, 0xcfc8bf, 0x6b635b, 0xff8a7d,
            0xb6d785, 0xffcb7d, 0x9cc1f2, 0xdcb0ea, 0x8fdccb, 0xf6f1ea,
        ]
        .map(rgb),
        dark: true,
    }
}
