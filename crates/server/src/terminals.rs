//! The daemon's terminals: their output, who watches them, and what the agents in them do.

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::{Agent, AgentState, Event, PaneContent, PaneId, paths};
use casterm_term::{Effect, Engine, Size, StatusState};
use tokio::sync::mpsc::UnboundedSender;

use crate::agents::{STATUS_LINES, plain_title};
use crate::core::{Core, Message, now};
use crate::pty::{self, FromProgram, Program, Pty};

pub(crate) struct Terminal {
    pub engine: Engine,
    pub pty: Pty,
    /// Tells this run of the pane's program from the one before.
    run: u64,
    viewers: Vec<Viewer>,
    pub last_output: Instant,
    /// When to look at its processes and screen next; nothing looks while it is quiet.
    pub check_at: Option<Instant>,
    /// Whether its agent reports its state itself, so its screen is not read for it.
    reports: bool,
    title: String,
    progress: bool,
    command_started: Option<Instant>,
    /// Whether an agent that worked looked idle at the last check, which one more confirms.
    settling: bool,
    pub unsaved: bool,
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
const CHECK_AFTER_OUTPUT: Duration = Duration::from_millis(200);
const SETTLED_AFTER: Duration = Duration::from_millis(900);
/// A command that ran this long says when it ends, if the user is elsewhere.
const LONG_COMMAND: Duration = Duration::from_secs(20);

const CLEAR: &[u8] = b"\x1b[H\x1b[2J\x1b[3J";

pub(crate) const DEFAULT_SIZE: Size = Size { cols: 120, rows: 36, cell: (16, 34) };

impl Terminal {
    pub fn new(engine: Engine, pty: Pty, run: u64) -> Self {
        Self {
            engine,
            pty,
            run,
            viewers: Vec::new(),
            last_output: Instant::now(),
            check_at: Some(Instant::now() + CHECK_AFTER_OUTPUT),
            reports: false,
            title: String::new(),
            progress: false,
            command_started: None,
            settling: false,
            unsaved: false,
        }
    }

    fn show(&mut self, frame: &Frame) {
        let bytes = frame.encode();
        self.viewers.retain_mut(|viewer| {
            if viewer.behind {
                return !viewer.frames.is_closed();
            }
            if viewer.queued.load(Ordering::Relaxed) > VIEWER_BYTES {
                viewer.behind = true;
                return true;
            }
            viewer.send(bytes.clone())
        });
    }

    /// Brings viewers that fell behind and have read what they had up to date.
    pub fn catch_up(&mut self) {
        let Self { viewers, engine, .. } = self;
        viewers.retain_mut(|viewer| {
            if viewer.behind && viewer.queued.load(Ordering::Relaxed) == 0 {
                viewer.behind = false;
                return viewer.send_screen(engine);
            }
            true
        });
    }

    pub fn has_viewer_behind(&self) -> bool {
        self.viewers.iter().any(|viewer| viewer.behind)
    }

    pub fn add_viewer(&mut self, mut viewer: Viewer) {
        if viewer.send_screen(&mut self.engine) {
            self.viewers.push(viewer);
        }
    }

    pub fn remove_viewer(&mut self, id: u64) {
        self.viewers.retain(|viewer| viewer.id != id);
    }

    /// Whether the user looks at it anywhere.
    fn focused(&self) -> bool {
        self.viewers.iter().any(|viewer| viewer.focused)
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell: (u16, u16)) {
        let old = self.engine.size();
        let cell = if cell.0 == 0 { old.cell } else { (cell.0.into(), cell.1.into()) };
        let size = Size { cols: cols.max(2), rows: rows.max(1), cell };
        if size == old {
            return;
        }
        if self.engine.resize(size).is_ok() {
            self.pty.resize(size);
            self.show(&Frame::Size {
                cols: size.cols,
                rows: size.rows,
                cell: (size.cell.0 as u16, size.cell.1 as u16),
            });
        }
    }

    /// Clears it here and for its viewers, and has the shell draw its prompt again.
    pub fn clear(&mut self) {
        self.engine.clear();
        self.show(&Frame::Output(CLEAR.to_vec()));
        if !self.engine.full_screen() {
            self.pty.write(*b"\x0c");
        }
    }

    pub fn screen(&self) -> String {
        self.engine.text(None, false).unwrap_or_default()
    }

    fn check_soon(&mut self) {
        let due = Instant::now() + CHECK_AFTER_OUTPUT;
        // Output that never stops must not put the check off for ever.
        self.check_at = Some(self.check_at.map_or(due, |at| at.min(due)));
    }
}

impl Viewer {
    fn send(&self, bytes: Vec<u8>) -> bool {
        self.queued.fetch_add(bytes.len(), Ordering::Relaxed);
        self.frames.send(bytes).is_ok()
    }

    fn send_screen(&mut self, engine: &mut Engine) -> bool {
        let size = engine.size();
        let screen = match self.format {
            SnapshotFormat::Native => engine.snapshot(),
            SnapshotFormat::Vt => engine.escape_codes(),
        };
        let cell = (size.cell.0 as u16, size.cell.1 as u16);
        self.send(Frame::Size { cols: size.cols, rows: size.rows, cell }.encode())
            && self.send(Frame::Snapshot(screen.unwrap_or_default()).encode())
    }
}

impl Core {
    pub(crate) fn start_terminal(&mut self, pane: PaneId, engine: Option<Engine>) -> Result<()> {
        let program = self.program(pane)?;
        let engine = match engine {
            Some(engine) => engine,
            None => Engine::new(DEFAULT_SIZE, self.config.scrollback, &self.colors)?,
        };
        let (run, deliver) = self.deliver(pane);
        let pty = Pty::start(program, engine.size(), deliver).context("the program does not start")?;
        self.terminals.insert(pane, Terminal::new(engine, pty, run));
        Ok(())
    }

    /// Starts a terminal's program again in its pane, over what the last one wrote.
    pub(crate) fn restart(&mut self, pane: PaneId) -> Result<()> {
        let old = self.terminals.remove(&pane).context("no such terminal")?;
        old.pty.hang_up();
        let Terminal { engine, viewers, .. } = old;
        self.start_terminal(pane, Some(engine))?;
        if let Some(terminal) = self.terminals.get_mut(&pane) {
            terminal.viewers = viewers;
            terminal.clear();
        }
        if let Some(pane) = self.state.panes.get_mut(&pane) {
            pane.exited = None;
        }
        self.changed();
        Ok(())
    }

    /// Where a terminal's reader hands over what its program writes.
    pub(crate) fn deliver(&mut self, pane: PaneId) -> (u64, impl Fn(FromProgram) + Send + use<>) {
        self.last_run += 1;
        let (messages, run) = (self.messages.clone(), self.last_run);
        let deliver = move |from| {
            let _ = messages.send(Message::Program(pane, run, from));
        };
        (run, deliver)
    }

    fn program(&self, id: PaneId) -> Result<Program> {
        let pane = self.state.panes.get(&id).context("no such pane")?;
        let PaneContent::Terminal { command, env, .. } = &pane.content else {
            return Err(anyhow!("pane {id} is no terminal"));
        };
        let shell = self.config.shell();
        let mut program = Command::new(&shell);
        if command.is_empty() {
            program.arg("-l");
        } else {
            // Through the user's login shell, so the command has the PATH and variables it has when typed.
            program.args(["-l", "-i", "-c", &format!("exec {}", shell_words(command))]);
        }
        if shell.file_name().is_some_and(|name| name == "zsh") {
            if let Some(folder) = std::env::var_os("ZDOTDIR") {
                program.env("CASTERM_ZDOTDIR", folder);
            }
            program.env("ZDOTDIR", paths::home().join("shell/zsh"));
        }
        let binary = std::env::current_exe().unwrap_or_default();
        let mut path = std::env::var_os("PATH").unwrap_or_default();
        path.push(":");
        path.push(binary.parent().unwrap_or(&binary));
        program
            .env("PATH", path)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "casterm")
            .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
            .env(paths::SOCKET_VAR, paths::socket())
            .envs(env)
            .env(paths::PANE_VAR, id.to_string());
        // Variables of a terminal the daemon was started from would mislead programs.
        for variable in [
            "TMUX",
            "TMUX_PANE",
            "HERDR_ENV",
            "HERDR_PANE_ID",
            "HERDR_SOCKET_PATH",
            "TERN_PANE",
            "KITTY_WINDOW_ID",
            "WEZTERM_PANE",
            "ITERM_SESSION_ID",
            "VSCODE_INJECTION",
        ] {
            program.env_remove(variable);
        }
        Ok(Program { command: program, cwd: pane.cwd.clone() })
    }

    pub(crate) fn program_said(&mut self, id: PaneId, run: u64, from: FromProgram) {
        if self.terminals.get(&id).is_none_or(|terminal| terminal.run != run) {
            return;
        }
        match from {
            FromProgram::Output(bytes) => self.output(id, bytes),
            FromProgram::Exited(code) => self.exited(id, code),
        }
    }

    fn output(&mut self, id: PaneId, bytes: Vec<u8>) {
        let Some(terminal) = self.terminals.get_mut(&id) else { return };
        let effects = terminal.engine.write(&bytes);
        terminal.last_output = Instant::now();
        terminal.unsaved = true;
        terminal.show(&Frame::Output(bytes));
        terminal.check_soon();
        for effect in effects {
            self.effect(id, effect);
        }
    }

    fn effect(&mut self, id: PaneId, effect: Effect) {
        let Some(terminal) = self.terminals.get_mut(&id) else { return };
        match effect {
            Effect::Reply(reply) => terminal.pty.write(reply),
            Effect::Title(title) => {
                let plain = plain_title(&title).trim().to_owned();
                terminal.title = title;
                self.set_title(id, plain);
            }
            Effect::Progress(progress) => {
                terminal.progress = progress.is_some();
                if let Some(agent) = self.state.panes.get_mut(&id).and_then(|pane| pane.agent.as_mut())
                    && agent.progress != progress
                {
                    agent.progress = progress;
                    self.changed();
                }
            }
            Effect::Clipboard(text) => self.tell(&Event::Clipboard { text }),
            Effect::Notification { title, body } => {
                if !terminal.focused() {
                    self.notify(Some(id), title, body);
                }
            }
            Effect::Status(None) => terminal.reports = false,
            Effect::Status(Some(status)) => {
                let state = match status.state {
                    StatusState::Idle => AgentState::Idle,
                    StatusState::Working => AgentState::Working,
                    StatusState::Blocked => AgentState::Blocked,
                    StatusState::Done => AgentState::Done,
                    StatusState::Failed => AgentState::Failed,
                };
                self.report(id, Some(status.app), state, Some(status.message), status.progress, None);
            }
            Effect::CommandStarted => terminal.command_started = Some(Instant::now()),
            Effect::CommandEnded(code) => {
                let took = terminal.command_started.take().map(|started| started.elapsed());
                if !terminal.focused() && took.is_some_and(|took| took > LONG_COMMAND) {
                    let title = self.state.panes.get(&id).map(|pane| pane.title.clone()).unwrap_or_default();
                    let body = match code {
                        Some(0) | None => "Finished".to_owned(),
                        Some(code) => format!("Failed with exit code {code}"),
                    };
                    self.notify(Some(id), title, body);
                }
            }
            Effect::Bell | Effect::Cwd(_) => {}
        }
    }

    fn set_title(&mut self, id: PaneId, title: String) {
        if let Some(pane) = self.state.panes.get_mut(&id)
            // A run keeps its own name.
            && !matches!(&pane.content, PaneContent::Terminal { run: Some(_), .. })
            && !title.is_empty()
            && pane.title != title
        {
            pane.title = title;
            self.changed();
        }
    }

    /// An agent's word about itself, which outranks what its screen looks like.
    pub(crate) fn report(
        &mut self,
        id: PaneId,
        name: Option<String>,
        state: AgentState,
        message: Option<String>,
        progress: Option<u8>,
        resume: Option<Vec<String>>,
    ) {
        if let Some(terminal) = self.terminals.get_mut(&id) {
            terminal.reports = true;
        }
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let known = pane.agent.take();
        let name = name.filter(|name| !name.is_empty()).or_else(|| known.as_ref().map(|agent| agent.name.clone()));
        let since = known.as_ref().map_or_else(now, |agent| agent.since);
        pane.agent = Some(Agent {
            name: name.unwrap_or_else(|| "agent".into()),
            state: known.as_ref().map_or(AgentState::Idle, |agent| agent.state),
            message: message.filter(|message| !message.is_empty()),
            progress,
            since,
            resume: resume.or_else(|| known.and_then(|agent| agent.resume)),
        });
        self.changed();
        self.agent_is(id, state);
    }

    /// Moves an agent to a state, telling the user when it wants them and they are elsewhere.
    fn agent_is(&mut self, id: PaneId, state: AgentState) {
        let focused = self.terminals.get(&id).is_some_and(|terminal| terminal.focused());
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let Some(agent) = pane.agent.as_mut() else { return };
        // News the user sees as it happens is no news.
        let finished = agent.state == AgentState::Working && state == AgentState::Idle;
        let state = match state {
            AgentState::Done | AgentState::Failed if focused => AgentState::Idle,
            AgentState::Idle if finished && !focused => AgentState::Done,
            // An idle report does not take back news the user has not seen.
            AgentState::Idle if !focused && agent.state.wants_user() && agent.state != AgentState::Blocked => {
                agent.state
            }
            state => state,
        };
        if agent.state == state {
            return;
        }
        agent.state = state;
        agent.since = now();
        let (name, message) = (agent.name.clone(), agent.message.clone());
        let title = pane.title.clone();
        self.changed();
        if !focused && state.wants_user() {
            let what = match state {
                AgentState::Blocked => "asks",
                AgentState::Failed => "failed",
                _ => "is done",
            };
            self.notify(Some(id), format!("{name} {what}"), message.unwrap_or(title));
        }
    }

    /// Looks at what runs in a terminal and where, and at its screen for an agent that does not report itself.
    pub(crate) fn check(&mut self, id: PaneId) {
        let Some(terminal) = self.terminals.get_mut(&id) else { return };
        terminal.check_at = None;
        let foreground = terminal.pty.foreground().unwrap_or(terminal.pty.pid);
        let arguments = pty::arguments(foreground);
        let folder = pty::folder(foreground).or_else(|| pty::folder(terminal.pty.pid));
        let at_prompt = foreground == terminal.pty.pid;

        if let Some(pane) = self.state.panes.get_mut(&id) {
            // A command's own folder is where it starts again; a shell is wherever the user went.
            let is_shell = matches!(&pane.content, PaneContent::Terminal { command, .. } if command.is_empty());
            if let Some(folder) = folder.filter(|folder| is_shell && *folder != pane.cwd) {
                pane.cwd = folder;
                self.state_changed = true;
            }
            let is_run = matches!(&pane.content, PaneContent::Terminal { run: Some(_), .. });
            if terminal.title.is_empty() && !is_run {
                let program = arguments.first().map(|program| program.trim_start_matches('-'));
                let program = program.and_then(|program| program.rsplit('/').next()).unwrap_or("terminal");
                if pane.title != program {
                    pane.title = program.to_owned();
                    self.state_changed = true;
                }
            }
        }

        let known = self.agents.of_process(&arguments).map(|agent| agent.name.clone());
        let had = self.state.panes.get(&id).and_then(|pane| pane.agent.as_ref()).map(|agent| agent.name.clone());
        match (&known, had) {
            (None, Some(_)) if at_prompt => {
                // Back at the shell: the agent ended.
                terminal.reports = false;
                terminal.settling = false;
                terminal.title.clear();
                terminal.check_at = Some(Instant::now() + SETTLED_AFTER);
                if let Some(pane) = self.state.panes.get_mut(&id) {
                    pane.agent = None;
                }
                self.state_changed = true;
            }
            (Some(name), had) if had.as_ref() != Some(name) && !terminal.reports => {
                let agent = Agent {
                    name: name.clone(),
                    state: AgentState::Idle,
                    message: None,
                    progress: None,
                    since: now(),
                    resume: None,
                };
                if let Some(pane) = self.state.panes.get_mut(&id) {
                    pane.agent = Some(agent);
                }
                self.state_changed = true;
            }
            _ => {}
        }

        if let Some(known) = known.and_then(|name| self.agents.named(&name))
            && !terminal.reports
        {
            let screen = terminal.engine.text(Some(STATUS_LINES), false).unwrap_or_default();
            let state = known.read(&terminal.title, &screen, terminal.progress);
            let was_working = self
                .state
                .panes
                .get(&id)
                .and_then(|pane| pane.agent.as_ref())
                .is_some_and(|agent| agent.state == AgentState::Working);
            if state == AgentState::Idle && was_working && !terminal.settling {
                terminal.settling = true;
                terminal.check_at = Some(Instant::now() + SETTLED_AFTER);
            } else {
                terminal.settling = false;
                self.agent_is(id, state);
            }
        }
        self.check_branch(id);
        self.settle_waits();
    }

    /// The user is in a pane, or left it: its agent's news is seen.
    pub(crate) fn pane_focused(&mut self, id: PaneId, viewer: u64, focused: bool) {
        let viewers = self.terminals.get_mut(&id).into_iter().flat_map(|terminal| &mut terminal.viewers);
        viewers.filter(|it| it.id == viewer).for_each(|it| it.focused = focused);
        let Some(agent) = self.state.panes.get_mut(&id).and_then(|pane| pane.agent.as_mut()) else { return };
        if focused && matches!(agent.state, AgentState::Done | AgentState::Failed) {
            agent.state = AgentState::Idle;
            agent.since = now();
            self.changed();
        }
    }

    fn exited(&mut self, id: PaneId, code: i32) {
        let Some(terminal) = self.terminals.get_mut(&id) else { return };
        terminal.show(&Frame::Exited(code));
        self.settle_waits_on_exit(id, code);
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let PaneContent::Terminal { command, run, .. } = &pane.content else { return };
        if command.is_empty() || code == 0 && run.is_none() {
            self.close_pane(id);
        } else {
            // What a command that failed or a run wrote stays, to be read and restarted.
            pane.exited = Some(code);
            pane.agent = None;
            self.changed();
        }
    }
}

/// A command line a shell reads back as exactly these words.
pub(crate) fn shell_words(words: &[String]) -> String {
    let quote = |word: &String| {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c);
        if !word.is_empty() && word.chars().all(plain) {
            word.clone()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    };
    words.iter().map(quote).collect::<Vec<_>>().join(" ")
}
