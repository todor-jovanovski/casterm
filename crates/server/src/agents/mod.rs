//! What the agents in terminals do: what they report themselves, and what their process, title and screen say of those
//! that do not. The rules for reading them are in [`rules`].

mod questions;
mod rules;

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use casterm_proto::agent::Report;
use casterm_proto::{Agent, AgentState, Event, PaneId};

use self::questions::Question;
pub use self::rules::{Agents, Rule, plain_title};
use crate::core::{Core, now};
use crate::pty::Running;

/// How many of the last lines an agent's own status and questions take.
const STATUS_LINES: usize = 24;
/// An agent that worked is idle once it has looked so for this long, and not between two steps of its work.
const SETTLED_AFTER: Duration = Duration::from_millis(900);
/// A question that is there for less than this has been read by nobody.
const READ_AFTER: Duration = Duration::from_millis(300);
/// How long a program has for a key before the next one comes.
const BETWEEN_KEYS: Duration = Duration::from_millis(40);

impl Core {
    /// An agent's word about itself, which outranks what its screen looks like.
    pub(crate) fn report(&mut self, id: PaneId, report: Report) {
        if let Some(terminal) = self.terminals.get_mut(&id) {
            terminal.told.reports = true;
        }
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let agent = pane.agent.get_or_insert_with(|| idle("agent"));
        if let Some(name) = report.name {
            agent.name = name;
        }
        agent.message = report.message;
        agent.progress = report.progress;
        agent.resume = report.resume.or(agent.resume.take());
        self.changed();
        self.agent_is(id, report.state);
    }

    /// Moves an agent to a state, telling the user when it wants them and they are elsewhere.
    fn agent_is(&mut self, id: PaneId, state: AgentState) {
        let focused = self.terminals.get(&id).is_some_and(|terminal| terminal.focused());
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let Some(agent) = &mut pane.agent else { return };
        let state = match (state, agent.state) {
            // News the user sees as it happens is no news.
            (AgentState::Done | AgentState::Failed, _) if focused => AgentState::Idle,
            (AgentState::Idle, AgentState::Working) if !focused => AgentState::Done,
            // Being idle does not take back news the user has not seen.
            (AgentState::Idle, news @ (AgentState::Done | AgentState::Failed)) if !focused => news,
            _ => state,
        };
        if agent.state == state {
            return;
        }
        (agent.state, agent.since, agent.ask) = (state, now(), None);
        if state == AgentState::Blocked
            && let Some(terminal) = self.terminals.get_mut(&id)
        {
            // An agent may say that it asks before its question is there.
            terminal.check_at = Some(Instant::now() + SETTLED_AFTER);
        }
        if !focused && state.wants_user() {
            let what = match state {
                AgentState::Blocked => "asks",
                AgentState::Failed => "failed",
                _ => "is done",
            };
            let title = format!("{} {what}", agent.name);
            let body = agent.message.clone().unwrap_or_else(|| pane.title.clone());
            self.tell(&Event::Notification { pane: Some(id), title, body, of_agent: true });
        }
        self.changed();
    }

    /// The user is in a pane, or left it: its agent's news is seen.
    pub(crate) fn pane_focused(&mut self, id: PaneId, viewer: u64, focused: bool) {
        let viewers = self.terminals.get_mut(&id).into_iter().flat_map(|terminal| &mut terminal.viewers);
        viewers.filter(|it| it.id == viewer).for_each(|it| it.focused = focused);
        let agent = self.state.panes.get(&id).and_then(|pane| pane.agent_state());
        if let Some(state @ (AgentState::Done | AgentState::Failed)) = agent.filter(|_| focused) {
            self.agent_is(id, state);
        }
    }

    /// Looks at what runs in a terminal and where, and at its screen for an agent that does not report itself.
    pub(crate) fn check(&mut self, id: PaneId) {
        let Some(running) = self.terminals.get(&id).map(|terminal| terminal.pty.running()) else { return };
        self.follow_program(id, &running);
        self.follow_agent(id, &running);
        self.read_question(id);
        self.check_branch(id);
        self.settle_waits();
        self.changed();
    }

    /// Keeps a shell's pane in step with where the user went and what runs there. A command keeps the folder it starts
    /// again in, and the name it was asked for by.
    fn follow_program(&mut self, id: PaneId, running: &Running) {
        let (Some(terminal), Some(pane)) = (self.terminals.get(&id), self.state.panes.get_mut(&id)) else { return };
        if !pane.content.is_shell() {
            return;
        }
        if let Some(folder) = &running.folder {
            pane.cwd.clone_from(folder);
        }
        if terminal.told.title.is_empty() {
            running.name().clone_into(&mut pane.title);
        }
    }

    fn follow_agent(&mut self, id: PaneId, running: &Running) {
        let (Some(terminal), Some(pane)) = (self.terminals.get_mut(&id), self.state.panes.get_mut(&id)) else { return };
        let Some(known) = self.agents.of_process(&running.arguments) else {
            let at_prompt = running.is_first && pane.content.is_shell();
            if at_prompt && pane.agent.take().is_some() {
                // The agent ended, and its title with it.
                (terminal.told.reports, terminal.settling) = (false, false);
                terminal.told.title.clear();
                terminal.check_at = Some(Instant::now() + SETTLED_AFTER);
            }
            return;
        };
        if terminal.told.reports {
            return;
        }
        if pane.agent.as_ref().is_none_or(|agent| agent.name != known.name) {
            pane.agent = Some(idle(&known.name));
        }
        let screen = terminal.engine.text(Some(STATUS_LINES), false).unwrap_or_default();
        let state = known.read(&terminal.told.title, &screen, terminal.told.progress);
        let stops = state == AgentState::Idle && pane.agent_state() == Some(AgentState::Working);
        terminal.settling = stops && !terminal.settling;
        if terminal.settling {
            terminal.check_at = Some(Instant::now() + SETTLED_AFTER);
        } else {
            self.agent_is(id, state);
        }
    }

    fn question(&self, id: PaneId) -> Option<Question> {
        Question::read(&self.terminals.get(&id)?.engine.text(Some(STATUS_LINES), false).ok()?)
    }

    /// Finds the answers an agent offers that asks, to be given from wherever the user is.
    fn read_question(&mut self, id: PaneId) {
        if self.state.panes.get(&id).and_then(|pane| pane.agent_state()) != Some(AgentState::Blocked) {
            return;
        }
        let ask = self.question(id).map(|question| question.ask);
        let agent = self.state.panes.get_mut(&id).and_then(|pane| pane.agent.as_mut());
        if let (Some(agent), Some(terminal)) = (agent, self.terminals.get_mut(&id))
            && agent.ask != ask
        {
            (agent.ask, terminal.asked_at) = (ask, Some(Instant::now()));
        }
    }

    /// Gives an agent one of the answers it offers, by the keys the user would press. The question must still be the one
    /// the user saw, and not one that came as they answered the one before.
    pub(crate) fn reply(&mut self, id: PaneId, answer: usize) -> Result<()> {
        let now = Instant::now();
        let asked = self.question(id);
        let agent = self.state.panes.get(&id).and_then(|pane| pane.agent.as_ref()).context("no agent is there")?;
        let ask = agent.ask.clone().context("the agent asks nothing that can be answered from here")?;
        ensure!((1..=ask.answers.len()).contains(&answer), "there are the answers 1 to {}", ask.answers.len());
        let terminal = self.terminal(id)?;
        // One from before the daemon was replaced has been there for long.
        let is_read = terminal.asked_at.is_none_or(|at| now.duration_since(at) >= READ_AFTER);
        let Some(question) = asked.filter(|question| is_read && question.ask == ask) else {
            terminal.check_at = Some(now);
            bail!("the agent asks something else now");
        };
        let keys = question.keys_to(answer - 1);
        let keys = keys.iter().map(|key| terminal.engine.encode_key(key)).collect::<Result<Vec<_>, _>>()?;
        let input = terminal.pty.input();
        terminal.check_at = Some(now + SETTLED_AFTER);
        // It is answered once, whatever the agent makes of that.
        if let Some(agent) = self.state.panes.get_mut(&id).and_then(|pane| pane.agent.as_mut()) {
            agent.ask = None;
        }
        self.changed();
        self.runtime.spawn(async move {
            for key in keys {
                let _ = input.send_async(key).await;
                tokio::time::sleep(BETWEEN_KEYS).await;
            }
        });
        Ok(())
    }
}

fn idle(name: &str) -> Agent {
    Agent {
        name: name.into(),
        state: AgentState::Idle,
        message: None,
        ask: None,
        progress: None,
        since: now(),
        resume: None,
    }
}
