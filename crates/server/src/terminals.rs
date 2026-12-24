//! The daemon's terminals: their output, who watches them, and what their programs ask for.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::terminal::Size;
use casterm_proto::{Event, PaneContent, PaneId};
use casterm_term::{Effect, Engine, KeyPress};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

use crate::agents::plain_title;
use crate::core::{Core, now};
use crate::pty::{FromProgram, Pty};

/// How long a program has for a key before the next one comes.
const BETWEEN_KEYS: Duration = Duration::from_millis(40);

pub(crate) struct Terminal {
    pub engine: Engine,
    pub pty: Pty,
    /// Tells this run of the pane's program from the one before.
    pub run: u64,
    pub viewers: Vec<Viewer>,
    pub last_output: Instant,
    /// When to look at its processes and screen next; nothing looks while it is quiet.
    pub check_at: Option<Instant>,
    /// When to see whether viewers that fell behind have read what they had.
    catch_up_at: Option<Instant>,
    /// Since when its screen is not as it was saved.
    unsaved_since: Option<Instant>,
    /// When it has been quiet for long enough to squeeze its scrollback.
    rests_at: Option<Instant>,
    pub told: Told,
    /// Whether an agent that worked looked idle at the last check, which one more confirms.
    pub settling: bool,
    /// When its agent came to ask what it asks now.
    pub asked_at: Option<Instant>,
}

/// What a terminal's program told of itself. It does not say it again to a daemon that takes over, so it is handed over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Told {
    /// The title it gave the terminal.
    pub title: String,
    /// Whether it shows progress (OSC 9;4).
    pub progress: bool,
    /// Whether it is an agent that reports its state itself, so its screen is not read for it.
    pub reports: bool,
    /// When the shell's command started, in seconds since the epoch.
    command_started: Option<u64>,
}

pub(crate) struct Viewer {
    pub id: u64,
    pub frames: UnboundedSender<Vec<u8>>,
    /// Bytes sent to the viewer that it has not read yet.
    pub queued: Arc<AtomicUsize>,
    pub format: SnapshotFormat,
    pub behind: bool,
    /// Whether the user looks at the terminal there.
    pub focused: bool,
}

/// A viewer this far behind gets the screen as it is, once it has caught up, instead of everything it missed.
const VIEWER_BYTES: usize = 8 << 20;
const VIEWER_RETRY: Duration = Duration::from_millis(50);
const CHECK_AFTER_OUTPUT: Duration = Duration::from_millis(200);
const RESTS_AFTER: Duration = Duration::from_secs(5);
/// The screen of a program that never rests is saved this often, for a restart that nobody announced.
const UNSAVED_AT_MOST: Duration = Duration::from_secs(60);
/// A command that ran this long says when it ends, if the user is elsewhere.
const LONG_COMMAND: Duration = Duration::from_secs(20);

pub(crate) const DEFAULT_SIZE: Size = Size { cols: 120, rows: 36, cell: (16, 34) };

impl Terminal {
    pub fn new(engine: Engine, pty: Pty, run: u64) -> Self {
        let now = Instant::now();
        Self {
            engine,
            pty,
            run,
            viewers: Vec::new(),
            last_output: now,
            check_at: Some(now + CHECK_AFTER_OUTPUT),
            catch_up_at: None,
            unsaved_since: None,
            rests_at: None,
            told: Told::default(),
            settling: false,
            asked_at: None,
        }
    }

    /// When it needs the core next, if nothing happens before.
    pub fn due(&self) -> Option<Instant> {
        let save_at = self.unsaved_since.map(|since| since + UNSAVED_AT_MOST);
        [self.check_at, self.catch_up_at, self.rests_at, save_at].into_iter().flatten().min()
    }

    fn show(&mut self, frame: &Frame) {
        if self.viewers.is_empty() {
            return;
        }
        let bytes = frame.encode();
        self.viewers.retain_mut(|viewer| {
            if viewer.behind {
                return !viewer.frames.is_closed();
            }
            if viewer.queued.load(Ordering::Relaxed) > VIEWER_BYTES {
                viewer.behind = true;
                self.catch_up_at = Some(Instant::now() + VIEWER_RETRY);
                return true;
            }
            viewer.send(bytes.clone())
        });
    }

    /// Brings viewers that fell behind and have read what they had up to date.
    fn catch_up(&mut self, now: Instant) {
        self.viewers.retain_mut(|viewer| {
            if viewer.behind && viewer.queued.load(Ordering::Relaxed) == 0 {
                viewer.behind = false;
                return viewer.send_screen(&mut self.engine);
            }
            true
        });
        self.catch_up_at = self.viewers.iter().any(|viewer| viewer.behind).then_some(now + VIEWER_RETRY);
    }

    pub fn add_viewer(&mut self, mut viewer: Viewer) {
        if viewer.send_screen(&mut self.engine) {
            self.viewers.push(viewer);
        }
        // Reading the whole screen opened its scrollback.
        self.rests_at = Some(Instant::now() + RESTS_AFTER);
    }

    pub fn remove_viewer(&mut self, id: u64) {
        self.viewers.retain(|viewer| viewer.id != id);
    }

    /// Whether the user looks at it anywhere.
    pub fn focused(&self) -> bool {
        self.viewers.iter().any(|viewer| viewer.focused)
    }

    pub fn resize(&mut self, wanted: Size) {
        let old = self.engine.size();
        let cell = if wanted.cell.0 == 0 { old.cell } else { wanted.cell };
        let size = Size { cols: wanted.cols.max(2), rows: wanted.rows.max(1), cell };
        if size != old && self.engine.resize(size).is_ok() {
            self.pty.resize(size);
            self.show(&Frame::Size(size));
        }
    }

    /// Clears it here and for its viewers, and has the shell draw its prompt again.
    pub fn clear(&mut self) {
        self.show(&Frame::Output(Engine::CLEAR.to_vec()));
        self.engine.write(Engine::CLEAR);
    }

    /// Clears it and has the shell write its prompt again.
    pub fn clear_to_prompt(&mut self) {
        self.clear();
        if !self.engine.full_screen() {
            self.pty.write(*b"\x0c");
        }
    }

    fn read(&mut self, output: Vec<u8>) -> Vec<Effect> {
        let effects = self.engine.write(&output);
        let now = Instant::now();
        self.last_output = now;
        self.unsaved_since.get_or_insert(now);
        self.rests_at = Some(now + RESTS_AFTER);
        // Output that never stops must not put the check off for ever.
        self.check_at.get_or_insert(now + CHECK_AFTER_OUTPUT);
        self.show(&Frame::Output(output));
        effects
    }
}

impl Viewer {
    fn send(&self, bytes: Vec<u8>) -> bool {
        self.queued.fetch_add(bytes.len(), Ordering::Relaxed);
        self.frames.send(bytes).is_ok()
    }

    fn send_screen(&mut self, engine: &mut Engine) -> bool {
        let screen = match self.format {
            SnapshotFormat::Native => engine.snapshot(),
            SnapshotFormat::Vt => engine.escape_codes(),
        };
        self.send(Frame::Size(engine.size()).encode())
            && self.send(Frame::Snapshot(screen.unwrap_or_default()).encode())
    }
}

impl Core {
    /// Presses keys in a terminal, one at a time as a person does, and says how long that takes.
    pub(crate) fn press_keys(&mut self, pane: PaneId, keys: &[KeyPress]) -> Result<Duration> {
        let terminal = self.terminal(pane)?;
        let keys = keys.iter().map(|key| terminal.engine.encode_key(key)).collect::<Result<Vec<_>, _>>()?;
        let (input, takes) = (terminal.pty.input(), BETWEEN_KEYS * keys.len() as u32);
        self.runtime.spawn(async move {
            for key in keys {
                let _ = input.send_async(key).await;
                tokio::time::sleep(BETWEEN_KEYS).await;
            }
        });
        Ok(takes)
    }

    /// Does what is due for a terminal: looking at its agent, keeping its screen, and squeezing what it keeps.
    pub(crate) fn attend(&mut self, id: PaneId, now: Instant) {
        let Some(terminal) = self.terminals.get_mut(&id) else { return };
        if terminal.catch_up_at.is_some_and(|at| at <= now) {
            terminal.catch_up(now);
        }
        let rests = terminal.rests_at.is_some_and(|at| at <= now);
        if terminal.unsaved_since.is_some_and(|since| rests || since + UNSAVED_AT_MOST <= now) {
            terminal.unsaved_since = None;
            self.disk.run(crate::persist::saving(id, &mut terminal.engine));
        }
        if rests {
            // A step at a time, with whatever else waits for the core in between.
            terminal.rests_at = terminal.engine.compress().then_some(now);
        }
        if terminal.check_at.take_if(|at| *at <= now).is_some() {
            self.check(id);
        }
    }

    pub(crate) fn program_said(&mut self, id: PaneId, run: u64, from: FromProgram) {
        let Some(terminal) = self.terminals.get_mut(&id).filter(|terminal| terminal.run == run) else { return };
        match from {
            FromProgram::Output(bytes) => {
                for effect in terminal.read(bytes) {
                    self.effect(id, effect);
                }
            }
            FromProgram::Exited(code) => self.exited(id, code),
        }
    }

    fn effect(&mut self, id: PaneId, effect: Effect) {
        let (Some(terminal), Some(pane)) = (self.terminals.get_mut(&id), self.state.panes.get_mut(&id)) else { return };
        match effect {
            Effect::Reply(reply) => terminal.pty.write(reply),
            Effect::Title(title) => {
                let plain = plain_title(&title);
                // A run keeps its own name.
                if !plain.is_empty() && pane.content.run().is_none() {
                    plain.clone_into(&mut pane.title);
                }
                terminal.told.title = title;
                self.changed();
            }
            Effect::Progress(progress) => {
                terminal.told.progress = progress.is_some();
                if let Some(agent) = &mut pane.agent {
                    agent.progress = progress;
                }
                self.changed();
            }
            Effect::Clipboard(text) => self.tell(&Event::Clipboard { text }),
            Effect::Notification { title, body } => {
                if !terminal.focused() {
                    self.notify(Some(id), title, body);
                }
            }
            Effect::Status(None) => terminal.told.reports = false,
            Effect::Status(Some(report)) => self.report(id, report),
            Effect::CommandStarted => terminal.told.command_started = Some(now()),
            Effect::CommandEnded(code) => {
                let took = terminal.told.command_started.take().map(|started| now().saturating_sub(started));
                if !terminal.focused() && took.is_some_and(|took| took > LONG_COMMAND.as_secs()) {
                    let body = match code {
                        Some(0) | None => "Finished".to_owned(),
                        Some(code) => format!("Failed with exit code {code}"),
                    };
                    let title = pane.title.clone();
                    self.notify(Some(id), title, body);
                }
            }
        }
    }

    /// What runs in a pane and would end with it; nothing in a shell at its prompt, nor where the program has ended. It is
    /// asked for as it matters, since a program may start without a word.
    pub(crate) fn runs_in(&self, id: PaneId) -> Option<String> {
        let (terminal, pane) = (self.terminals.get(&id)?, self.state.panes.get(&id)?);
        match pane.exited {
            Some(_) => None,
            None if pane.content.is_shell() => terminal.pty.job(),
            None => Some(pane.title.clone()),
        }
    }

    fn exited(&mut self, id: PaneId, code: i32) {
        self.settle_waits_on_exit(id, code);
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let PaneContent::Terminal { command, run, .. } = &pane.content else { return };
        if command.is_empty() || code == 0 && run.is_none() {
            return self.close_pane(id);
        }
        // What a command that failed or a run wrote stays, to be read and restarted.
        pane.exited = Some(code);
        pane.agent = None;
        self.changed();
    }
}
