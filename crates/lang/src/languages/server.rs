//! One language server: its process, its messages and the documents it knows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{oneshot, watch};
use url::Url;

use super::{Notice, ServerRule, lock};
use crate::{tools, wire};

pub struct Server {
    pub name: String,
    send: UnboundedSender<Value>,
    last_id: AtomicI64,
    asked: Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>,
    abilities: Mutex<Value>,
    documents: Mutex<HashMap<PathBuf, Document>>,
    diagnostics: Mutex<HashMap<PathBuf, Value>>,
    /// Counts the times diagnostics came, for whoever waits for new ones.
    diagnosed: watch::Sender<u64>,
    ready: watch::Sender<bool>,
    ended: AtomicBool,
    settings: Value,
    notices: UnboundedSender<Notice>,
}

struct Document {
    version: i32,
    text: String,
}

const READY_WITHIN: Duration = Duration::from_secs(60);
/// How long new diagnostics may take after a text changed.
const DIAGNOSED_WITHIN: Duration = Duration::from_secs(8);
/// How long after a change the editor's diagnostics are asked for, from servers that do not send them.
const PULL_AFTER: Duration = Duration::from_millis(400);

pub fn uri(path: &Path) -> String {
    Url::from_file_path(path).map(String::from).unwrap_or_default()
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    Url::parse(uri).ok()?.to_file_path().ok()
}

impl Server {
    pub fn start(
        rule: &ServerRule,
        program: &Path,
        root: &Path,
        file: &Path,
        notices: UnboundedSender<Notice>,
    ) -> Result<Arc<Self>> {
        let mut child = Command::new(program)
            .args(&rule.command[1..])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("{} does not start", rule.name))?;
        let (stdin, stdout) = child.stdin.take().zip(child.stdout.take()).context("the server has no pipes")?;
        let (send, mut received) = wire::connect(stdout, stdin);
        let server = Arc::new(Self {
            name: rule.name.clone(),
            send,
            last_id: AtomicI64::new(0),
            asked: Mutex::default(),
            abilities: Mutex::default(),
            documents: Mutex::default(),
            diagnostics: Mutex::default(),
            diagnosed: watch::Sender::new(0),
            ready: watch::Sender::new(false),
            ended: AtomicBool::new(false),
            settings: rule.settings.clone().unwrap_or(json!({})),
            notices,
        });
        server.say(Some("starting".into()));
        let listening = server.clone();
        tokio::spawn(async move {
            while let Some(message) = received.recv().await {
                listening.receive(message);
            }
            listening.ended.store(true, Ordering::Relaxed);
            lock(&listening.asked).clear();
            listening.ready.send_replace(true);
            listening.say(None);
            // Reaps it; it has closed its output, so it is ending.
            let _ = child.wait().await;
        });
        let (starting, root, file) = (server.clone(), root.to_owned(), file.to_owned());
        tokio::spawn(async move {
            if let Err(error) = starting.initialize(&root, &file).await {
                eprintln!("{} does not start: {error:#}", starting.name);
            }
            starting.ready.send_replace(true);
        });
        Ok(server)
    }

    async fn initialize(&self, root: &Path, file: &Path) -> Result<()> {
        let folder = json!({ "uri": uri(root), "name": root.file_name().unwrap_or_default().to_string_lossy() });
        let answer = self
            .ask(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "clientInfo": { "name": "casterm" },
                    "rootUri": uri(root),
                    "workspaceFolders": [folder],
                    "capabilities": abilities_of_client(),
                    "initializationOptions": self.settings,
                }),
            )
            .await?;
        *lock(&self.abilities) = answer["capabilities"].clone();
        self.tell("initialized", json!({}));
        self.tell("workspace/didChangeConfiguration", json!({ "settings": self.settings }));
        // Roslyn loads what it is told to: the solution nearest to the file, or else its project.
        if self.name == "roslyn" {
            let nearest = |marker: &str| file.ancestors().skip(1).find_map(|folder| tools::holds(folder, marker));
            if let Some(solution) = nearest("*.slnx").or_else(|| nearest("*.sln")) {
                self.tell("solution/open", json!({ "solution": uri(&solution) }));
            } else if let Some(project) = nearest("*.csproj") {
                self.tell("project/open", json!({ "projects": [uri(&project)] }));
            }
        }
        self.say(None);
        Ok(())
    }

    pub async fn ready(&self) {
        let mut ready = self.ready.subscribe();
        let _ = tokio::time::timeout(READY_WITHIN, ready.wait_for(|ready| *ready)).await;
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    fn say(&self, status: Option<String>) {
        let _ = self.notices.send(Notice::Status { name: self.name.clone(), status });
    }

    pub async fn ask(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, answered) = oneshot::channel();
        lock(&self.asked).insert(id, answer);
        self.send.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        answered.await.map_err(|_| anyhow!("{} ended", self.name))?
    }

    fn tell(&self, method: &str, params: Value) {
        let _ = self.send.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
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
            _ => return !self.ended(),
        };
        !self.ended() && !matches!(lock(&self.abilities)[ability], Value::Null | Value::Bool(false))
    }

    fn receive(self: &Arc<Self>, message: Value) {
        let method = message["method"].as_str();
        match (method, message.get("id")) {
            (Some(method), Some(id)) => {
                let result = self.answer(method, &message["params"]);
                let _ = self.send.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            }
            (Some(method), None) => self.told(method, &message["params"]),
            (None, Some(id)) => {
                let Some(asked) = id.as_i64().and_then(|id| lock(&self.asked).remove(&id)) else { return };
                let _ = asked.send(match message.get("error") {
                    Some(error) => Err(anyhow!("{}: {}", self.name, error["message"].as_str().unwrap_or("an error"))),
                    None => Ok(message["result"].clone()),
                });
            }
            (None, None) => {}
        }
    }

    /// What the server asks its client.
    fn answer(&self, method: &str, params: &Value) -> Value {
        match method {
            "workspace/configuration" => params["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    let section = item["section"].as_str().unwrap_or_default();
                    section.split('.').fold(&self.settings, |settings, part| &settings[part]).clone()
                })
                .collect(),
            _ => Value::Null,
        }
    }

    fn told(self: &Arc<Self>, method: &str, params: &Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                if let Some(path) = params["uri"].as_str().and_then(path_of) {
                    self.has_diagnostics(path, params["diagnostics"].clone());
                }
            }
            "$/progress" => {
                let value = &params["value"];
                let words = [&value["title"], &value["message"]].map(|it| it.as_str().unwrap_or_default());
                match value["kind"].as_str() {
                    Some("end") => self.say(None),
                    _ => self.say(Some(words.join(" ").trim().to_owned()).filter(|words| !words.is_empty())),
                }
            }
            // Roslyn has loaded its solution, so what it said about files before may be wrong.
            "workspace/projectInitializationComplete" => {
                self.say(None);
                let paths: Vec<PathBuf> = lock(&self.documents).keys().cloned().collect();
                paths.into_iter().for_each(|path| self.pull_soon(path));
            }
            _ => {}
        }
    }

    fn has_diagnostics(&self, path: PathBuf, diagnostics: Value) {
        lock(&self.diagnostics).insert(path.clone(), diagnostics.clone());
        self.diagnosed.send_modify(|count| *count += 1);
        let _ = self.notices.send(Notice::Diagnostics { path, diagnostics });
    }

    /// Tells the server a file's text, when it does not know it yet.
    pub fn text(self: &Arc<Self>, path: &Path, language: &str, text: &str) {
        let mut documents = lock(&self.documents);
        let version = match documents.get_mut(path) {
            Some(known) if known.text == text => return,
            Some(known) => {
                known.version += 1;
                text.clone_into(&mut known.text);
                known.version
            }
            None => {
                documents.insert(path.to_owned(), Document { version: 0, text: text.to_owned() });
                0
            }
        };
        if version == 0 {
            let document = json!({ "uri": uri(path), "languageId": language, "version": 0, "text": text });
            self.tell("textDocument/didOpen", json!({ "textDocument": document }));
        } else {
            let document = json!({ "uri": uri(path), "version": version });
            self.tell(
                "textDocument/didChange",
                json!({ "textDocument": document, "contentChanges": [{ "text": text }] }),
            );
        }
        drop(documents);
        self.pull_soon(path.to_owned());
    }

    pub fn saved(&self, path: &Path) {
        self.tell("textDocument/didSave", json!({ "textDocument": { "uri": uri(path) } }));
    }

    pub fn close(&self, path: &Path) {
        if lock(&self.documents).remove(path).is_some() {
            self.tell("textDocument/didClose", json!({ "textDocument": { "uri": uri(path) } }));
        }
    }

    fn pulls_diagnostics(&self) -> bool {
        !lock(&self.abilities)["diagnosticProvider"].is_null() || self.name == "roslyn"
    }

    fn pull_soon(self: &Arc<Self>, path: PathBuf) {
        if !self.pulls_diagnostics() {
            return;
        }
        let server = self.clone();
        let version = lock(&self.documents).get(&path).map(|document| document.version);
        tokio::spawn(async move {
            tokio::time::sleep(PULL_AFTER).await;
            // A newer text asks for itself.
            if version == lock(&server.documents).get(&path).map(|document| document.version) {
                server.pull(&path).await;
            }
        });
    }

    async fn pull(&self, path: &Path) {
        let params = json!({ "textDocument": { "uri": uri(path) } });
        if let Ok(report) = self.ask("textDocument/diagnostic", params).await
            && report["items"].is_array()
        {
            self.has_diagnostics(path.to_owned(), report["items"].clone());
        }
    }

    /// The problems in a file, waiting for the server to have seen its present text.
    pub async fn diagnostics(&self, path: &Path) -> Value {
        if self.pulls_diagnostics() {
            self.pull(path).await;
        } else if !lock(&self.diagnostics).contains_key(path) {
            let mut diagnosed = self.diagnosed.subscribe();
            let has =
                async { while diagnosed.changed().await.is_ok() && !lock(&self.diagnostics).contains_key(path) {} };
            let _ = tokio::time::timeout(DIAGNOSED_WITHIN, has).await;
        } else {
            // What it knows may be of the text before; it soon says so.
            tokio::time::sleep(PULL_AFTER * 2).await;
        }
        lock(&self.diagnostics).get(path).cloned().unwrap_or_default()
    }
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
        },
        "textDocument": {
            "synchronization": { "didSave": true },
            "publishDiagnostics": { "relatedInformation": true },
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
    })
}
