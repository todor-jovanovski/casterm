//! The debugger: one debugged program at a time, through the debug adapter of its language.
//!
//! js-debug makes a session of its own for each process it follows, which it asks its client to open; those are
//! further connections here, and the one that stopped last is the one steps and values are about.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use casterm_proto::request::{Breakpoint, DebuggerState, Frame, Step, Variable};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{oneshot, watch};

use crate::languages::lock;
use crate::runs::{Launch, Run};
use crate::{tools, wire};

struct Adapter {
    name: &'static str,
    /// The program and its arguments; `$PORT` marks one that listens instead of using its standard input and output.
    command: &'static [&'static str],
    install: &'static str,
}

const ADAPTERS: [Adapter; 5] = [
    Adapter { name: "lldb", command: &["lldb-dap"], install: "xcode-select --install" },
    Adapter {
        name: "node",
        command: &["js-debug-adapter", "$PORT", "127.0.0.1"],
        install: "mkdir -p $TOOLS/bin && curl -fsSL $(curl -fsSL https://api.github.com/repos/microsoft/vscode-js-debug/releases/latest | grep -o 'https://[^\"]*js-debug-dap-[^\"]*tar.gz') | tar xz -C $TOOLS && printf '#!/bin/sh\\nexec node \"%s/js-debug/src/dapDebugServer.js\" \"$@\"\\n' $TOOLS > $TOOLS/bin/js-debug-adapter && chmod +x $TOOLS/bin/js-debug-adapter",
    },
    Adapter {
        name: "go",
        command: &["dlv", "dap", "--listen=127.0.0.1:$PORT"],
        install: "go install github.com/go-delve/delve/cmd/dlv@latest",
    },
    Adapter {
        name: "python",
        command: &["debugpy-adapter"],
        install: "python3 -m venv $TOOLS/debugpy && $TOOLS/debugpy/bin/pip install debugpy && mkdir -p $TOOLS/bin && ln -sf $TOOLS/debugpy/bin/debugpy-adapter $TOOLS/bin/",
    },
    Adapter {
        name: "coreclr",
        command: &["netcoredbg", "--interpreter=vscode"],
        install: "echo 'Put netcoredbg from https://github.com/Samsung/netcoredbg/releases on your PATH'",
    },
];

const CONNECT_WITHIN: Duration = Duration::from_secs(10);
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
/// What a program wrote last, as much as is kept.
const OUTPUT: usize = 200_000;

#[derive(Clone)]
pub struct Debugger(Arc<Inner>);

struct Inner {
    session: Mutex<Option<Arc<Session>>>,
    breakpoints: Mutex<Vec<Breakpoint>>,
    state: Mutex<DebuggerState>,
    changed: UnboundedSender<DebuggerState>,
}

struct Session {
    port: Option<u16>,
    connections: Mutex<Vec<Arc<Connection>>>,
    /// The connection that stopped last, and the thread it stopped in.
    stopped: Mutex<Option<(Arc<Connection>, i64)>>,
    ended: watch::Sender<bool>,
}

struct Connection {
    send: UnboundedSender<Value>,
    last_id: AtomicI64,
    asked: Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>,
    ready: watch::Sender<bool>,
}

impl Debugger {
    pub fn new(changed: UnboundedSender<DebuggerState>) -> Self {
        Self(Arc::new(Inner {
            session: Mutex::default(),
            breakpoints: Mutex::default(),
            state: Mutex::default(),
            changed,
        }))
    }

    pub fn state(&self) -> DebuggerState {
        DebuggerState { breakpoints: lock(&self.0.breakpoints).clone(), ..lock(&self.0.state).clone() }
    }

    fn change(&self, change: impl FnOnce(&mut DebuggerState)) {
        change(&mut lock(&self.0.state));
        let _ = self.0.changed.send(self.state());
    }

    /// Starts a run under its language's debugger, in place of what is debugged now.
    pub async fn start(&self, run: &Run) -> Result<()> {
        let launch = run.debug.as_ref().with_context(|| format!("{} cannot be debugged yet", run.name))?;
        let adapter = ADAPTERS.iter().find(|adapter| adapter.name == launch.adapter).context("no such adapter")?;
        let program = tools::find(adapter.command[0], &run.cwd).or_else(|| from_xcode(adapter.command[0]));
        let Some(program) = program else {
            let install = adapter.install.replace("$TOOLS", &tools::installed().to_string_lossy());
            bail!("the debugger for {} is not installed; install it with: {install}", launch.adapter);
        };
        self.step(Step::Stop).await.ok();
        self.change(|state| *state = DebuggerState { run: Some(run.name.clone()), ..DebuggerState::default() });
        let started = self.build_and_launch(run, launch, adapter, &program).await;
        if let Err(error) = &started {
            let words = format!("{error:#}\n");
            self.change(|state| {
                state.run = None;
                state.output.push_str(&words);
            });
        }
        started
    }

    async fn build_and_launch(&self, run: &Run, launch: &Launch, adapter: &Adapter, program: &Path) -> Result<()> {
        if let Some(build) = &launch.build {
            self.change(|state| state.output = format!("$ {build}\n"));
            let built = Command::new("sh").args(["-c", build]).current_dir(&run.cwd).output().await?;
            if !built.status.success() {
                let said = [built.stdout, built.stderr].concat();
                bail!("the build failed:\n{}", String::from_utf8_lossy(&said).trim());
            }
        }
        let port = adapter.command.iter().any(|it| it.contains("$PORT")).then(free_port).transpose()?;
        let arguments =
            adapter.command[1..].iter().map(|it| it.replace("$PORT", &port.unwrap_or_default().to_string()));
        let mut child = Command::new(program)
            .args(arguments)
            .current_dir(&run.cwd)
            .stdin(Stdio::piped())
            .stdout(if port.is_some() { Stdio::null() } else { Stdio::piped() })
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("the debugger does not start")?;
        let session = Arc::new(Session {
            port,
            connections: Mutex::default(),
            stopped: Mutex::default(),
            ended: watch::Sender::new(false),
        });
        let connection = self.connect(&session, port, &mut child).await?;
        *lock(&self.0.session) = Some(session.clone());
        let (debugger, watched) = (self.clone(), session.clone());
        tokio::spawn(async move {
            // The adapter lives as long as its session, and the other way round.
            let mut ended = watched.ended.subscribe();
            tokio::select! {
                _ = child.wait() => {}
                _ = ended.wait_for(|ended| *ended) => {}
            }
            drop(child);
            debugger.over(&watched);
        });
        self.launch(&connection, launch.config.clone()).await
    }

    /// Opens a connection to the adapter, whose events change the state.
    async fn connect(&self, session: &Arc<Session>, port: Option<u16>, child: &mut Child) -> Result<Arc<Connection>> {
        let ends = match port {
            Some(port) => {
                let (read, write) = reach(port).await?.into_split();
                wire::connect(read, write)
            }
            None => {
                let (stdin, stdout) =
                    child.stdin.take().zip(child.stdout.take()).context("the debugger has no pipes")?;
                wire::connect(stdout, stdin)
            }
        };
        Ok(self.listen(session, ends))
    }

    fn listen(
        &self,
        session: &Arc<Session>,
        (send, mut received): (UnboundedSender<Value>, tokio::sync::mpsc::UnboundedReceiver<Value>),
    ) -> Arc<Connection> {
        let connection = Arc::new(Connection {
            send,
            last_id: AtomicI64::new(0),
            asked: Mutex::default(),
            ready: watch::Sender::new(false),
        });
        lock(&session.connections).push(connection.clone());
        let (debugger, session, listening) = (self.clone(), session.clone(), connection.clone());
        tokio::spawn(async move {
            while let Some(message) = received.recv().await {
                debugger.receive(&session, &listening, message);
            }
            lock(&listening.asked).clear();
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
        for path in self.files_with_breakpoints() {
            self.set_breakpoints(connection, &path).await?;
        }
        let filters: Vec<&str> = abilities["exceptionBreakpointFilters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|filter| filter["filter"].as_str())
            // Only what nothing handles; what a program handles is its own business.
            .filter(|filter| ["uncaught", "unhandled", "user-unhandled", "userUnhandled"].contains(filter))
            .collect();
        connection.ask("setExceptionBreakpoints", json!({ "filters": filters })).await.ok();
        if abilities["supportsConfigurationDoneRequest"] == true {
            connection.ask("configurationDone", json!({})).await?;
        }
        let launched = launched.wait_for(Option::is_some).await?.clone();
        launched.unwrap_or(Ok(())).map_err(|error| anyhow!(error))
    }

    fn receive(&self, session: &Arc<Session>, connection: &Arc<Connection>, message: Value) {
        match message["type"].as_str() {
            Some("response") => {
                let Some(asked) = message["request_seq"].as_i64().and_then(|id| lock(&connection.asked).remove(&id))
                else {
                    return;
                };
                let _ = asked.send(if message["success"] == true {
                    Ok(message["body"].clone())
                } else {
                    let detail = message["body"]["error"]["format"].as_str().or(message["message"].as_str());
                    Err(anyhow!("{}", detail.unwrap_or("the debugger refused")))
                });
            }
            Some("request") => {
                let done = message["command"] == "startDebugging";
                let id = connection.last_id.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = connection.send.send(json!({
                    "seq": id, "type": "response", "request_seq": message["seq"], "command": message["command"],
                    "success": done, "body": {},
                }));
                if done {
                    let mut config = message["arguments"]["configuration"].clone();
                    config["request"] = message["arguments"]["request"].clone();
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
        let debugger = self.clone();
        // Boxed, since following a process leads back here.
        let following: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            let followed = async {
                let (read, write) = reach(port).await?.into_split();
                let connection = debugger.listen(&session, wire::connect(read, write));
                debugger.launch(&connection, config).await
            };
            if let Err(error) = followed.await {
                debugger.change(|state| state.output.push_str(&format!("{error:#}\n")));
            }
        });
        tokio::spawn(following);
    }

    fn event(&self, session: &Arc<Session>, connection: &Arc<Connection>, message: &Value) {
        let body = &message["body"];
        match message["event"].as_str() {
            Some("initialized") => drop(connection.ready.send_replace(true)),
            Some("output") if body["category"] != "telemetry" => {
                let output = body["output"].as_str().unwrap_or_default().to_owned();
                self.change(|state| {
                    state.output.push_str(&output);
                    if state.output.len() > OUTPUT {
                        let mut cut = state.output.len() - OUTPUT;
                        while !state.output.is_char_boundary(cut) {
                            cut += 1;
                        }
                        state.output.drain(..cut);
                    }
                });
            }
            Some("stopped") => {
                let thread = body["threadId"].as_i64().unwrap_or(1);
                *lock(&session.stopped) = Some((connection.clone(), thread));
                let words = [&body["description"], &body["text"], &body["reason"]];
                let why = words.into_iter().find_map(Value::as_str).unwrap_or("stopped").to_owned();
                let (debugger, connection) = (self.clone(), connection.clone());
                tokio::spawn(async move { debugger.show_stop(&connection, thread, why).await });
            }
            Some("continued") => self.goes_on(session),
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

    async fn show_stop(&self, connection: &Arc<Connection>, thread: i64, why: String) {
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
        self.change(|state| {
            state.stopped = Some(why);
            state.frames = frames;
            state.variables = variables;
        });
    }

    fn goes_on(&self, session: &Session) {
        *lock(&session.stopped) = None;
        self.change(|state| {
            state.stopped = None;
            state.frames.clear();
            state.variables.clear();
        });
    }

    fn over(&self, session: &Arc<Session>) {
        let current = {
            let mut now = lock(&self.0.session);
            let same = now.as_ref().is_some_and(|now| Arc::ptr_eq(now, session));
            if same {
                *now = None;
            }
            same
        };
        if current {
            self.change(|state| {
                state.run = None;
                state.stopped = None;
                state.frames.clear();
                state.variables.clear();
            });
        }
    }

    fn session(&self) -> Result<Arc<Session>> {
        lock(&self.0.session).clone().context("nothing is being debugged")
    }

    fn stopped(&self) -> Result<(Arc<Connection>, i64)> {
        lock(&self.session()?.stopped).clone().context("the program is running")
    }

    pub async fn step(&self, step: Step) -> Result<()> {
        let session = self.session()?;
        let command = match step {
            Step::Stop => {
                let connections = lock(&session.connections).clone();
                for connection in connections {
                    let end = connection.ask("disconnect", json!({ "terminateDebuggee": true }));
                    let _ = tokio::time::timeout(Duration::from_secs(2), end).await;
                }
                session.ended.send_replace(true);
                return Ok(());
            }
            Step::Pause => {
                let connection = lock(&session.connections).last().cloned().context("nothing runs")?;
                let threads = connection.ask("threads", json!({})).await?;
                let thread = threads["threads"][0]["id"].as_i64().context("the program has no threads")?;
                return connection.ask("pause", json!({ "threadId": thread })).await.map(drop);
            }
            Step::Continue => "continue",
            Step::Over => "next",
            Step::Into => "stepIn",
            Step::Out => "stepOut",
        };
        let (connection, thread) = self.stopped()?;
        connection.ask(command, json!({ "threadId": thread })).await?;
        self.goes_on(&session);
        Ok(())
    }

    pub async fn evaluate(&self, expression: &str, frame: usize) -> Result<Variable> {
        let (connection, _) = self.stopped()?;
        let frame = self.state().frames.get(frame).map(|frame| frame.id).context("no such frame")?;
        let arguments = json!({ "expression": expression, "frameId": frame, "context": "repl" });
        let value = connection.ask("evaluate", arguments).await?;
        Ok(Variable {
            name: expression.into(),
            value: value["result"].as_str().unwrap_or_default().into(),
            kind: value["type"].as_str().map(Into::into),
            reference: value["variablesReference"].as_i64().unwrap_or(0),
        })
    }

    pub async fn variables(&self, reference: i64) -> Result<Vec<Variable>> {
        self.stopped()?.0.variables(reference).await
    }

    /// Sets a breakpoint, or takes it away when it is there just so.
    pub async fn toggle(
        &self,
        path: PathBuf,
        line: u32,
        condition: Option<String>,
        log: Option<String>,
    ) -> Result<bool> {
        let set = {
            let mut breakpoints = lock(&self.0.breakpoints);
            let place = breakpoints.iter().position(|it| it.path == path && it.line == line);
            let wanted = Breakpoint { path: path.clone(), line, condition, log, verified: true };
            match place {
                Some(place)
                    if breakpoints[place].condition == wanted.condition && breakpoints[place].log == wanted.log =>
                {
                    breakpoints.remove(place);
                    false
                }
                Some(place) => {
                    breakpoints[place] = wanted;
                    true
                }
                None => {
                    breakpoints.push(wanted);
                    true
                }
            }
        };
        let connections = self.session().map(|session| lock(&session.connections).clone()).unwrap_or_default();
        for connection in connections {
            self.set_breakpoints(&connection, &path).await?;
        }
        self.change(|_| {});
        Ok(set)
    }

    fn files_with_breakpoints(&self) -> Vec<PathBuf> {
        let paths: BTreeMap<PathBuf, ()> =
            lock(&self.0.breakpoints).iter().map(|breakpoint| (breakpoint.path.clone(), ())).collect();
        paths.into_keys().collect()
    }

    async fn set_breakpoints(&self, connection: &Connection, path: &Path) -> Result<()> {
        let mine: Vec<Breakpoint> = lock(&self.0.breakpoints).iter().filter(|it| it.path == path).cloned().collect();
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
        let set = answer["breakpoints"].as_array().cloned().unwrap_or_default();
        for (mine, set) in mine.iter().zip(set) {
            let mut all = lock(&self.0.breakpoints);
            if let Some(kept) = all.iter_mut().find(|it| it.path == mine.path && it.line == mine.line) {
                kept.verified = set["verified"] == true;
            }
        }
        Ok(())
    }
}

impl Connection {
    async fn ask(&self, command: &str, arguments: Value) -> Result<Value> {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, answered) = oneshot::channel();
        lock(&self.asked).insert(id, answer);
        self.send.send(json!({ "seq": id, "type": "request", "command": command, "arguments": arguments }))?;
        answered.await.map_err(|_| anyhow!("the debugger ended"))?
    }

    async fn locals(&self, frame: i64) -> Vec<Variable> {
        let scopes = self.ask("scopes", json!({ "frameId": frame })).await.unwrap_or_default();
        let mut found = Vec::new();
        for scope in scopes["scopes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|scope| {
                scope["expensive"] != true
                    && scope["presentationHint"] != "registers"
                    && !scope["name"].as_str().is_some_and(|name| name.contains("Registers"))
            })
            .take(3)
        {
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
