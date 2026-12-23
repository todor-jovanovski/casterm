//! Requests that wait for something to happen in a pane.

use std::time::{Duration, Instant};

use casterm_proto::request::Until;
use casterm_proto::{AgentState, PaneId};
use serde_json::{Value, json};

use crate::core::{Answer, Core};

pub(crate) struct Wait {
    pane: PaneId,
    until: Until,
    text: Option<String>,
    began: Instant,
    deadline: Instant,
    /// When to look again although nothing happened, for a pane that falls quiet.
    look_at: Instant,
    /// Whether the agent has worked since, so a wait started with its prompt does not end before it begins.
    worked: bool,
    answer: Option<Answer>,
}

const QUIET: Duration = Duration::from_secs(1);
/// An agent that shows no work this long after a wait began had nothing to do.
const AGENT_STARTS_WITHIN: Duration = Duration::from_secs(5);

impl Wait {
    pub fn due(&self) -> Instant {
        self.deadline.min(self.look_at)
    }
}

impl Core {
    pub(crate) fn wait(&mut self, pane: PaneId, until: Until, text: Option<String>, timeout: u64, answer: Answer) {
        let now = Instant::now();
        self.waits.push(Wait {
            pane,
            until,
            text,
            began: now,
            deadline: now + Duration::from_secs(timeout),
            look_at: now + QUIET,
            worked: false,
            answer: Some(answer),
        });
        self.settle_waits();
    }

    pub(crate) fn settle_waits(&mut self) {
        let now = Instant::now();
        let mut waits = std::mem::take(&mut self.waits);
        waits.retain_mut(|wait| {
            let outcome = self.outcome(wait, now);
            if let Some(outcome) = outcome
                && let Some(answer) = wait.answer.take()
            {
                let _ = answer.send(outcome);
            }
            wait.look_at = now + QUIET;
            wait.answer.as_ref().is_some_and(|answer| !answer.is_closed())
        });
        self.waits.extend(waits);
    }

    fn outcome(&self, wait: &mut Wait, now: Instant) -> Option<Result<Value, String>> {
        let Some(pane) = self.state.panes.get(&wait.pane) else {
            return Some(match wait.until {
                Until::Exit => Ok(json!({ "exit": 0 })),
                _ => Err(format!("pane {} closed", wait.pane)),
            });
        };
        let terminal = self.terminals.get(&wait.pane);
        let happened = match wait.until {
            Until::Exit => pane.exited.map(|code| json!({ "exit": code })),
            Until::Agent => {
                let state = pane.agent_state().unwrap_or_default();
                wait.worked |= state == AgentState::Working;
                let started = wait.worked || state.wants_user() || wait.began.elapsed() > AGENT_STARTS_WITHIN;
                (started && state != AgentState::Working).then(|| json!({ "state": state }))
            }
            Until::Quiet => terminal
                .is_none_or(|terminal| terminal.last_output.elapsed() >= QUIET)
                .then(|| json!({ "quiet": true })),
            Until::Text => {
                let text = wait.text.as_deref().unwrap_or_default();
                let screen = terminal.and_then(|terminal| terminal.engine.text(None, false).ok());
                screen.is_some_and(|screen| screen.contains(text)).then(|| json!({ "found": text }))
            }
        };
        match happened {
            Some(what) => Some(Ok(what)),
            None if now >= wait.deadline => Some(Err("nothing happened in time".into())),
            None => None,
        }
    }

    pub(crate) fn settle_waits_on_exit(&mut self, pane: PaneId, code: i32) {
        for wait in self.waits.iter_mut().filter(|wait| wait.pane == pane && wait.until == Until::Exit) {
            if let Some(answer) = wait.answer.take() {
                let _ = answer.send(Ok(json!({ "exit": code })));
            }
        }
        self.waits.retain(|wait| wait.answer.is_some());
    }
}
