//! Requests that wait for something to happen in a pane, and answer with what it shows then.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use casterm_proto::request::Until;
use casterm_proto::{AgentState, PaneId};
use casterm_term::KeyPress;
use serde_json::{Value, json};

use crate::core::{Answer, Core, Message};

pub(crate) struct Wait {
    pane: PaneId,
    what: Awaited,
    began: Instant,
    deadline: Instant,
    /// When to look again although nothing happened, for a pane that falls quiet.
    look_at: Instant,
    /// Whether the agent has worked since, so a wait started with its prompt does not end before it begins.
    worked: bool,
    answer: Option<Answer>,
}

enum Awaited {
    /// What someone waits for, and the text of it.
    Asked(Until, Option<String>),
    /// That the program is done with what it was given: that it has written nothing for this long, or has ended. It is
    /// answered at the deadline at last.
    Settles(Duration),
}

const QUIET: Duration = Duration::from_secs(1);
/// An agent that shows no work this long after a wait began had nothing to do.
const AGENT_STARTS_WITHIN: Duration = Duration::from_secs(5);
/// How long a program is quiet once it has shown what a key or a line did, and how long that takes at most.
const SHOWN: Duration = Duration::from_millis(300);
const SHOWS_WITHIN: Duration = Duration::from_secs(3);
/// How much of a terminal an answer has, unless its program draws the whole screen.
const LINES: usize = 30;

impl Wait {
    pub fn due(&self) -> Instant {
        self.deadline.min(self.look_at)
    }

    /// How long nothing may be written for this wait to be over.
    fn quiet(&self) -> Duration {
        if let Awaited::Settles(quiet) = self.what { quiet } else { QUIET }
    }
}

impl Core {
    pub(crate) fn wait(&mut self, pane: PaneId, until: Until, text: Option<String>, timeout: u64, answer: Answer) {
        self.wait_for(pane, Awaited::Asked(until, text), Duration::from_secs(timeout), answer);
    }

    /// Types into a pane, and answers with what its program made of that.
    pub(crate) fn type_into(&mut self, pane: PaneId, text: &str, enter: bool, answer: Answer) {
        let typed = self.terminal(pane).and_then(|terminal| {
            terminal.pty.write(terminal.engine.encode_paste(text)?);
            if enter {
                terminal.pty.write(*b"\r");
            }
            Ok(())
        });
        self.show_after(typed, pane, SHOWS_WITHIN, answer);
    }

    /// Presses keys in a pane, and answers with what its program made of them.
    pub(crate) fn press(&mut self, pane: PaneId, keys: &[String], answer: Answer) {
        let named = keys.iter().map(|key| {
            KeyPress::named(key).with_context(|| format!("there is no key {key}; Enter, Down, Ctrl+C and y are some"))
        });
        let pressed = named.collect::<Result<Vec<_>>>().and_then(|keys| self.press_keys(pane, &keys));
        let takes = pressed.as_ref().copied().unwrap_or_default();
        self.show_after(pressed.map(drop), pane, takes + SHOWS_WITHIN, answer);
    }

    fn show_after(&mut self, done: Result<()>, pane: PaneId, within: Duration, answer: Answer) {
        match done {
            Ok(()) => self.wait_for(pane, Awaited::Settles(SHOWN), within, answer),
            Err(error) => drop(answer.send(Err(format!("{error:#}")))),
        }
    }

    /// Waits until a program that has just started has written nothing for a while, or has ended.
    pub(crate) async fn settled(
        core: &flume::Sender<Message>,
        pane: PaneId,
        quiet: Duration,
        within: Duration,
    ) -> Result<Value> {
        let (answer, settled) = tokio::sync::oneshot::channel();
        Self::then(core, move |core| core.wait_for(pane, Awaited::Settles(quiet), within, answer)).await?;
        settled.await?.map_err(anyhow::Error::msg)
    }

    fn wait_for(&mut self, pane: PaneId, what: Awaited, within: Duration, answer: Answer) {
        let now = Instant::now();
        let mut wait =
            Wait { pane, what, began: now, deadline: now + within, look_at: now, worked: false, answer: Some(answer) };
        wait.look_at += wait.quiet();
        self.waits.push(wait);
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
            wait.look_at = now + wait.quiet();
            wait.answer.as_ref().is_some_and(|answer| !answer.is_closed())
        });
        self.waits.extend(waits);
    }

    fn outcome(&self, wait: &mut Wait, now: Instant) -> Option<Result<Value, String>> {
        let Some(pane) = self.state.panes.get(&wait.pane) else {
            return Some(match wait.what {
                Awaited::Asked(Until::Exit, _) | Awaited::Settles(_) => {
                    Ok(json!({ "exit": 0, "text": "It has ended, and its pane is closed" }))
                }
                Awaited::Asked(..) => Err(format!("pane {} closed", wait.pane)),
            });
        };
        let is_quiet = |for_long: Duration| {
            let terminal = self.terminals.get(&wait.pane);
            terminal.is_none_or(|terminal| terminal.last_output.elapsed() >= for_long)
        };
        let ended = || pane.exited.map(|code| self.ended_as(wait.pane, code));
        let shows = |mut what: Value, words: String| {
            what["text"] = json!(self.with_screen(wait.pane, words));
            what
        };
        let happened = match &wait.what {
            Awaited::Asked(Until::Exit, _) => ended(),
            Awaited::Asked(Until::Agent, _) => {
                let state = pane.agent_state().unwrap_or_default();
                wait.worked |= state == AgentState::Working;
                let started = wait.worked || state.wants_user() || wait.began.elapsed() > AGENT_STARTS_WITHIN;
                let is_done = started && state != AgentState::Working;
                let does = match state {
                    AgentState::Blocked => "asks",
                    AgentState::Failed => "failed",
                    AgentState::Done => "is done",
                    AgentState::Working | AgentState::Idle => "is idle",
                };
                let says = pane.agent.as_ref().and_then(|agent| agent.message.as_ref()).map(|says| format!(": {says}"));
                let words = format!("The agent {does}{}", says.unwrap_or_default());
                is_done.then(|| shows(json!({ "state": state }), words))
            }
            Awaited::Asked(Until::Quiet, _) => {
                is_quiet(QUIET).then(|| shows(json!({ "quiet": true }), "It has written nothing for a second".into()))
            }
            Awaited::Asked(Until::Text, text) => {
                let text = text.as_deref().unwrap_or_default();
                let is_there = self.screen(wait.pane).is_some_and(|screen| screen.contains(text));
                is_there.then(|| shows(json!({ "found": text }), format!("It says \"{text}\"")))
            }
            Awaited::Settles(quiet) => {
                let is_over = wait.began.elapsed() >= *quiet && is_quiet(*quiet) || now >= wait.deadline;
                ended().or_else(|| is_over.then(|| shows(json!({}), String::new())))
            }
        };
        match happened {
            Some(what) => Some(Ok(what)),
            None if now >= wait.deadline => {
                let waited = wait.deadline.duration_since(wait.began).as_secs();
                let words = format!("nothing of that happened in {waited} s; it shows now:");
                Some(Err(self.with_screen(wait.pane, words)))
            }
            None => None,
        }
    }

    pub(crate) fn settle_waits_on_exit(&mut self, pane: PaneId, code: i32) {
        let ended = self.ended_as(pane, code);
        for wait in self.waits.iter_mut().filter(|wait| wait.pane == pane) {
            if matches!(wait.what, Awaited::Asked(Until::Exit, _) | Awaited::Settles(_))
                && let Some(answer) = wait.answer.take()
            {
                let _ = answer.send(Ok(ended.clone()));
            }
        }
        self.waits.retain(|wait| wait.answer.is_some());
    }

    fn ended_as(&self, pane: PaneId, code: i32) -> Value {
        json!({ "exit": code, "text": self.with_screen(pane, format!("It has ended with exit code {code}")) })
    }

    /// What a pane's terminal shows, with some lines above that where it is small.
    fn screen(&self, pane: PaneId) -> Option<String> {
        let engine = &self.terminals.get(&pane)?.engine;
        let lines = (!engine.full_screen()).then(|| LINES.max(engine.size().rows.into()));
        engine.text(lines, false).ok()
    }

    /// Some words, and under them the last of what a pane's terminal shows.
    fn with_screen(&self, pane: PaneId, words: String) -> String {
        let is_whole = self.terminals.get(&pane).is_some_and(|terminal| terminal.engine.full_screen());
        let screen = self.screen(pane).unwrap_or_default();
        let lines: Vec<&str> = screen.lines().collect();
        let from = if is_whole { 0 } else { lines.len().saturating_sub(LINES) };
        let parts = [words, lines[from..].join("\n")];
        parts.into_iter().filter(|part| !part.trim().is_empty()).collect::<Vec<_>>().join("\n\n")
    }
}
