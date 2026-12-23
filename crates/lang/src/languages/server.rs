//! One language server: its process, its messages and the documents it knows.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use casterm_proto::Event;
use notify::RecommendedWatcher;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;
use url::Url;

use super::problems::Found;
use super::progress::{Progress, QUIET};
use super::{Language, ServerRule, disk, edits};
use crate::wire::{self, Peer, lock};

/// What a server is started for.
pub struct Project {
    pub folder: PathBuf,
    /// Whether that is a project's folder, rather than one whose files the server knows each alone.
    pub whole: bool,
    /// What Roslyn loads, a solution or a project's file.
    pub target: Option<PathBuf>,
}

pub struct Server {
    pub name: String,
    languages: Vec<String>,
    pub project: Project,
    peer: Peer,
    abilities: Mutex<Value>,
    documents: Mutex<HashMap<PathBuf, Document>>,
    pub(super) found: watch::Sender<HashMap<PathBuf, Found>>,
    progress: watch::Sender<Progress>,
    /// When it was last told of a change, and when it was last needed.
    pub(super) told: Mutex<Instant>,
    used: Mutex<Instant>,
    /// The end of what it wrote to standard error, which says why it ended.
    last_words: Mutex<VecDeque<String>>,
    end: Notify,
    /// How many before it ended as soon as they started.
    failures: usize,
    started_at: Instant,
    ended_at: OnceLock<Instant>,
    settings: Value,
    news: UnboundedSender<Event>,
    /// Sees the project's files change.
    watcher: Mutex<Option<RecommendedWatcher>>,
}

pub(super) struct Document {
    pub version: i32,
    text: String,
    pub told: Instant,
    /// The time and size of its file as this text was read from it; nothing for a text that an editor holds.
    file: Option<(SystemTime, u64)>,
}

/// Why a question has no answer: what the server is still doing, that it ended, or that it is to be asked again.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Loading(String);

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Ended(String);

#[derive(Debug, thiserror::Error)]
#[error("the server's files changed meanwhile")]
struct TooEarly;

/// How long an editor's question waits for a server to start.
const START_WITHIN: Duration = Duration::from_secs(60);
/// How long a server may think. Large solutions take their time when they are first asked.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// How long after a change the editor's diagnostics are asked for, from servers that do not send them.
const PULL_AFTER: Duration = Duration::from_millis(400);
/// A server that says a question came too early, or that its files changed meanwhile, is asked again.
const AGAIN_AFTER: Duration = Duration::from_millis(250);
const AGAIN_TIMES: usize = 20;
const CONTENT_MODIFIED: i64 = -32801;
const SERVER_CANCELLED: i64 = -32802;
/// How a server says that it takes only what changed of a text.
const CHANGED_PARTS: u64 = 2;
const LAST_WORDS: usize = 40;
/// A server that ends this soon after it started, this many times in a row, is broken and rests before it starts again.
const SHORT_LIFE: Duration = Duration::from_secs(10);
const FAILURES: usize = 3;
const REST: Duration = Duration::from_secs(30);

/// A file as LSP names it.
pub fn uri(path: &Path) -> String {
    Url::from_file_path(path).map(String::from).unwrap_or_default()
}

/// The file LSP names, unless it names something else, such as an assembly's metadata.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    Url::parse(uri).ok().filter(|uri| uri.scheme() == "file")?.to_file_path().ok()
}

impl Server {
    pub fn start(
        rule: &ServerRule,
        program: &Path,
        project: Project,
        failures: usize,
        news: UnboundedSender<Event>,
    ) -> Result<Arc<Self>> {
        let name = &rule.tool.name;
        let mut child = Command::new(program)
            .args(&rule.tool.command[1..])
            .current_dir(&project.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("{name} does not start"))?;
        let (stdin, stdout) = child.stdin.take().zip(child.stdout.take()).context("the server has no pipes")?;
        let (peer, mut received) = wire::connect(stdout, stdin);
        let server = Arc::new(Self {
            name: name.clone(),
            languages: rule.languages.clone(),
            // Roslyn says when it has loaded what it is told to.
            progress: watch::Sender::new(Progress::new(project.target.is_some().then_some(false))),
            project,
            peer,
            abilities: Mutex::default(),
            documents: Mutex::default(),
            found: watch::Sender::default(),
            told: Mutex::new(Instant::now()),
            used: Mutex::new(Instant::now()),
            last_words: Mutex::default(),
            end: Notify::new(),
            failures,
            started_at: Instant::now(),
            ended_at: OnceLock::new(),
            settings: rule.settings.clone().unwrap_or(json!({})),
            news,
            watcher: Mutex::default(),
        });
        server.say(Some("starting".into()));
        if let Some(stderr) = child.stderr.take() {
            let hearing = server.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut words = lock(&hearing.last_words);
                    words.push_back(line);
                    if words.len() > LAST_WORDS {
                        words.pop_front();
                    }
                }
            });
        }
        let listening = server.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    message = received.recv() => match message {
                        Some(message) => listening.receive(message),
                        None => break,
                    },
                    () = listening.end.notified() => break,
                }
            }
            let _ = child.kill().await;
            let _ = listening.ended_at.set(Instant::now());
            listening.peer.ended();
            lock(&listening.watcher).take();
            listening.progress.send_modify(Progress::ended);
            listening.say(None);
        });
        let starting = server.clone();
        tokio::spawn(async move {
            if let Err(error) = starting.initialize().await {
                eprintln!("{} does not start: {error:#}", starting.name);
            }
            starting.follow(Progress::started);
        });
        server.see_changes(rule);
        Ok(server)
    }

    async fn initialize(&self) -> Result<()> {
        let Project { folder, whole, target } = &self.project;
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let folders = whole.then(|| json!([{ "uri": uri(folder), "name": name }]));
        let answer = self
            .ask(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "clientInfo": { "name": "casterm" },
                    "rootUri": whole.then(|| uri(folder)),
                    "workspaceFolders": folders,
                    "capabilities": abilities_of_client(),
                    "initializationOptions": self.settings,
                }),
            )
            .await?;
        *lock(&self.abilities) = answer["capabilities"].clone();
        self.tell("initialized", json!({}));
        self.tell("workspace/didChangeConfiguration", json!({ "settings": self.settings }));
        match target {
            Some(project) if project.extension().is_some_and(|ending| ending == "csproj") => {
                self.tell("project/open", json!({ "projects": [uri(project)] }));
            }
            Some(solution) => self.tell("solution/open", json!({ "solution": uri(solution) })),
            None => {}
        }
        Ok(())
    }

    /// Tells the server of the files of its languages, and of those that mark its project, as they change on disk.
    fn see_changes(self: &Arc<Self>, rule: &ServerRule) {
        if !self.project.whole {
            return;
        }
        let (languages, server) = (rule.languages.clone(), Arc::downgrade(self));
        let markers: Vec<String> = rule.roots.iter().flat_map(|it| it.split('|')).map(str::to_owned).collect();
        let concerns = move |path: &Path| {
            is_in(path, &languages)
                || path.file_name().is_some_and(|name| markers.iter().any(|marker| name == marker.as_str()))
        };
        let tell = move |changes: Vec<(PathBuf, disk::Change)>| {
            let Some(server) = Weak::upgrade(&server) else { return };
            let changes: Vec<Value> =
                changes.iter().map(|(path, how)| json!({ "uri": uri(path), "type": *how as u8 })).collect();
            *lock(&server.told) = Instant::now();
            server.tell("workspace/didChangeWatchedFiles", json!({ "changes": changes }));
        };
        match disk::watch(&self.project.folder, concerns, tell) {
            Ok(watcher) => *lock(&self.watcher) = Some(watcher),
            Err(error) => eprintln!("{} is not told of changes to files: {error}", self.name),
        }
    }

    /// Waits until the server can be asked something, as long as an editor's question may take.
    pub async fn started(&self) {
        let _ = self.wait(Instant::now() + START_WITHIN, Progress::starting).await;
    }

    /// Waits until the server has nothing left to do of one kind, or says what it is doing once its time is up.
    pub async fn wait(&self, until: Instant, kind: fn(&Progress) -> Option<String>) -> Result<(), Loading> {
        let mut progress = self.progress.subscribe();
        loop {
            let Some(doing) = kind(&progress.borrow_and_update()) else { return Ok(()) };
            if Instant::now() >= until {
                return Err(Loading(format!("{}: {doing}", self.name)));
            }
            // That it has gone quiet is no change.
            let _ = tokio::time::timeout_at(until.min(Instant::now() + QUIET), progress.changed()).await;
        }
    }

    pub fn has_ended(&self) -> bool {
        self.ended_at.get().is_some()
    }

    /// How many servers in a row ended as soon as they started, this one included.
    pub fn failures(&self) -> usize {
        let failed = self.ended_at.get().is_some_and(|at| *at - self.started_at < SHORT_LIFE);
        if failed { self.failures + 1 } else { 0 }
    }

    /// Whether starting it again would only have it end again, for every letter somebody types.
    pub fn is_broken(&self) -> bool {
        self.failures() >= FAILURES && self.ended_at.get().is_some_and(|at| at.elapsed() < REST)
    }

    /// That it ended, with what it last said was wrong.
    pub fn end_error(&self) -> Ended {
        let words = lock(&self.last_words);
        let wrong = |line: &String| ["rror", "xception", "panicked"].iter().any(|word| line.contains(word));
        let from = words.iter().position(wrong).unwrap_or_default();
        let mut lines = vec![format!("{} ended", self.name)];
        lines.extend(words.iter().skip(from).filter(|line| !line.trim().is_empty()).take(3).cloned());
        Ended(lines.join("\n"))
    }

    /// Whether a file is one of the project's in a language the server knows.
    pub fn knows(&self, path: &Path) -> bool {
        self.project.whole && path.starts_with(&self.project.folder) && is_in(path, &self.languages)
    }

    /// Ends the server. The next question starts another.
    pub async fn end(&self) {
        self.end.notify_one();
        let _ = self.progress.subscribe().wait_for(|_| self.has_ended()).await;
    }

    /// How long nothing was asked of it.
    pub fn idle(&self) -> Duration {
        lock(&self.used).elapsed()
    }

    fn say(&self, status: Option<String>) {
        let (name, languages) = (self.name.clone(), self.languages.clone());
        let _ = self.news.send(Event::LanguageServer { name, languages, status, install: None });
    }

    /// Changes what is known of its progress, and says what it is doing where that is something else.
    fn follow(&self, change: impl FnOnce(&mut Progress)) {
        let before = self.progress.borrow().doing();
        self.progress.send_modify(change);
        let now = self.progress.borrow().doing();
        if now != before {
            self.say(now);
        }
    }

    pub async fn ask(&self, method: &str, params: Value) -> Result<Value> {
        *lock(&self.used) = Instant::now();
        for _ in 0..AGAIN_TIMES {
            let mut asked = 0;
            let question = |id| {
                asked = id;
                json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
            };
            match tokio::time::timeout(ANSWER_WITHIN, self.peer.ask(question)).await {
                Err(_) => {
                    self.tell("$/cancelRequest", json!({ "id": asked }));
                    bail!("{} does not answer", self.name);
                }
                Ok(Err(error)) if error.is::<TooEarly>() => tokio::time::sleep(AGAIN_AFTER).await,
                Ok(Err(_)) if self.has_ended() => bail!(self.end_error()),
                Ok(answer) => return answer.with_context(|| self.name.clone()),
            }
        }
        bail!("{} is too busy to answer", self.name)
    }

    fn tell(&self, method: &str, params: Value) {
        self.peer.tell(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Whether the server says it can do what a method asks. What it says nothing about is worth a try.
    pub fn can(&self, method: &str) -> bool {
        let ability = match method {
            "textDocument/definition" => "definitionProvider",
            "textDocument/references" => "referencesProvider",
            "textDocument/hover" => "hoverProvider",
            "textDocument/completion" => "completionProvider",
            "textDocument/signatureHelp" => "signatureHelpProvider",
            "textDocument/rename" => "renameProvider",
            "textDocument/formatting" => "documentFormattingProvider",
            "textDocument/codeAction" => "codeActionProvider",
            "textDocument/documentSymbol" => "documentSymbolProvider",
            "textDocument/inlayHint" => "inlayHintProvider",
            _ => return !self.has_ended(),
        };
        !self.has_ended() && !matches!(lock(&self.abilities)[ability], Value::Null | Value::Bool(false))
    }

    fn receive(self: &Arc<Self>, mut message: Value) {
        match (message["method"].as_str(), message.get("id")) {
            (Some(method), Some(id)) => {
                let result = self.answer(method, &message["params"]);
                self.peer.tell(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            }
            (Some(method), None) => self.hear(method, &message["params"]),
            (None, id) => {
                let id = id.and_then(Value::as_i64);
                let answer = match message.get("error") {
                    Some(error) if matches!(error["code"].as_i64(), Some(CONTENT_MODIFIED | SERVER_CANCELLED)) => {
                        Err(anyhow!(TooEarly))
                    }
                    Some(error) => Err(anyhow!("{}", error["message"].as_str().unwrap_or("an error"))),
                    None => Ok(message["result"].take()),
                };
                self.peer.answered(id, answer);
            }
        }
    }

    /// What the server asks its client.
    fn answer(self: &Arc<Self>, method: &str, params: &Value) -> Value {
        match method {
            "workspace/configuration" => {
                let items = params["items"].as_array().into_iter().flatten();
                let section = |item: &Value| {
                    let parts = item["section"].as_str().unwrap_or_default().split('.');
                    let parts = parts.filter(|part| !part.is_empty());
                    parts.fold(&self.settings, |settings, part| &settings[part]).clone()
                };
                return items.map(section).collect();
            }
            "workspace/diagnostic/refresh" => self.pull_all(),
            _ => {}
        }
        Value::Null
    }

    fn hear(self: &Arc<Self>, method: &str, params: &Value) {
        match method {
            "textDocument/publishDiagnostics" => self.hear_problems(params),
            "$/progress" => self.follow(|progress| progress.told(params)),
            "experimental/serverStatus" => {
                self.follow(|progress| progress.loaded(params["quiescent"].as_bool().unwrap_or(true)));
            }
            // Roslyn has loaded its solution, so what it said about files before may be wrong.
            "workspace/projectInitializationComplete" => {
                self.follow(|progress| progress.loaded(true));
                self.pull_all();
            }
            _ => {}
        }
    }

    /// The files whose text the server goes by, rather than by what is on disk.
    pub fn open(&self) -> Vec<PathBuf> {
        lock(&self.documents).keys().cloned().collect()
    }

    pub(super) fn document<T>(&self, path: &Path, get: impl FnOnce(&Document) -> T) -> Option<T> {
        lock(&self.documents).get(path).map(get)
    }

    /// Tells the server the text an editor holds for a file, and says whether that was news.
    pub fn text(self: &Arc<Self>, path: &Path, text: &str) -> bool {
        self.has_text(path, text, None)
    }

    /// Shows an editor that has just opened what is known of its file, and what the server finds now.
    pub fn show_again(self: &Arc<Self>, path: &Path) {
        self.show_problems(path);
        if let Some(version) = self.document(path, |document| document.version) {
            self.pull_soon(path.to_owned(), version);
        }
    }

    /// Tells the server the text a file has on disk, if it may have changed since it was told and no editor holds it.
    pub fn read(self: &Arc<Self>, path: &Path) {
        let known = self.document(path, |document| document.file);
        if known == Some(None) {
            return;
        }
        match std::fs::metadata(path).and_then(|it| Ok((it.modified()?, it.len()))) {
            Err(_) => self.close(path),
            Ok(now) if known == Some(Some(now)) => {}
            Ok(now) => {
                if let Some((text, _)) = std::fs::read(path).ok().and_then(|bytes| crate::text::read(&bytes)) {
                    self.has_text(path, &text, Some(now));
                }
            }
        }
    }

    fn has_text(self: &Arc<Self>, path: &Path, text: &str, file: Option<(SystemTime, u64)>) -> bool {
        let takes_parts = {
            let abilities = lock(&self.abilities);
            let sync = &abilities["textDocumentSync"];
            sync.as_u64().or(sync["change"].as_u64()) == Some(CHANGED_PARTS)
        };
        let mut documents = lock(&self.documents);
        let told = Instant::now();
        let document = match documents.get_mut(path) {
            Some(known) if known.text == text => {
                known.file = file;
                return false;
            }
            Some(known) => {
                let change = if takes_parts { edits::change(&known.text, text) } else { json!({ "text": text }) };
                *known = Document { version: known.version + 1, text: text.to_owned(), told, file };
                let document = json!({ "uri": uri(path), "version": known.version });
                self.tell("textDocument/didChange", json!({ "textDocument": document, "contentChanges": [change] }));
                known
            }
            None => {
                let Some((language, _)) = Language::of(path) else { return false };
                let document = json!({ "uri": uri(path), "languageId": language, "version": 0, "text": text });
                self.tell("textDocument/didOpen", json!({ "textDocument": document }));
                let new = Document { version: 0, text: text.to_owned(), told, file };
                documents.entry(path.to_owned()).or_insert(new)
            }
        };
        let version = document.version;
        drop(documents);
        *lock(&self.told) = told;
        *lock(&self.used) = told;
        if file.is_none() {
            self.pull_soon(path.to_owned(), version);
        }
        true
    }

    pub fn saved(&self, path: &Path) {
        self.tell("textDocument/didSave", json!({ "textDocument": { "uri": uri(path) } }));
    }

    pub fn close(&self, path: &Path) {
        if lock(&self.documents).remove(path).is_some() {
            self.tell("textDocument/didClose", json!({ "textDocument": { "uri": uri(path) } }));
        }
    }

    /// Whether the server says what is wrong with a file when it is asked, rather than on its own.
    pub(super) fn is_asked_for_problems(&self) -> bool {
        !lock(&self.abilities)["diagnosticProvider"].is_null()
    }

    fn pull_all(self: &Arc<Self>) {
        let documents = lock(&self.documents);
        let held = documents.iter().filter(|(_, document)| document.file.is_none());
        held.for_each(|(path, document)| self.pull_soon(path.clone(), document.version));
    }

    /// Asks for a file's problems for the editors that show it, once its text stays as it is for a moment.
    fn pull_soon(self: &Arc<Self>, path: PathBuf, version: i32) {
        if !self.is_asked_for_problems() {
            return;
        }
        let server = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PULL_AFTER).await;
            // A newer text asks for itself.
            if server.document(&path, |document| document.version) == Some(version) {
                let _ = server.ask_for_problems(&path).await;
            }
        });
    }

    /// Shows the editors of a file all that was found in it.
    pub(super) fn show_problems(&self, path: &Path) {
        let all = self.found.borrow().get(path).map(Found::all).unwrap_or_default();
        let _ = self.news.send(Event::Diagnostics { path: path.to_owned(), diagnostics: all.into() });
    }
}

fn is_in(path: &Path, languages: &[String]) -> bool {
    Language::of(path).is_some_and(|(language, _)| languages.iter().any(|it| it == language))
}

fn abilities_of_client() -> Value {
    let formats = json!(["markdown", "plaintext"]);
    json!({
        "general": { "positionEncodings": ["utf-16"] },
        "window": { "workDoneProgress": true },
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "didChangeConfiguration": {},
            "workspaceEdit": { "documentChanges": true },
            "symbol": {},
            "diagnostics": { "refreshSupport": true },
        },
        "textDocument": {
            "synchronization": { "didSave": true },
            "publishDiagnostics": { "relatedInformation": true, "versionSupport": true },
            "diagnostic": {},
            "hover": { "contentFormat": formats },
            "definition": { "linkSupport": true },
            "references": {},
            "rename": { "prepareSupport": false },
            "formatting": {},
            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
            "codeAction": {
                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["quickfix", "refactor", "source"] } },
                "resolveSupport": { "properties": ["edit"] },
            },
            "completion": {
                "completionItem": { "documentationFormat": formats, "snippetSupport": false, "insertReplaceSupport": false },
                "contextSupport": true,
            },
            "signatureHelp": {
                "signatureInformation": {
                    "documentationFormat": formats,
                    "parameterInformation": { "labelOffsetSupport": true },
                },
            },
            "inlayHint": {},
        },
        // rust-analyzer's, which says whether it has loaded.
        "experimental": { "serverStatusNotification": true },
    })
}
