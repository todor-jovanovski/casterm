//! The debugger: one debugged program for each project, through the debug adapter of its language.
//!
//! js-debug makes a session of its own for each process it follows, which it asks its client to open; those are
//! further connections here, and the one that stopped last is the one steps and values are about.

mod answers;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use casterm_proto::PaneId;
use casterm_proto::debugger::{Breakpoint, DebuggerState, Exceptions, Frame, Program, Variable};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::languages::KNOWN;
use crate::launch::{Host, Launch};
use crate::tools::Tool;
use crate::wire::{self, Peer, lock};

const CONNECT_WITHIN: Duration = Duration::from_secs(10);
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
/// How long a program may take to end before its adapter is ended with it.
const ENDS_WITHIN: Duration = Duration::from_secs(1);
/// How long a command goes on once what it ran has ended, such as to say which tests failed.
const LAST_WORDS_WITHIN: Duration = Duration::from_secs(15);
/// What a program wrote last, as much as is kept.
const OUTPUT: usize = 200_000;
/// A program has started once it has written nothing for a moment, or after `STARTS_WITHIN` at last.
const STARTS_WITHIN: Duration = Duration::from_secs(15);
const STARTED: Duration = Duration::from_millis(1500);

#[derive(Clone)]
pub struct Debugger(Arc<Inner>);

struct Inner {
    /// Those that go on, by where their projects start.
    sessions: Mutex<HashMap<PathBuf, Arc<Session>>>,
    /// The last start or end asked for in each project. One before it that is still being built goes no further.
    turns: watch::Sender<HashMap<PathBuf, u64>>,
    /// What everyone sees.
    state: watch::Sender<DebuggerState>,
    outputs: Mutex<HashMap<PathBuf, Output>>,
}

/// How much a program wrote, how much of that agents have read, and when it wrote last.
struct Output {
    written: usize,
    read: usize,
    at: Instant,
}

/// What is to be debugged.
pub struct Start {
    /// Where its project starts.
    pub root: PathBuf,
    pub name: String,
    pub cwd: PathBuf,
    pub launch: Launch,
    /// The pane of the agent that debugs it.
    pub agent: Option<PaneId>,
}

/// How a program goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    Over,
    Into,
    Out,
}

struct Session {
    root: PathBuf,
    /// The process that ran already as the debugger came to it.
    attached_to: Option<i32>,
    port: Option<u16>,
    connections: Mutex<Vec<Arc<Connection>>>,
    /// The connection that stopped last, and the thread it stopped in.
    stopped: Mutex<Option<(Arc<Connection>, i64)>>,
    ended: watch::Sender<bool>,
}

struct Connection {
    peer: Peer,
    ready: watch::Sender<bool>,
    /// The filters the adapter has for exceptions.
    filters: Mutex<Vec<String>>,
    /// Whether the adapter only stops at a breakpoint that is to write something.
    only_stops: AtomicBool,
    /// The places of breakpoints, by the adapter's numbers for them.
    places: Mutex<HashMap<i64, (PathBuf, u32)>>,
}

fn go_on(program: &mut Program) {
    program.stopped = None;
    program.frames.clear();
    program.variables.clear();
}

impl Default for Debugger {
    fn default() -> Self {
        let (sessions, outputs) = (Mutex::default(), Mutex::default());
        Self(Arc::new(Inner { sessions, turns: watch::Sender::default(), state: watch::Sender::default(), outputs }))
    }
}

impl Debugger {
    pub fn state(&self) -> DebuggerState {
        self.0.state.borrow().clone()
    }

    /// Tells of changes. A program that writes a lot makes many, of which only the last counts.
    pub fn changes(&self) -> watch::Receiver<DebuggerState> {
        self.0.state.subscribe()
    }

    fn change(&self, change: impl FnOnce(&mut DebuggerState)) {
        self.0.state.send_modify(change);
    }

    fn change_program(&self, root: &Path, change: impl FnOnce(&mut Program)) {
        self.change(|state| {
            if let Some(program) = state.programs.iter_mut().find(|program| program.root == root) {
                change(program);
            }
        });
    }

    fn write(&self, root: &Path, words: &str) {
        if let Some(output) = lock(&self.0.outputs).get_mut(root) {
            (output.written, output.at) = (output.written + words.len(), Instant::now());
        }
        self.change_program(root, |program| {
            program.output.push_str(words);
            let cut = program.output.ceil_char_boundary(program.output.len().saturating_sub(OUTPUT));
            program.output.drain(..cut);
        });
    }

    /// Starts a program under its language's debugger, in place of the one its project debugs now.
    pub async fn start(&self, start: Start) -> Result<()> {
        let Start { root, name, cwd, mut launch, agent } = start;
        let adapter = KNOWN.adapters.iter().find(|it| it.name == launch.adapter).context("no such adapter")?;
        let Some(debugger) = adapter.find(&cwd).or_else(|| from_xcode(&adapter.command[0])) else {
            let install = adapter.install().unwrap_or_default();
            bail!("the debugger for {} is not installed; install it with: {install}", launch.adapter);
        };
        let turn = self.take_turn(&root);
        self.end_session(&root).await;
        lock(&self.0.outputs).insert(root.clone(), Output { written: 0, read: 0, at: Instant::now() });
        self.change(|state| {
            state.programs.retain(|program| program.root != root);
            state.programs.push(Program { root: root.clone(), name, agent, runs: true, ..Program::default() });
        });
        let start = async {
            let host = launch.build(&cwd, |words| self.write(&root, words)).await?;
            let adapter = Adapter::start(adapter, &debugger, &cwd).await?;
            self.launch_with(&root, turn, launch.config, host, adapter).await
        };
        let mut turns = self.0.turns.subscribe();
        let started = tokio::select! {
            started = start => started,
            _ = turns.wait_for(|turns| turns.get(&root) != Some(&turn)) => {
                bail!("it was stopped, or started again, before it ran");
            }
        };
        if let Err(error) = &started {
            self.write(&root, &format!("{error:#}\n"));
            self.change_program(&root, |program| program.runs = false);
        }
        started
    }

    /// Overtakes whatever is starting in a project.
    fn take_turn(&self, root: &Path) -> u64 {
        // Under this lock, so that a session is either there to be ended or is not let in any more.
        let _sessions = lock(&self.0.sessions);
        let mut turn = 0;
        self.0.turns.send_modify(|turns| {
            let last = turns.entry(root.to_owned()).or_default();
            *last += 1;
            turn = *last;
        });
        turn
    }

    /// Has an adapter that runs debug a program, whose session lasts from now on.
    async fn launch_with(
        &self,
        root: &Path,
        turn: u64,
        config: Value,
        host: Option<Host>,
        Adapter { mut child, port, ends }: Adapter,
    ) -> Result<()> {
        let session = Arc::new(Session {
            root: root.to_owned(),
            attached_to: config["processId"].as_i64().and_then(|process| process.try_into().ok()),
            port,
            connections: Mutex::default(),
            stopped: Mutex::default(),
            ended: watch::Sender::new(false),
        });
        let connection = self.listen(&session, ends);
        {
            let mut sessions = lock(&self.0.sessions);
            ensure!(self.0.turns.borrow().get(root) == Some(&turn), "it was stopped, or started again, before it ran");
            sessions.insert(root.to_owned(), session.clone());
        }
        let host = host.map(|host| self.hear(root, host));
        let (debugger, watched) = (self.clone(), session.clone());
        tokio::spawn(async move {
            // The adapter lives as long as its session, and the other way round.
            let mut ended = watched.ended.subscribe();
            tokio::select! {
                _ = child.wait() => {}
                _ = ended.wait_for(|ended| *ended) => {}
            }
            drop(child);
            if let Some(mut host) = host {
                if let Ok(Ok(Some(code))) = tokio::time::timeout(LAST_WORDS_WITHIN, &mut host).await {
                    debugger.change_program(&watched.root, |it| it.exit_code = Some(code.into()));
                }
                host.abort();
            }
            debugger.over(&watched);
        });
        self.launch(&connection, config).await
    }

    /// Writes down what the command says that runs what is debugged, until it ends, with its exit code.
    fn hear(&self, root: &Path, host: Host) -> JoinHandle<Option<i32>> {
        let (debugger, root, Host { mut child, mut lines }) = (self.clone(), root.to_owned(), host);
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                debugger.write(&root, &format!("{line}\n"));
            }
            child.wait().await.ok()?.code()
        })
    }

    /// Takes a connection to the adapter, whose events change the state.
    fn listen(
        &self,
        session: &Arc<Session>,
        (peer, mut received): (Peer, UnboundedReceiver<Value>),
    ) -> Arc<Connection> {
        let ready = watch::Sender::new(false);
        let (filters, only_stops, places) = (Mutex::default(), AtomicBool::default(), Mutex::default());
        let connection = Arc::new(Connection { peer, ready, filters, only_stops, places });
        lock(&session.connections).push(connection.clone());
        let (debugger, session, listening) = (self.clone(), session.clone(), connection.clone());
        tokio::spawn(async move {
            while let Some(message) = received.recv().await {
                debugger.receive(&session, &listening, message);
            }
            listening.peer.ended();
            let left = {
                let mut connections = lock(&session.connections);
                connections.retain(|connection| !Arc::ptr_eq(connection, &listening));
                connections.len()
            };
            if left == 0 {
                session.ended.send_replace(true);
            }
        });
        connection
    }

    async fn launch(&self, connection: &Arc<Connection>, config: Value) -> Result<()> {
        let abilities = connection
            .ask(
                "initialize",
                json!({
                    "clientID": "casterm", "adapterID": config["type"], "pathFormat": "path", "linesStartAt1": true,
                    "columnsStartAt1": true, "supportsVariableType": true, "supportsStartDebuggingRequest": true,
                }),
            )
            .await?;
        // Its answer may only come once the breakpoints are set, which wait for the adapter to be ready.
        let request = config["request"].as_str().unwrap_or("launch").to_owned();
        let (asking, (outcome, mut launched)) = (connection.clone(), watch::channel(None));
        tokio::spawn(async move {
            let answer = asking.ask(&request, config).await;
            outcome.send_replace(Some(answer.map(drop).map_err(|error| format!("{error:#}"))));
        });
        let mut ready = connection.ready.subscribe();
        tokio::select! {
            ready = tokio::time::timeout(ANSWER_WITHIN, ready.wait_for(|ready| *ready)) => {
                ready.context("the debugger is not ready in time")??;
            }
            Ok(failed) = launched.wait_for(|outcome| matches!(outcome, Some(Err(_)))) => {
                bail!("{}", failed.clone().and_then(Result::err).unwrap_or_default());
            }
        }
        let files: BTreeSet<PathBuf> = self.state().breakpoints.into_iter().map(|it| it.path).collect();
        for path in files {
            self.set_breakpoints(connection, &path).await?;
        }
        let filters = abilities["exceptionBreakpointFilters"].as_array().into_iter().flatten();
        *lock(&connection.filters) = filters.filter_map(|it| it["filter"].as_str()).map(str::to_owned).collect();
        connection.only_stops.store(abilities["supportsLogPoints"] != true, Ordering::Relaxed);
        connection.stop_at(self.state().exceptions).await.ok();
        if abilities["supportsConfigurationDoneRequest"] == true {
            connection.ask("configurationDone", json!({})).await?;
        }
        let launched = launched.wait_for(Option::is_some).await?.clone();
        launched.unwrap_or(Ok(())).map_err(|error| anyhow!(error))
    }

    fn receive(&self, session: &Arc<Session>, connection: &Arc<Connection>, mut message: Value) {
        match message["type"].as_str() {
            Some("response") => {
                let answer = if message["success"] == true {
                    Ok(message["body"].take())
                } else {
                    let detail = message["body"]["error"]["format"].as_str().or(message["message"].as_str());
                    Err(anyhow!("{}", detail.unwrap_or("the debugger refused")))
                };
                connection.peer.answered(message["request_seq"].as_i64(), answer);
            }
            Some("request") => {
                let follows = message["command"] == "startDebugging";
                connection.peer.tell(json!({
                    "seq": connection.peer.next_id(), "type": "response", "request_seq": message["seq"],
                    "command": message["command"], "success": follows, "body": {},
                }));
                if follows {
                    let mut config = message["arguments"]["configuration"].take();
                    config["request"] = message["arguments"]["request"].take();
                    self.follow(session.clone(), config);
                }
            }
            Some("event") => self.event(session, connection, &message),
            _ => {}
        }
    }

    /// Opens a session of its own for a process the adapter follows.
    fn follow(&self, session: Arc<Session>, config: Value) {
        let Some(port) = session.port else { return };
        let (debugger, root) = (self.clone(), session.root.clone());
        // Boxed, since following a process leads back here.
        let following: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            let followed = async {
                let (read, write) = reach(port).await?.into_split();
                let connection = debugger.listen(&session, wire::connect(read, write));
                debugger.launch(&connection, config).await
            };
            if let Err(error) = followed.await {
                debugger.write(&root, &format!("{error:#}\n"));
            }
        });
        tokio::spawn(following);
    }

    fn event(&self, session: &Arc<Session>, connection: &Arc<Connection>, message: &Value) {
        let body = &message["body"];
        match message["event"].as_str() {
            Some("initialized") => drop(connection.ready.send_replace(true)),
            Some("output") if body["category"] != "telemetry" => {
                let words = body["output"].as_str().unwrap_or_default();
                // netcoredbg says so of every library.
                if !words.starts_with("You are debugging a Release build of") {
                    self.write(&session.root, words);
                }
            }
            Some("stopped") => {
                let thread = body["threadId"].as_i64().unwrap_or(1);
                *lock(&session.stopped) = Some((connection.clone(), thread));
                let says = |what: &str| body[what].as_str().filter(|it| !it.is_empty()).map(str::to_owned);
                let why = says("description").or_else(|| says("reason")).unwrap_or_else(|| "stopped".into());
                let (is_exception, is_breakpoint) = (body["reason"] == "exception", body["reason"] == "breakpoint");
                let why = match says("text").filter(|text| is_exception && !why.contains(text)) {
                    Some(text) => format!("{why}: {text}"),
                    None => why,
                };
                let (debugger, session) = (self.clone(), session.clone());
                tokio::spawn(async move {
                    if !(is_breakpoint && debugger.write_instead(&session).await) {
                        debugger.show_stop(&session, is_exception, why).await;
                    }
                });
            }
            Some("continued") => self.goes_on(session),
            Some("exited") => self.change_program(&session.root, |it| it.exit_code = body["exitCode"].as_i64()),
            // js-debug only knows whether it can set one once it has loaded the file.
            Some("breakpoint") => {
                let place = body["breakpoint"]["id"].as_i64().and_then(|id| lock(&connection.places).get(&id).cloned());
                if let Some((path, line)) = place.filter(|_| body["breakpoint"]["verified"] == true) {
                    self.change(|state| {
                        let its = |it: &&mut Breakpoint| it.path == path && it.line == line;
                        if let Some(breakpoint) = state.breakpoints.iter_mut().find(its) {
                            breakpoint.verified = true;
                        }
                    });
                }
            }
            Some("terminated") => {
                // One followed process's end is not the program's.
                let first = lock(&session.connections).first().is_some_and(|first| Arc::ptr_eq(first, connection));
                if first {
                    session.ended.send_replace(true);
                }
            }
            _ => {}
        }
    }

    /// Writes what a breakpoint is to write and goes on, for an adapter that only stops there. Says whether it was one.
    async fn write_instead(&self, session: &Session) -> bool {
        let Some((connection, thread)) = lock(&session.stopped).clone() else { return false };
        if !connection.only_stops.load(Ordering::Relaxed) {
            return false;
        }
        let stack = connection.ask("stackTrace", json!({ "threadId": thread, "levels": 1 })).await.unwrap_or_default();
        let (top, breakpoints) = (&stack["stackFrames"][0], self.state().breakpoints);
        let is_there = |it: &Breakpoint| top["source"]["path"] == json!(it.path) && top["line"] == it.line;
        let Some(log) = breakpoints.into_iter().find(is_there).and_then(|it| it.log) else { return false };
        let mut words = String::new();
        for part in log.split_inclusive('}') {
            let (said, expression) = part.trim_end_matches('}').split_once('{').unwrap_or((part, ""));
            words.push_str(said);
            if !expression.is_empty() {
                let asked = json!({ "expression": expression, "frameId": top["id"], "context": "watch" });
                let value = connection.ask("evaluate", asked).await;
                words.push_str(&value.map_or_else(
                    |error| format!("({error:#})"),
                    |it| it["result"].as_str().unwrap_or_default().to_owned(),
                ));
            }
        }
        self.write(&session.root, &format!("{words}\n"));
        *lock(&session.stopped) = None;
        connection.ask("continue", json!({ "threadId": thread })).await.is_ok()
    }

    async fn show_stop(&self, session: &Session, is_exception: bool, mut why: String) {
        let Some((connection, thread)) = lock(&session.stopped).clone() else { return };
        if is_exception && let Ok(info) = connection.ask("exceptionInfo", json!({ "threadId": thread })).await {
            let line = |words: &Value| words.as_str()?.lines().next().filter(|it| !it.is_empty()).map(str::to_owned);
            // Python's comes with a note about itself.
            let kind = line(&info["details"]["typeName"]).and_then(|it| Some(it.split("  ").next()?.to_owned()));
            let words = line(&info["details"]["message"]).or(line(&info["description"])).or(line(&info["exceptionId"]));
            why = match (kind, words) {
                (Some(kind), Some(words)) if !words.contains(&kind) => format!("{kind}: {words}"),
                (kind, words) => words.or(kind).unwrap_or(why),
            };
        }
        let stack = connection.ask("stackTrace", json!({ "threadId": thread, "levels": 50 })).await.unwrap_or_default();
        let frames: Vec<Frame> = stack["stackFrames"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|frame| Frame {
                id: frame["id"].as_i64().unwrap_or(0),
                name: frame["name"].as_str().unwrap_or_default().into(),
                path: frame["source"]["path"].as_str().map(PathBuf::from),
                line: frame["line"].as_u64().unwrap_or(0) as u32,
            })
            .collect();
        let variables = match frames.first() {
            Some(frame) => connection.locals(frame.id).await,
            None => Vec::new(),
        };
        // It may have gone on meanwhile.
        let is_still = lock(&session.stopped).as_ref().is_some_and(|(it, _)| Arc::ptr_eq(it, &connection));
        if is_still {
            self.change_program(&session.root, |program| {
                program.stopped = Some(why);
                program.frames = frames;
                program.variables = variables;
            });
        }
    }

    fn goes_on(&self, session: &Session) {
        *lock(&session.stopped) = None;
        self.change_program(&session.root, go_on);
    }

    fn over(&self, session: &Arc<Session>) {
        let mut sessions = lock(&self.0.sessions);
        if sessions.get(&session.root).is_some_and(|now| Arc::ptr_eq(now, session)) {
            sessions.remove(&session.root);
            self.change_program(&session.root, |program| {
                go_on(program);
                program.runs = false;
            });
        }
    }

    /// The program of the project a folder is in.
    fn session(&self, folder: &Path) -> Result<Arc<Session>> {
        let root = self.state().program(folder).map(|program| program.root.clone());
        root.and_then(|root| lock(&self.0.sessions).get(&root).cloned()).context("nothing is being debugged")
    }

    fn stopped(&self, folder: &Path) -> Result<(Arc<Session>, Arc<Connection>, i64)> {
        let session = self.session(folder)?;
        let (connection, thread) = lock(&session.stopped).clone().context("the program is running")?;
        Ok((session, connection, thread))
    }

    pub async fn step(&self, folder: &Path, step: Step) -> Result<()> {
        let (session, connection, thread) = self.stopped(folder)?;
        let command = match step {
            Step::Continue => "continue",
            Step::Over => "next",
            Step::Into => "stepIn",
            Step::Out => "stepOut",
        };
        // Before it is asked, as the next stop may come before the answer.
        self.goes_on(&session);
        connection.ask(command, json!({ "threadId": thread })).await.map(drop)
    }

    pub async fn pause(&self, folder: &Path) -> Result<()> {
        let session = self.session(folder)?;
        let connection = lock(&session.connections).last().cloned().context("nothing runs")?;
        let threads = connection.ask("threads", json!({})).await?;
        let thread = threads["threads"][0]["id"].as_i64().context("the program has no threads")?;
        connection.ask("pause", json!({ "threadId": thread })).await.map(drop)
    }

    /// Ends the program of a project, if it debugs one, also while that is still being built.
    pub async fn end(&self, folder: &Path) {
        let Some(root) = self.state().program(folder).map(|program| program.root.clone()) else { return };
        self.take_turn(&root);
        self.end_session(&root).await;
        self.change_program(&root, |program| (program.runs, program.exit_code) = (false, None));
    }

    async fn end_session(&self, root: &Path) {
        let Some(session) = lock(&self.0.sessions).get(root).cloned() else { return };
        let first = lock(&session.connections).first().cloned();
        if let Some(connection) = first {
            let end = connection.ask("disconnect", json!({ "terminateDebuggee": true }));
            let _ = tokio::time::timeout(ENDS_WITHIN, end).await;
        }
        // A debugger that lets go of a process it did not start may leave that where it was stopped, for ever.
        if let Some(process) = session.attached_to {
            // SAFETY: a signal to a process that is gone does nothing.
            unsafe { libc::kill(process, libc::SIGKILL) };
        }
        session.ended.send_replace(true);
        // What begins next is another one.
        self.over(&session);
    }

    pub async fn end_all(&self) {
        for program in self.state().programs {
            self.end(&program.root).await;
        }
    }

    /// Waits until a program stops or ends, and says whether it did in time.
    pub async fn rests(&self, folder: &Path, within: Duration) -> bool {
        let mut changes = self.changes();
        let rests = |state: &DebuggerState| state.program(folder).is_none_or(|it| !it.runs || it.stopped.is_some());
        tokio::time::timeout(within, changes.wait_for(rests)).await.is_ok()
    }

    /// Waits until a program that has just started stops, ends, or has said what it says as it starts.
    pub async fn starts(&self, root: &Path) {
        let began = Instant::now();
        while began.elapsed() < STARTS_WITHIN && !self.rests(root, Duration::from_millis(100)).await {
            let quiet = lock(&self.0.outputs).get(root).map_or(STARTED, |output| output.at.elapsed());
            if began.elapsed() >= STARTED && quiet >= STARTED {
                break;
            }
        }
    }

    pub async fn variables(&self, folder: &Path, reference: i64) -> Result<Vec<Variable>> {
        self.stopped(folder)?.1.variables(reference).await
    }

    /// Sets a breakpoint, in place of the one its line has.
    pub async fn set(&self, breakpoint: Breakpoint) -> Result<()> {
        let path = breakpoint.path.clone();
        self.change(|state| {
            state.breakpoints.retain(|it| (&it.path, it.line) != (&breakpoint.path, breakpoint.line));
            state.breakpoints.push(breakpoint);
        });
        self.tell_breakpoints(&path).await
    }

    /// Removes a breakpoint, and says whether there was one.
    pub async fn clear(&self, path: &Path, line: u32) -> Result<bool> {
        let mut was = false;
        self.change(|state| {
            let before = state.breakpoints.len();
            state.breakpoints.retain(|it| it.path != path || it.line != line);
            was = state.breakpoints.len() < before;
        });
        self.tell_breakpoints(path).await?;
        Ok(was)
    }

    pub async fn stop_at(&self, exceptions: Exceptions) -> Result<()> {
        self.change(|state| state.exceptions = exceptions);
        for connection in self.connections() {
            connection.stop_at(exceptions).await?;
        }
        Ok(())
    }

    fn connections(&self) -> Vec<Arc<Connection>> {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        sessions.iter().flat_map(|session| lock(&session.connections).clone()).collect()
    }

    async fn tell_breakpoints(&self, path: &Path) -> Result<()> {
        for connection in self.connections() {
            self.set_breakpoints(&connection, path).await?;
        }
        Ok(())
    }

    async fn set_breakpoints(&self, connection: &Connection, path: &Path) -> Result<()> {
        let mine: Vec<Breakpoint> = self.state().breakpoints.into_iter().filter(|it| it.path == path).collect();
        let wanted: Vec<Value> = mine
            .iter()
            .map(|it| {
                let mut wanted = json!({ "line": it.line });
                if let Some(condition) = &it.condition {
                    wanted["condition"] = json!(condition);
                }
                if let Some(log) = &it.log {
                    wanted["logMessage"] = json!(log);
                }
                wanted
            })
            .collect();
        let answer =
            connection.ask("setBreakpoints", json!({ "source": { "path": path }, "breakpoints": wanted })).await?;
        for (mine, set) in mine.iter().zip(answer["breakpoints"].as_array().into_iter().flatten()) {
            if let Some(id) = set["id"].as_i64() {
                lock(&connection.places).insert(id, (path.to_owned(), mine.line));
            }
            self.change(|state| {
                if let Some(kept) = state.breakpoints.iter_mut().find(|it| it.path == path && it.line == mine.line) {
                    kept.verified = set["verified"] == true;
                }
            });
        }
        Ok(())
    }
}

/// A debug adapter's program, which ends with this, and the way to talk to it.
struct Adapter {
    child: Child,
    port: Option<u16>,
    ends: (Peer, UnboundedReceiver<Value>),
}

impl Adapter {
    async fn start(tool: &Tool, program: &Path, cwd: &Path) -> Result<Self> {
        let port = tool.command.iter().any(|it| it.contains("$PORT")).then(free_port).transpose()?;
        let arguments = tool.command[1..].iter().map(|it| it.replace("$PORT", &port.unwrap_or_default().to_string()));
        let mut child = Command::new(program)
            .args(arguments)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(if port.is_some() { Stdio::null() } else { Stdio::piped() })
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("the debugger does not start")?;
        let ends = match port {
            Some(port) => {
                let (read, write) = reach(port).await?.into_split();
                wire::connect(read, write)
            }
            None => {
                let pipes = child.stdin.take().zip(child.stdout.take());
                let (stdin, stdout) = pipes.context("the debugger has no pipes")?;
                wire::connect(stdout, stdin)
            }
        };
        Ok(Self { child, port, ends })
    }
}

impl Connection {
    async fn ask(&self, command: &str, arguments: Value) -> Result<Value> {
        let question = |id| json!({ "seq": id, "type": "request", "command": command, "arguments": arguments });
        self.peer.ask(question).await
    }

    async fn stop_at(&self, exceptions: Exceptions) -> Result<()> {
        // Adapters have names of their own for the same things.
        const THROWN: [&str; 5] = ["all", "raised", "thrown", "cpp_throw", "swift_throw"];
        const UNHANDLED: [&str; 6] =
            ["uncaught", "unhandled", "user-unhandled", "userUnhandled", "unrecovered-panic", "runtime-fatal-throw"];
        let mut filters = lock(&self.filters).clone();
        filters.retain(|it| match exceptions {
            Exceptions::Thrown => THROWN.contains(&it.as_str()) || UNHANDLED.contains(&it.as_str()),
            Exceptions::Unhandled => UNHANDLED.contains(&it.as_str()),
            Exceptions::None => false,
        });
        self.ask("setExceptionBreakpoints", json!({ "filters": filters })).await.map(drop)
    }

    async fn locals(&self, frame: i64) -> Vec<Variable> {
        let scopes = self.ask("scopes", json!({ "frameId": frame })).await.unwrap_or_default();
        let shown = scopes["scopes"].as_array().into_iter().flatten().filter(|scope| {
            let others =
                scope["name"].as_str().is_some_and(|name| name.contains("Registers") || name.starts_with("Global"));
            scope["expensive"] != true && scope["presentationHint"] != "registers" && !others
        });
        let mut found = Vec::new();
        for scope in shown.take(3) {
            found.extend(self.variables(scope["variablesReference"].as_i64().unwrap_or(0)).await.unwrap_or_default());
        }
        found
    }

    async fn variables(&self, reference: i64) -> Result<Vec<Variable>> {
        let answer = self.ask("variables", json!({ "variablesReference": reference, "count": 200 })).await?;
        let variables = answer["variables"].as_array().into_iter().flatten().take(200);
        Ok(variables
            .map(|variable| Variable {
                name: variable["name"].as_str().unwrap_or_default().into(),
                value: variable["value"].as_str().unwrap_or_default().into(),
                kind: variable["type"].as_str().map(Into::into),
                reference: variable["variablesReference"].as_i64().unwrap_or(0),
            })
            .collect())
    }
}

/// Xcode keeps its tools off the path.
fn from_xcode(program: &str) -> Option<PathBuf> {
    let found = std::process::Command::new("xcrun").args(["-f", program]).output().ok()?;
    let path = PathBuf::from(String::from_utf8_lossy(&found.stdout).trim());
    path.is_file().then_some(path)
}

fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

/// Connects to an adapter that has just started.
async fn reach(port: u16) -> Result<TcpStream> {
    let connecting = async {
        loop {
            if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)).await {
                return stream;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(CONNECT_WITHIN, connecting).await.context("the debugger does not answer")
}
