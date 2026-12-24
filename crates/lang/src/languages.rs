//! Languages, and the servers that know them: starting the ones a file needs, keeping them told of its text, and asking
//! them.

mod answers;
mod disk;
mod edits;
mod problems;
mod progress;
mod roslyn;
mod server;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use casterm_proto::request::Symbol;
use casterm_proto::{Event, paths};
use futures::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;

use self::answers::CheckedFile;
use self::progress::Progress;
use self::server::{Ended, Loading, Project, Server};
pub use self::server::{path_of, uri};
use crate::text;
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
    /// By name and what each was started for: a project's folder, or what Roslyn loads.
    running: Mutex<HashMap<(String, PathBuf), Arc<Server>>>,
    /// Texts that editors hold, saved or not.
    held: Mutex<HashMap<PathBuf, Arc<str>>>,
    /// Servers that were said to be missing.
    missing: Mutex<HashSet<String>>,
    /// Takes what servers say without being asked.
    news: UnboundedSender<Event>,
}

const FORMAT_WITHIN: Duration = Duration::from_secs(20);
/// How long a server that nobody needs keeps running, since the larger ones take gigabytes.
const IDLE: Duration = Duration::from_secs(30 * 60);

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
            return Ok(held.to_string());
        }
        if !path.exists() {
            bail!("{} does not exist", path.display());
        }
        let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        crate::text::read(&bytes).map(|(text, _)| text).with_context(|| format!("{} is no text file", path.display()))
    }

    /// Takes an editor's text for a file. What is asked from here on is about this text.
    pub fn hold(&self, path: &Path, text: String) {
        lock(&self.0.held).insert(path.to_owned(), text.into());
    }

    /// Takes note that no editor holds a file any more, or any file at all without one, which is then about the disk
    /// again. No server is started to hear it.
    pub fn release(&self, path: Option<&Path>) {
        let mut held = lock(&self.0.held);
        let released: Vec<PathBuf> = match path {
            Some(path) => held.remove_entry(path).map(|(path, _)| path).into_iter().collect(),
            None => held.drain().map(|(path, _)| path).collect(),
        };
        drop(held);
        let running: Vec<Arc<Server>> = lock(&self.0.running).values().cloned().collect();
        for server in running {
            released.iter().for_each(|path| server.close(path));
        }
    }

    /// Tells the servers of a file about the text an editor holds.
    pub async fn tell(&self, path: &Path, saved: bool) {
        for server in self.servers(path).await.unwrap_or_default() {
            server.started().await;
            // Read now and told at once, so that no older text comes after a newer one.
            let held = lock(&self.0.held);
            match held.get(path) {
                Some(text) if server.text(path, text) => {}
                Some(_) => server.show_again(path),
                None => server.close(path),
            }
            drop(held);
            if saved {
                server.saved(path);
            }
        }
    }

    /// Brings a server up to date with what editors hold, with the files it has open, and with one it is asked about.
    fn tell_texts(&self, server: &Arc<Server>, path: &Path) {
        for (path, text) in lock(&self.0.held).iter().filter(|(held, _)| *held == path || server.knows(held)) {
            server.text(path, text);
        }
        server.open().iter().for_each(|path| server.read(path));
        server.read(path);
    }

    /// The servers for a file, starting those that do not run, or why there are none.
    async fn servers(&self, path: &Path) -> Result<Vec<Arc<Server>>> {
        let (language, _) =
            Language::of(path).with_context(|| format!("it is not known which language {} is in", path.display()))?;
        let (mut servers, mut problems) = (Vec::new(), Vec::new());
        for rule in self.0.rules.iter().filter(|rule| rule.languages.iter().any(|it| it == language)) {
            match self.server(rule, path).await {
                Ok(server) => servers.extend(server),
                Err(error) => problems.push(format!("{error:#}")),
            }
        }
        if servers.is_empty() {
            match problems.is_empty() {
                true => bail!("no language server for {language} is set up"),
                false => bail!("{}", problems.join("\n")),
            }
        }
        Ok(servers)
    }

    /// What a rule's server would be started for to know a file, unless it has nothing to do with it.
    async fn project(&self, rule: &ServerRule, path: &Path) -> Option<Project> {
        if rule.tool.name == "roslyn"
            && let Some(target) = roslyn::target(path, &self.targets()).await
        {
            return Some(Project { folder: target.parent()?.to_owned(), whole: true, target: Some(target) });
        }
        if let Some(folder) = tools::root_with(path, &rule.roots) {
            return Some(Project { folder, whole: true, target: None });
        }
        // Without its project, a server such as Tailwind's has nothing to say about a file.
        let folder = rule.tool.install().and(path.parent())?.to_owned();
        Some(Project { folder, whole: false, target: None })
    }

    /// The server a rule gives a file, unless it has nothing to do with it.
    async fn server(&self, rule: &ServerRule, path: &Path) -> Result<Option<Arc<Server>>> {
        let name = &rule.tool.name;
        let Some(project) = self.project(rule, path).await else { return Ok(None) };
        // Held until it runs, so that two who ask at once get one server.
        let mut running = lock(&self.0.running);
        let key = (name.clone(), project.target.as_ref().unwrap_or(&project.folder).clone());
        let failures = match running.get(&key) {
            Some(server) if server.is_broken() => bail!(server.end_error()),
            Some(server) if !server.has_ended() => return Ok(Some(server.clone())),
            ended => ended.map_or(0, |server| server.failures()),
        };
        let Some(program) = rule.tool.find(path) else {
            let install = rule.tool.install();
            if install.is_some() && lock(&self.0.missing).insert(name.clone()) {
                self.say(rule, "not installed".into(), install.clone());
            }
            let how = install.map(|install| format!("; install it with: {install}")).unwrap_or_default();
            bail!("{name} is not installed{how}");
        };
        let started = Server::start(rule, &program, project, failures, self.0.news.clone());
        let server = started.inspect_err(|error| self.say(rule, format!("{error:#}"), None))?;
        running.insert(key, server.clone());
        self.end_when_idle(server.clone());
        Ok(Some(server))
    }

    /// The solutions and projects that are loaded.
    fn targets(&self) -> Vec<PathBuf> {
        let running = lock(&self.0.running);
        running
            .values()
            .filter(|server| !server.has_ended())
            .filter_map(|server| server.project.target.clone())
            .collect()
    }

    fn end_when_idle(&self, server: Arc<Server>) {
        let languages = self.clone();
        tokio::spawn(async move {
            while !server.has_ended() {
                tokio::time::sleep(IDLE).await;
                let edited = server.open().iter().any(|path| lock(&languages.0.held).contains_key(path));
                if !edited && server.idle() >= IDLE {
                    server.end().await;
                }
            }
        });
    }

    /// Ends every server, before the daemon becomes another one, which would not know them.
    pub async fn end(&self) {
        let running: Vec<_> = lock(&self.0.running).drain().map(|(_, server)| server).collect();
        join_all(running.iter().map(|server| server.end())).await;
    }

    fn say(&self, server: &ServerRule, status: String, install: Option<String>) {
        let (name, languages) = (server.tool.name.clone(), server.languages.clone());
        let _ = self.0.news.send(Event::LanguageServer { name, languages, status: Some(status), install });
    }

    /// Asks the servers of a file in turn, until one has an answer.
    pub async fn ask(&self, path: &Path, method: &str, params: Value) -> Result<Value> {
        let servers = self.servers(path).await?;
        join_all(servers.iter().map(|server| server.started())).await;
        self.ask_each(&servers, path, method, &params).await
    }

    async fn ask_each(&self, servers: &[Arc<Server>], path: &Path, method: &str, params: &Value) -> Result<Value> {
        let mut last = Value::Null;
        for server in servers.iter().filter(|server| server.can(method)) {
            self.tell_texts(server, path);
            let answer = server.ask(method, params.clone()).await?;
            let empty = answer.is_null() || answer.as_array().is_some_and(Vec::is_empty);
            if !empty {
                return Ok(answer);
            }
            last = answer;
        }
        Ok(last)
    }

    /// The servers for a file, once they have loaded its project.
    async fn loaded(&self, path: &Path, wait: Duration) -> Result<Vec<Arc<Server>>> {
        let until = Instant::now() + wait;
        let servers = self.servers(path).await?;
        for server in &servers {
            server.wait(until, Progress::starting).await?;
            // Many load a project only once they are shown a file of it.
            self.tell_texts(server, path);
            server.wait(until, Progress::loading).await?;
        }
        Ok(servers)
    }

    async fn ask_about(&self, symbol: &Symbol, wait: Duration, method: &str, more: &Value) -> Result<Value> {
        // At once, and again once the servers have loaded, as the text may have changed meanwhile.
        answers::position(&self.text(&symbol.path)?, symbol)?;
        let servers = self.loaded(&symbol.path, wait).await?;
        if !servers.iter().any(|server| server.can(method)) {
            // One that ended might have been able to.
            if let Some(ended) = servers.iter().find(|server| server.has_ended()) {
                bail!(ended.end_error());
            }
            let names: Vec<&str> = servers.iter().map(|server| server.name.as_str()).collect();
            bail!("{} cannot tell that", names.join(" and "));
        }
        let position = answers::position(&self.text(&symbol.path)?, symbol)?;
        let mut params = json!({ "textDocument": { "uri": uri(&symbol.path) }, "position": position });
        if let (Some(params), Some(more)) = (params.as_object_mut(), more.as_object()) {
            params.extend(more.clone());
        }
        self.ask_each(&servers, &symbol.path, method, &params).await
    }

    /// Where a symbol is defined.
    pub async fn definition(&self, symbol: &Symbol, wait: Duration) -> Result<Value> {
        let more = json!({});
        let found = twice(|| self.ask_about(symbol, wait, "textDocument/definition", &more)).await;
        answered(found.map(|found| answers::places(&found, |path| self.text(path))))
    }

    pub async fn usages(&self, symbol: &Symbol, wait: Duration) -> Result<Value> {
        let more = json!({ "context": { "includeDeclaration": false } });
        let found = twice(|| self.ask_about(symbol, wait, "textDocument/references", &more)).await;
        answered(found.map(|found| answers::places(&found, |path| self.text(path))))
    }

    pub async fn hover(&self, symbol: &Symbol, wait: Duration) -> Result<Value> {
        let more = json!({});
        let found = twice(|| self.ask_about(symbol, wait, "textDocument/hover", &more)).await;
        answered(found.map(|found| json!({ "text": answers::hover(&found) })))
    }

    /// Renames a symbol wherever it is used. Its files change on disk, where whatever shows them follows.
    pub async fn rename(&self, symbol: &Symbol, to: &str, wait: Duration) -> Result<Value> {
        let more = json!({ "newName": to });
        let found = twice(|| self.ask_about(symbol, wait, "textDocument/rename", &more)).await;
        answered(found.and_then(|edit| self.change_files(&edit, &symbol.name, to)))
    }

    /// Makes the edits of a rename, in all of its files or, where one is not as the server knows it, in none.
    fn change_files(&self, edit: &Value, from: &str, to: &str) -> Result<Value> {
        let mut changed = Vec::new();
        for (path, edits) in answers::edits_by_file(edit) {
            let (text, form) =
                text::read(&std::fs::read(&path)?).with_context(|| format!("{} is no text", path.display()))?;
            ensure!(
                text == self.text(&path)?,
                "{} has changes that are not saved yet; ask again in a moment",
                path.display()
            );
            let new = edits::apply(&text, &json!(edits)).context("the language server gave no edits")?;
            let new = form.write(&new).map_err(|error| anyhow!("{}: {error}", path.display()))?;
            changed.push((path, new, edits.len()));
        }
        ensure!(!changed.is_empty(), "the language server finds nothing to rename");
        let places: usize = changed.iter().map(|(.., places)| places).sum();
        let files: Vec<String> = changed.iter().map(|(path, ..)| path.display().to_string()).collect();
        for (path, new, _) in changed {
            paths::write(&path, new)?;
        }
        let text = format!("Renamed {from} to {to} in {places} places of these files:\n{}", files.join("\n"));
        Ok(json!({ "text": text, "files": files }))
    }

    /// The problems in some files.
    pub async fn diagnostics(&self, paths: &[PathBuf], wait: Duration) -> Result<Value> {
        let files = join_all(paths.iter().map(|path| self.check(path, wait))).await;
        answered(files.into_iter().collect::<Result<_>>().map(answers::checked))
    }

    /// Checks a file. One that cannot be checked says why, beside the others.
    async fn check(&self, path: &Path, wait: Duration) -> Result<CheckedFile> {
        match twice(|| self.problems(path, wait)).await {
            Err(error) if !error.is::<Loading>() => {
                let error = Some(format!("{error:#}"));
                Ok(CheckedFile { path: path.to_owned(), problems: Vec::new(), note: None, error })
            }
            checked => checked,
        }
    }

    async fn problems(&self, path: &Path, wait: Duration) -> Result<CheckedFile> {
        // First, so that no server starts for a file that is not there.
        self.text(path)?;
        let servers = self.loaded(path, wait).await?;
        let text = self.text(path)?;
        let (mut problems, mut notes, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        for server in &servers {
            match server.problems(path).await {
                Ok((found, looked)) => {
                    problems.extend(answers::problems(&text, &found));
                    notes.extend((!looked).then(|| format!("{} said nothing about it", server.name)));
                }
                Err(error) => failed.push(error),
            }
        }
        if failed.len() == servers.len() {
            return Err(failed.swap_remove(0));
        }
        problems.sort();
        // rust-analyzer and the compiler, for one, both find what is wrong in a place.
        problems.dedup_by(|a, b| a.is_same(b));
        notes.extend(failed.iter().map(|error| format!("{error:#}")));
        let note = Some(notes.join(", ")).filter(|note| !note.is_empty());
        Ok(CheckedFile { path: path.to_owned(), problems, note, error: None })
    }

    /// A file's text as its project formats it.
    pub async fn format(&self, path: &Path) -> Result<Option<String>> {
        let text = self.text(path)?;
        let (language, _) = Language::of(path).context("the file's language is not known")?;
        for formatter in KNOWN.formatters.iter().filter(|it| it.languages.iter().any(|it| it == language)) {
            let marked = formatter.marks.is_empty() || tools::root_with(path, &formatter.marks).is_some();
            if let Some(program) = tools::find(&formatter.command[0], path).filter(|_| marked) {
                return run_formatter(&program, &formatter.command[1..], path, &text).await.map(Some);
            }
        }
        let params = json!({
            "textDocument": { "uri": uri(path) },
            "options": { "tabSize": 4, "insertSpaces": true },
        });
        let edits = self.ask(path, "textDocument/formatting", params).await?;
        Ok(edits::apply(&text, &edits))
    }
}

/// Does what a server may end over, as Roslyn does now and then, once more when it did. It is started again for that.
async fn twice<T, Work: Future<Output = Result<T>>>(work: impl Fn() -> Work) -> Result<T> {
    match work().await {
        Err(error) if error.is::<Ended>() => work().await,
        done => done,
    }
}

/// An answer for whoever asked, which may be what a server is still doing before it can give one.
fn answered(found: Result<impl Serialize>) -> Result<Value> {
    match found {
        Err(error) if error.is::<Loading>() => {
            Ok(json!({ "text": format!("{error}; ask again in a moment"), "loading": error.to_string() }))
        }
        found => Ok(serde_json::to_value(found?)?),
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
