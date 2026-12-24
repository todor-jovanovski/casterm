//! What is asked of the debugger: which project it is about, and what its answers wait for.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use casterm_lang::{Launch, Start, Step};
use casterm_proto::PaneId;
use casterm_proto::debugger::{Breakpoint, Program};
use casterm_proto::request::Debugging;
use casterm_term::shell_words;
use serde_json::{Value, json};

use crate::core::Core;
use crate::runs::{find, named, project};

/// How long a program may take to its next stop before the answer says that it runs.
const GOES_ON_FOR: Duration = Duration::from_secs(3);
/// How long a run may take to end before it starts again under the debugger.
const ENDS_WITHIN: Duration = Duration::from_secs(6);
const LOOKS: Duration = Duration::from_millis(50);

impl Core {
    /// Does what is asked with the program of the project around a folder. `agent` is the pane of the agent that asks.
    pub(crate) fn debug(
        &self,
        cwd: Option<PathBuf>,
        agent: Option<PaneId>,
        action: Debugging,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let (core, debugger, cwd) = (self.messages.clone(), self.debugger.clone(), self.folder(cwd, agent));
        async move {
            let root = project(cwd.clone());
            let step = match action {
                Debugging::Start { name, command } => {
                    let (name, cwd, launch) = match (name, command) {
                        (Some(name), command) if command.is_empty() => {
                            let run = named(find(root.clone()).await?, &name)?;
                            let Some(launch) = run.debug else {
                                bail!("{} cannot be debugged; start what it runs as a command", run.name)
                            };
                            // Its other one has what it needs, such as its port.
                            let (stopped, folder) = (run.name.clone(), root.clone());
                            let runs = Self::then(&core, move |core| core.stop(&stopped, Some(folder)).ok()).await?;
                            if let Some(pane) = runs {
                                Self::ended(&core, pane).await?;
                            }
                            (run.name, run.cwd, launch)
                        }
                        (None, command) if !command.is_empty() => {
                            (shell_words(&command), cwd.clone(), Launch::of_command(&command, &cwd)?)
                        }
                        _ => bail!("say what to debug: the name of a run configuration, or a command"),
                    };
                    debugger.start(Start { root: root.clone(), name, cwd, launch, agent }).await?;
                    debugger.starts(&root).await;
                    return debugger.told(&root).await;
                }
                Debugging::Break { path, line, condition, log } => {
                    let says = line_of(&path, line)?;
                    let does = if log.is_some() { "writes" } else { "stops" };
                    let text = format!("It {does} at {}:{line}: {says}", path.display());
                    debugger.set(Breakpoint { path, line, condition, log, verified: true }).await?;
                    return Ok(json!({ "text": text }));
                }
                Debugging::Clear { path, line } => {
                    let was = debugger.clear(&path, line).await?;
                    let text = if was { "Removed" } else { "There was none" };
                    return Ok(json!({ "text": text }));
                }
                Debugging::Exceptions { stop } => return Ok(json!(debugger.stop_at(stop).await?)),
                Debugging::Look { frame } => return debugger.look(&root, frame, true).await,
                Debugging::Eval { expression, frame } => {
                    return debugger.evaluate(&root, &expression, frame.unwrap_or_default()).await;
                }
                Debugging::Wait { timeout } => {
                    if !debugger.rests(&root, Duration::from_secs(timeout)).await {
                        bail!("it still runs after {timeout} s");
                    }
                    return debugger.told(&root).await;
                }
                Debugging::Stop => {
                    debugger.end(&root).await;
                    return debugger.told(&root).await;
                }
                Debugging::Pause => {
                    debugger.pause(&root).await?;
                    None
                }
                Debugging::Continue => Some(Step::Continue),
                Debugging::Over => Some(Step::Over),
                Debugging::Into => Some(Step::Into),
                Debugging::Out => Some(Step::Out),
            };
            if let Some(step) = step {
                debugger.step(&root, step).await?;
            }
            debugger.rests(&root, GOES_ON_FOR).await;
            debugger.told(&root).await
        }
    }

    /// Ends the programs of sessions that are closed, which nobody would see any more.
    pub(crate) fn end_unseen(&self) {
        let programs = self.debugger.state().programs;
        let is_seen = |program: &Program| {
            let agent = program.agent.is_some_and(|agent| self.state.panes.contains_key(&agent));
            agent || self.state.sessions.iter().any(|session| program.is_in(&session.root))
        };
        for program in programs.into_iter().filter(|program| program.runs && !is_seen(program)) {
            let debugger = self.debugger.clone();
            self.runtime.spawn(async move { debugger.end(&program.root).await });
        }
    }

    /// Waits until a run in a pane has ended.
    async fn ended(core: &flume::Sender<crate::core::Message>, pane: PaneId) -> Result<()> {
        let mut waited = Duration::ZERO;
        let runs = move |core: &mut Self| core.state.panes.get(&pane).is_some_and(|pane| pane.exited.is_none());
        while Self::then(core, runs).await? && waited < ENDS_WITHIN {
            tokio::time::sleep(LOOKS).await;
            waited += LOOKS;
        }
        Ok(())
    }
}

/// What a line of a file says, for whoever may have counted wrong.
fn line_of(path: &Path, line: u32) -> Result<String> {
    let text = std::fs::read_to_string(path).map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))?;
    match text.lines().nth((line as usize).saturating_sub(1)) {
        Some(words) => Ok(words.trim().to_owned()),
        None => bail!("{} has no line {line}", path.display()),
    }
}
