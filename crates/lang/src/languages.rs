//! Languages, and the servers that know them: starting the ones a file needs, keeping them told of its text, and asking
//! them.

mod answers;
mod server;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use casterm_proto::Event;
use casterm_proto::request::Symbol;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::UnboundedSender;

use self::server::Server;
use crate::tools::{self, Tool};
use crate::wire::lock;

/// What `languages.toml` says.
#[derive(Deserialize)]
pub(crate) struct Known {
    languages: BTreeMap<String, Language>,
    servers: Vec<ServerRule>,
    formatters: Vec<Formatter>,
    pub adapters: Vec<Tool>,
}

pub(crate) static KNOWN: LazyLock<Known> = LazyLock::new(|| {
    let known = toml::from_str(include_str!("languages.toml"));
    known.unwrap_or_else(|error: toml::de::Error| panic!("languages.toml: {}", error.message()))
});

#[derive(Debug, Deserialize)]
pub struct Language {
    /// Its files' endings, or their whole names.
    files: Vec<String>,
    /// What comments a line out: a mark before it, or two around it with a space between them.
    #[serde(default = "slashes")]
    pub comment: String,
    highlight: Option<String>,
}

fn slashes() -> String {
    "//".into()
}

impl Language {
    /// The language of a file, by the name LSP has for it.
    pub fn of(path: &Path) -> Option<(&'static str, &'static Self)> {
        let name = path.file_name()?.to_str()?;
        let ending = path.extension().and_then(|ending| ending.to_str()).unwrap_or(name).to_lowercase();
        let known = |language: &Self| language.files.iter().any(|it| *it == name || *it == ending);
        KNOWN.languages.iter().find(|(_, language)| known(language)).map(|(name, language)| (name.as_str(), language))
    }

    /// The name a highlighter knows it by.
    pub fn highlight<'a>(&'a self, name: &'a str) -> &'a str {
        self.highlight.as_deref().unwrap_or(name)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ServerRule {
    #[serde(flatten)]
    tool: Tool,
    languages: Vec<String>,
    #[serde(default)]
    roots: Vec<String>,
    /// What the server gets when it asks for its settings.
    #[serde(default)]
    settings: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Formatter {
    languages: Vec<String>,
    command: Vec<String>,
    #[serde(default)]
    marks: Vec<String>,
}

#[derive(Clone)]
pub struct Languages(Arc<Inner>);

struct Inner {
    rules: Vec<ServerRule>,
    /// One per server and project.
    running: Mutex<HashMap<(String, PathBuf), Arc<Server>>>,
    /// Texts that editors hold, saved or not.
    held: Mutex<HashMap<PathBuf, String>>,
    /// Servers that were said to be missing.
    missing: Mutex<HashSet<String>>,
    /// Takes what servers say without being asked.
    news: UnboundedSender<Event>,
}

/// How long a server may think. Large solutions take their time when they are first asked.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
const FORMAT_WITHIN: Duration = Duration::from_secs(20);

impl Languages {
    /// The user's servers come first, and replace a built-in one of the same name.
    pub fn new(added: Vec<ServerRule>, news: UnboundedSender<Event>) -> Self {
        let mut rules = added;
        for rule in &KNOWN.servers {
            if !rules.iter().any(|own| own.tool.name == rule.tool.name) {
                rules.push(rule.clone());
            }
        }
        Self(Arc::new(Inner {
            rules,
            running: Mutex::default(),
            held: Mutex::default(),
            missing: Mutex::default(),
            news,
        }))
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
        if let (Ok(text), Some((language, _))) = (self.text(path), Language::of(path)) {
            server.text(path, language, &text);
        }
    }

    /// The servers for a file, once they are ready, starting those that do not run.
    async fn servers_for(&self, path: &Path) -> Vec<Arc<Server>> {
        let Some((language, _)) = Language::of(path) else { return Vec::new() };
        let rules = self.0.rules.iter().filter(|rule| rule.languages.iter().any(|it| it == language));
        let servers: Vec<_> = rules.filter_map(|rule| self.server(rule, path)).collect();
        for server in &servers {
            server.ready().await;
        }
        servers
    }

    fn server(&self, rule: &ServerRule, path: &Path) -> Option<Arc<Server>> {
        let name = &rule.tool.name;
        // A server without its project, such as Tailwind's, has nothing to say about the file.
        let alone = rule.tool.install().and(path.parent()).map(Path::to_owned);
        let root = tools::root_with(path, &rule.roots).or(alone)?;
        // Held until it runs, so that two who ask at once get one server.
        let mut running = lock(&self.0.running);
        let key = (name.clone(), root.clone());
        if let Some(server) = running.get(&key).filter(|server| !server.has_ended()) {
            return Some(server.clone());
        }
        let Some(program) = rule.tool.find(&root) else {
            if let Some(install) = rule.tool.install().filter(|_| lock(&self.0.missing).insert(name.clone())) {
                self.say(name, "not installed".into(), Some(install));
            }
            return None;
        };
        match Server::start(rule, &program, &root, path, self.0.news.clone()) {
            Ok(server) => {
                running.insert(key, server.clone());
                Some(server)
            }
            Err(error) => {
                self.say(name, format!("{error:#}"), None);
                None
            }
        }
    }

    fn say(&self, server: &str, status: String, install: Option<String>) {
        let _ = self.0.news.send(Event::LanguageServer { name: server.into(), status: Some(status), install });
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
        let (language, _) = Language::of(path).context("the file's language is not known")?;
        for formatter in KNOWN.formatters.iter().filter(|it| it.languages.iter().any(|it| it == language)) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_ending_or_its_name() {
        let known = |path: &str| {
            Language::of(Path::new(path)).map(|(name, language)| (name, language.highlight(name), &*language.comment))
        };
        assert_eq!(known("src/Main.RS"), Some(("rust", "rust", "//")));
        assert_eq!(known("app.tsx"), Some(("typescriptreact", "tsx", "//")));
        assert_eq!(known("Dockerfile"), Some(("dockerfile", "dockerfile", "#")));
        assert_eq!(known("notes"), None);
        assert!(KNOWN.servers.iter().flat_map(|rule| &rule.languages).all(|it| KNOWN.languages.contains_key(it)));
        assert!(KNOWN.formatters.iter().flat_map(|rule| &rule.languages).all(|it| KNOWN.languages.contains_key(it)));
    }
}
