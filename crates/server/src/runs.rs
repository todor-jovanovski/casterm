//! Runs: a project's run configurations in panes of a tab of their own.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use casterm_lang::runs::Run;
use casterm_proto::request::Open;
use casterm_proto::{PaneContent, PaneId, SessionId, Side};
use serde_json::{Value, json};

use crate::core::{Core, Message};

const TAB: &str = "Runs";
/// How long a run may take to end after it is interrupted, before its terminal closes on it.
const ENDS_WITHIN: Duration = Duration::from_secs(5);

/// The run with a name, which its kind may be left out of when only one matches.
pub(crate) fn named(runs: Vec<Run>, name: &str) -> Result<Run> {
    if let Some(run) = runs.iter().find(|run| run.name == name) {
        return Ok(run.clone());
    }
    let close: Vec<&Run> = runs.iter().filter(|run| run.name.split_once(':').is_some_and(|(_, it)| it == name)).collect();
    match close.as_slice() {
        [run] => Ok((*run).clone()),
        [] => {
            let names: Vec<&str> = runs.iter().map(|run| run.name.as_str()).collect();
            bail!("no run \"{name}\"; there are {}", if names.is_empty() { "none".into() } else { names.join(", ") })
        }
        several => bail!("which one? {}", several.iter().map(|run| run.name.as_str()).collect::<Vec<_>>().join(", ")),
    }
}

impl Core {
    /// The pane a run is in, in a session of its project.
    fn run_pane(&self, name: &str, root: &Path) -> Option<PaneId> {
        let sessions = self.state.sessions.iter().filter(|session| session.root.starts_with(root) || root.starts_with(&session.root));
        sessions.flat_map(|session| session.panes()).find(|pane| {
            matches!(&self.state.panes[pane].content, PaneContent::Terminal { run: Some(run), .. } if run == name)
        })
    }

    pub(crate) fn runs_with_panes(&self, runs: &[Run], root: &Path) -> Value {
        let runs: Vec<Value> = runs
            .iter()
            .map(|run| {
                let mut value = serde_json::to_value(run).unwrap_or_default();
                let pane = self.run_pane(&run.name, root).filter(|pane| self.state.panes[pane].exited.is_none());
                if let Some(pane) = pane {
                    value["pane"] = json!(pane);
                }
                value
            })
            .collect();
        json!({ "runs": runs })
    }

    /// Starts a run beside the project's other runs, or again where it runs, leaving the user where they are.
    pub(crate) fn start_run(&mut self, run: &Run, root: &Path) -> Result<PaneId> {
        if let Some(pane) = self.run_pane(&run.name, root) {
            self.restart(pane)?;
            return Ok(pane);
        }
        let mut command: Vec<String> = Vec::new();
        if !run.env.is_empty() {
            command.push("env".into());
            command.extend(run.env.iter().map(|(name, value)| format!("{name}={value}")));
        }
        command.extend(["sh".into(), "-c".into(), run.command.clone()]);
        let open = Open { command, cwd: Some(run.cwd.clone()), background: true, ..Open::default() };
        let session = self.project_session(root)?;
        let others = self
            .state
            .session(session)
            .and_then(|session| session.tabs.iter().find(|tab| tab.name.as_deref() == Some(TAB)))
            .and_then(|tab| tab.layout.panes().last().copied());
        let pane = match others {
            Some(beside) => self.split(Some(beside), Side::Right, open)?,
            None => self.new_tab(Some(session), None, Some(TAB.into()), open)?,
        };
        if let Some(pane) = self.state.panes.get_mut(&pane) {
            pane.title.clone_from(&run.name);
            if let PaneContent::Terminal { run: named, .. } = &mut pane.content {
                *named = Some(run.name.clone());
            }
        }
        self.changed();
        Ok(pane)
    }

    fn project_session(&self, root: &Path) -> Result<SessionId> {
        let own = self.state.sessions.iter().find(|session| session.root == root);
        own.or(self.state.active()).map(|session| session.id).context("no session is open")
    }

    pub(crate) fn stop_run(&mut self, name: &str, root: &Path) -> Result<()> {
        let pane = self.run_pane(name, root).with_context(|| format!("{name} does not run"))?;
        let terminal = self.terminals.get(&pane).with_context(|| format!("{name} does not run"))?;
        terminal.pty.write(*b"\x03");
        let (core, pid) = (self.messages.clone(), terminal.pty.pid);
        self.runtime.spawn(async move {
            tokio::time::sleep(ENDS_WITHIN).await;
            let end = move |core: &mut Core| {
                let running = core.state.panes.get(&pane).is_some_and(|pane| pane.exited.is_none());
                if let Some(terminal) = core.terminals.get(&pane).filter(|terminal| running && terminal.pty.pid == pid) {
                    terminal.pty.hang_up();
                }
            };
            let _ = core.send_async(Message::Then(Box::new(end))).await;
        });
        Ok(())
    }
}
