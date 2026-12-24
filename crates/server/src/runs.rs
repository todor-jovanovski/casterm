//! Runs: a project's run configurations, in panes of a tab of their own.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use casterm_lang::runs::{self, Run};
use casterm_paper::Folder;
use casterm_proto::request::Open;
use casterm_proto::{PaneId, SessionId, Side};
use serde_json::{Value, json};

use crate::core::Core;

const TAB: &str = "Runs";
/// How long a run may take to end after it is interrupted, before its terminal closes on it.
const ENDS_WITHIN: Duration = Duration::from_secs(5);

/// A run has started once it has written nothing for a moment, or after `STARTS_WITHIN` at last.
const STARTED: Duration = Duration::from_millis(1500);
const STARTS_WITHIN: Duration = Duration::from_secs(15);

/// Where a folder's project starts.
pub(crate) fn project(folder: PathBuf) -> PathBuf {
    casterm_git::checkout(&folder).unwrap_or(folder)
}

pub(crate) async fn find(root: PathBuf) -> Result<Vec<Run>> {
    Ok(tokio::task::spawn_blocking(move || runs::find(&root, Folder::of(&root).path())).await?)
}

/// Runs as an agent reads them.
fn listed(runs: &[Value], root: &Path) -> String {
    let lines = runs.iter().map(|run| {
        let [name, command, cwd] = ["name", "command", "cwd"].map(|what| run[what].as_str().unwrap_or_default());
        let within = Path::new(cwd).strip_prefix(root).ok().filter(|path| !path.as_os_str().is_empty());
        let within = within.map(|path| format!(" in {}", path.display())).unwrap_or_default();
        let runs = run["pane"].as_u64().map(|pane| format!(", which is running in pane {pane}")).unwrap_or_default();
        format!("{name}: {command}{within}{runs}")
    });
    let lines: Vec<String> = lines.collect();
    if lines.is_empty() { "Nothing to run was found".into() } else { lines.join("\n") }
}

/// The run with a name, which its kind may be left out of when only one matches.
pub(crate) fn named(runs: Vec<Run>, name: &str) -> Result<Run> {
    if let Some(run) = runs.iter().find(|run| run.name == name) {
        return Ok(run.clone());
    }
    let names = |runs: &[Run]| runs.iter().map(|run| run.name.as_str()).collect::<Vec<_>>().join(", ");
    let close = |run: &Run| run.name.split_once(':').is_some_and(|(_, it)| it == name);
    let (mut close, others): (Vec<Run>, Vec<Run>) = runs.into_iter().partition(close);
    match (close.pop(), others.is_empty()) {
        (Some(run), _) if close.is_empty() => Ok(run),
        (Some(run), _) => bail!("which one? {}, {}", names(&close), run.name),
        (None, true) => bail!("no run \"{name}\", as nothing to run was found"),
        (None, false) => bail!("no run \"{name}\"; there are {}", names(&others)),
    }
}

impl Core {
    /// A project's run configurations, each with its pane while it runs.
    pub(crate) fn runs(&self, cwd: Option<PathBuf>) -> impl Future<Output = Result<Value>> + Send + use<> {
        let (core, root) = (self.messages.clone(), project(self.folder(cwd, None)));
        async move {
            let runs = find(root.clone()).await?;
            Self::then(&core, move |core| core.with_panes(&runs, &root)).await?
        }
    }

    fn with_panes(&self, runs: &[Run], root: &Path) -> Result<Value> {
        let runs = runs.iter().map(|run| {
            let mut value = serde_json::to_value(run)?;
            let pane = self.run_pane(&run.name, root).filter(|pane| self.state.panes[pane].exited.is_none());
            if let Some(pane) = pane {
                value["pane"] = json!(pane);
            }
            Ok(value)
        });
        let values = runs.collect::<Result<Vec<_>>>()?;
        Ok(json!({ "text": listed(&values, root), "runs": values }))
    }

    /// Starts a run in a pane, and again where it runs already.
    pub(crate) fn start(
        &self,
        name: String,
        cwd: Option<PathBuf>,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let (core, root) = (self.messages.clone(), project(self.folder(cwd, None)));
        async move {
            let run = named(find(root.clone()).await?, &name)?;
            let name = run.name.clone();
            let pane = Self::then(&core, move |core| core.start_run(run, &root)).await??;
            let mut started = Self::settled(&core, pane, STARTED, STARTS_WITHIN).await?;
            started["text"] =
                json!(format!("{name} is in pane {pane}.\n\n{}", started["text"].as_str().unwrap_or_default()));
            started["pane"] = json!(pane);
            Ok(started)
        }
    }

    /// Starts a run beside the project's other runs, leaving the user where they are.
    fn start_run(&mut self, run: Run, root: &Path) -> Result<PaneId> {
        if let Some(pane) = self.run_pane(&run.name, root) {
            self.restart(pane)?;
            return Ok(pane);
        }
        let session = self.state.sessions.iter().find(|session| session.root == root).map(|session| session.id);
        let open = Open {
            command: vec!["sh".into(), "-c".into(), run.command],
            cwd: Some(run.cwd),
            run: Some(run.name),
            env: run.env,
            background: true,
            ..Open::default()
        };
        self.open_tab(session, None, None, open)
    }

    /// Opens a tab, or for a run without a tab of its own name a pane among the session's other runs.
    pub(crate) fn open_tab(
        &mut self,
        session: Option<SessionId>,
        beside: Option<PaneId>,
        name: Option<String>,
        open: Open,
    ) -> Result<PaneId> {
        if open.run.is_none() || name.is_some() {
            return self.new_tab(session, beside, name, open);
        }
        let session = self.session_for(session, beside);
        let runs = session.and_then(|id| self.state.session(id)).and_then(|session| {
            session.tabs.iter().find(|tab| tab.name.as_deref() == Some(TAB))?.layout.panes().last().copied()
        });
        match runs {
            Some(last) => self.split(Some(last), Side::Right, false, open),
            None => self.new_tab(session, None, Some(TAB.into()), open),
        }
    }

    /// The pane a run is in, in a session of its project.
    fn run_pane(&self, name: &str, root: &Path) -> Option<PaneId> {
        let sessions = self.state.sessions.iter();
        let own = sessions.filter(|session| session.root.starts_with(root) || root.starts_with(&session.root));
        own.flat_map(|session| session.panes()).find(|pane| self.state.panes[pane].content.run() == Some(name))
    }

    /// Interrupts a run, closes its terminal on it when it does not end, and gives its pane.
    pub(crate) fn stop(&mut self, name: &str, cwd: Option<PathBuf>) -> Result<PaneId> {
        let root = project(self.folder(cwd, None));
        let pane = self.run_pane(name, &root).with_context(|| format!("{name} does not run"))?;
        let terminal = self.terminal(pane)?;
        terminal.pty.write(*b"\x03");
        let (run, core) = (terminal.run, self.messages.clone());
        self.runtime.spawn(async move {
            tokio::time::sleep(ENDS_WITHIN).await;
            let end = move |core: &mut Self| {
                let running = core.state.panes.get(&pane).is_some_and(|pane| pane.exited.is_none());
                if let Ok(terminal) = core.terminal(pane)
                    && running
                    && terminal.run == run
                {
                    terminal.pty.hang_up();
                }
            };
            Self::then(&core, end).await
        });
        Ok(pane)
    }
}
