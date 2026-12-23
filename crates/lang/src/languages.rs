//! Language servers: starting the ones a file needs, keeping them told of its text, and asking them.

mod answers;
mod server;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use casterm_proto::request::Symbol;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::UnboundedSender;

use self::server::Server;
use crate::tools;

#[derive(Clone, Debug, Default, Deserialize)]
struct Rules {
    /// Each language's file endings and names.
    #[serde(default)]
    languages: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    servers: Vec<ServerRule>,
    #[serde(default)]
    formatters: Vec<Formatter>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ServerRule {
    name: String,
    languages: Vec<String>,
    command: Vec<String>,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    install: Option<String>,
    /// What the server gets when it asks for its settings.
    #[serde(default)]
    settings: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct Formatter {
    languages: Vec<String>,
    command: Vec<String>,
    #[serde(default)]
    marks: Vec<String>,
}

/// What servers say without being asked.
#[derive(Clone, Debug)]
pub enum Notice {
    Diagnostics {
        path: PathBuf,
        diagnostics: Value,
    },
    /// What a server does; `None` once it is ready.
    Status {
        name: String,
        status: Option<String>,
    },
    /// A server a file needs is not installed; `install` installs it.
    Missing {
        name: String,
        install: Option<String>,
    },
}

#[derive(Clone)]
pub struct Languages(Arc<Inner>);

struct Inner {
    rules: Rules,
    /// One per server and project.
    servers: Mutex<HashMap<(String, PathBuf), Arc<Server>>>,
    /// Texts that editors hold, saved or not.
    held: Mutex<HashMap<PathBuf, String>>,
    missing: Mutex<Vec<String>>,
    notices: UnboundedSender<Notice>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long a server may think. Large solutions take their time when they are first asked.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
const FORMAT_WITHIN: Duration = Duration::from_secs(20);

impl Languages {
    pub fn new(added: Vec<ServerRule>, notices: UnboundedSender<Notice>) -> Result<Self> {
        let mut rules: Rules = toml::from_str(include_str!("languages.toml")).context("languages.toml")?;
        rules.servers.retain(|rule| added.iter().all(|own| own.name != rule.name));
        rules.servers.splice(0..0, added);
        Ok(Self(Arc::new(Inner {
            rules,
            servers: Mutex::default(),
            held: Mutex::default(),
            missing: Mutex::default(),
            notices,
        })))
    }

    pub fn language_of(&self, path: &Path) -> Option<&str> {
        let name = path.file_name()?.to_str()?;
        let ending = path.extension().and_then(|ending| ending.to_str()).unwrap_or(name);
        let known = |names: &Vec<String>| names.iter().any(|it| it == name || it == ending);
        self.0.rules.languages.iter().find(|(_, names)| known(names)).map(|(language, _)| language.as_str())
    }

    /// The text of a file as an editor holds it, or as it is on disk.
    fn text(&self, path: &Path) -> Result<String> {
        if let Some(held) = lock(&self.0.held).get(path) {
            return Ok(held.clone());
        }
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
    }

    /// Takes an editor's text for a file, or that it closed the file. What is asked from here on is about this text.
    pub fn hold(&self, path: &Path, text: Option<String>) {
        match text {
            Some(text) => lock(&self.0.held).insert(path.to_owned(), text),
            None => lock(&self.0.held).remove(path),
        };
    }

    /// Tells the servers of a file about the text an editor holds, or that none does any more.
    pub async fn tell(&self, path: &Path, saved: bool) {
        let closed = !lock(&self.0.held).contains_key(path);
        for server in self.servers_for(path).await {
            if closed {
                server.close(path);
            } else {
                self.tell_text(&server, path);
                if saved {
                    server.saved(path);
                }
            }
        }
    }

    fn tell_text(&self, server: &Arc<Server>, path: &Path) {
        if let (Ok(text), Some(language)) = (self.text(path), self.language_of(path)) {
            server.text(path, language, &text);
        }
    }

    /// The running servers for a file, starting those that are not.
    async fn servers_for(&self, path: &Path) -> Vec<Arc<Server>> {
        let Some(language) = self.language_of(path) else { return Vec::new() };
        let mut found = Vec::new();
        for rule in self.0.rules.servers.iter().filter(|rule| rule.languages.iter().any(|it| it == language)) {
            let root = tools::root_with(path, &rule.roots);
            // A server without its project, such as Tailwind's, has nothing to say about the file.
            let Some(root) = root.or_else(|| path.parent().map(Into::into).filter(|_| rule.install.is_some())) else {
                continue;
            };
            let key = (rule.name.clone(), root.clone());
            let running = lock(&self.0.servers).get(&key).filter(|server| !server.ended()).cloned();
            if let Some(server) = running {
                found.push(server);
                continue;
            }
            let Some(program) = tools::find(&rule.command[0], &root) else {
                self.say_missing(rule);
                continue;
            };
            match Server::start(rule, &program, &root, path, self.0.notices.clone()) {
                Ok(server) => {
                    lock(&self.0.servers).insert(key, server.clone());
                    found.push(server);
                }
                Err(error) => {
                    let _ = self
                        .0
                        .notices
                        .send(Notice::Status { name: rule.name.clone(), status: Some(format!("{error:#}")) });
                }
            }
        }
        for server in &found {
            server.ready().await;
        }
        found
    }

    fn say_missing(&self, rule: &ServerRule) {
        let mut missing = lock(&self.0.missing);
        if !missing.contains(&rule.name) && rule.install.is_some() {
            missing.push(rule.name.clone());
            let install =
                rule.install.as_ref().map(|command| command.replace("$TOOLS", &tools::installed().to_string_lossy()));
            let _ = self.0.notices.send(Notice::Missing { name: rule.name.clone(), install });
        }
    }

    /// Asks the servers of a file in turn, until one has an answer.
    pub async fn ask(&self, path: &Path, method: &str, params: Value) -> Result<Value> {
        let servers = self.servers_for(path).await;
        if servers.is_empty() {
            bail!("no language server knows {}", path.display());
        }
        let mut last = Value::Null;
        for server in servers.iter().filter(|server| server.can(method)) {
            self.tell_text(server, path);
            let answer = tokio::time::timeout(ANSWER_WITHIN, server.ask(method, params.clone()))
                .await
                .with_context(|| format!("{} does not answer", server.name))??;
            let empty = answer.is_null() || answer.as_array().is_some_and(Vec::is_empty);
            if !empty {
                return Ok(answer);
            }
            last = answer;
        }
        Ok(last)
    }

    async fn ask_at(&self, symbol: &Symbol, method: &str, more: Value) -> Result<Value> {
        let text = self.text(&symbol.path)?;
        let position = answers::position(&text, symbol)?;
        let mut params = json!({ "textDocument": { "uri": server::uri(&symbol.path) }, "position": position });
        if let (Some(params), Some(more)) = (params.as_object_mut(), more.as_object()) {
            params.extend(more.clone());
        }
        self.ask(&symbol.path, method, params).await
    }

    /// Where a symbol is defined, as lines an agent reads.
    pub async fn definition(&self, symbol: &Symbol) -> Result<String> {
        let answer = self.ask_at(symbol, "textDocument/definition", json!({})).await?;
        Ok(answers::places(&answer, |path| self.text(path)))
    }

    pub async fn usages(&self, symbol: &Symbol) -> Result<String> {
        let context = json!({ "context": { "includeDeclaration": true } });
        let answer = self.ask_at(symbol, "textDocument/references", context).await?;
        Ok(answers::places(&answer, |path| self.text(path)))
    }

    pub async fn hover(&self, symbol: &Symbol) -> Result<String> {
        Ok(answers::hover(&self.ask_at(symbol, "textDocument/hover", json!({})).await?))
    }

    /// The problems in some files, each as a line.
    pub async fn diagnostics(&self, paths: &[PathBuf]) -> Result<String> {
        let mut lines = Vec::new();
        for path in paths {
            for server in self.servers_for(path).await {
                self.tell_text(&server, path);
                lines.extend(answers::problems(path, &server.diagnostics(path).await));
            }
        }
        lines.sort();
        lines.dedup();
        Ok(if lines.is_empty() { "No problems".into() } else { lines.join("\n") })
    }

    /// A file's text as its project formats it.
    pub async fn format(&self, path: &Path) -> Result<Option<String>> {
        let text = self.text(path)?;
        let language = self.language_of(path).context("the file's language is not known")?;
        for formatter in self.0.rules.formatters.iter().filter(|it| it.languages.iter().any(|it| it == language)) {
            let root = tools::root_with(path, &["package.json".into(), ".git".into()]).unwrap_or_default();
            let marked = formatter.marks.is_empty() || tools::root_with(path, &formatter.marks).is_some();
            if let Some(program) = tools::find(&formatter.command[0], &root).filter(|_| marked) {
                return run_formatter(&program, &formatter.command[1..], path, &text).await.map(Some);
            }
        }
        let params = json!({
            "textDocument": { "uri": server::uri(path) },
            "options": { "tabSize": 4, "insertSpaces": true },
        });
        let edits = self.ask(path, "textDocument/formatting", params).await?;
        Ok(answers::apply_edits(&text, &edits))
    }
}

async fn run_formatter(program: &Path, arguments: &[String], path: &Path, text: &str) -> Result<String> {
    let file = path.to_string_lossy();
    let mut child = tokio::process::Command::new(program)
        .args(arguments.iter().map(|argument| argument.replace("$FILE", &file)))
        .current_dir(path.parent().unwrap_or(Path::new("/")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().context("no way to write to the formatter")?;
    let text = text.to_owned();
    tokio::spawn(async move { stdin.write_all(text.as_bytes()).await });
    let output =
        tokio::time::timeout(FORMAT_WITHIN, child.wait_with_output()).await.context("the formatter hangs")??;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}
