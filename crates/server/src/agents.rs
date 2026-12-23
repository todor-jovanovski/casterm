//! Which agent runs in a terminal and what it is doing, read off its processes, title and screen when it does not
//! report it itself.

use std::path::Path;

use anyhow::{Context, Result};
use casterm_proto::AgentState;
use regex::RegexSet;
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Rules {
    any: Signs,
    agents: Vec<Rule>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Signs {
    working: Vec<String>,
    blocked: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Rule {
    name: String,
    programs: Vec<String>,
    /// The command that picks up the last conversation in a folder.
    resume: Option<String>,
    #[serde(flatten)]
    signs: Signs,
}

pub struct Agents {
    agents: Vec<Known>,
}

pub struct Known {
    pub name: String,
    pub resume: Option<String>,
    programs: Vec<String>,
    working: RegexSet,
    blocked: RegexSet,
}

/// Programs that run agents' scripts, by the start of their name, as `python3.12` has.
const INTERPRETERS: [&str; 7] = ["node", "bun", "deno", "python", "sh", "bash", "zsh"];
/// How many of the last lines an agent's own status and questions take.
pub const STATUS_LINES: usize = 24;

impl Agents {
    pub fn new(added: Vec<Rule>) -> Result<Self> {
        let rules: Rules = toml::from_str(include_str!("agents.toml")).context("agents.toml")?;
        let patterns = |any: &[String], own: &[String]| RegexSet::new(any.iter().chain(own));
        // The user's rules come first, so they replace a built-in one for the same program.
        let agents = added
            .into_iter()
            .chain(rules.agents)
            .map(|rule| {
                Ok(Known {
                    working: patterns(&rules.any.working, &rule.signs.working)?,
                    blocked: patterns(&rules.any.blocked, &rule.signs.blocked)?,
                    name: rule.name,
                    resume: rule.resume,
                    programs: rule.programs,
                })
            })
            .collect::<Result<_, regex::Error>>()?;
        Ok(Self { agents })
    }

    /// The agent a process is, by its program or by the script an interpreter runs.
    pub fn of_process(&self, arguments: &[String]) -> Option<&Known> {
        let (program, rest) = arguments.split_first()?;
        let program = Path::new(program).file_name()?.to_str()?;
        let named = |name: &str| self.agents.iter().find(|agent| agent.programs.iter().any(|program| program == name));
        named(program).or_else(|| {
            let interpreter = INTERPRETERS.iter().any(|interpreter| program.starts_with(interpreter));
            let script = rest.iter().find(|argument| !argument.starts_with('-')).filter(|_| interpreter)?;
            named(Path::new(script).file_stem()?.to_str()?)
        })
    }

    pub fn named(&self, name: &str) -> Option<&Known> {
        self.agents.iter().find(|agent| agent.name == name)
    }
}

impl Known {
    /// What the agent seems to do: a question on its screen outranks the signs of work around it.
    pub fn read(&self, title: &str, screen: &str, progress: bool) -> AgentState {
        if self.blocked.is_match(screen) {
            AgentState::Blocked
        } else if progress || spins(title) || self.working.is_match(screen) {
            AgentState::Working
        } else {
            AgentState::Idle
        }
    }
}

/// Whether a title starts with a spinner's braille dots, as several agents show their work.
fn spins(title: &str) -> bool {
    title.trim_start().starts_with(|first: char| ('\u{2801}'..='\u{28ff}').contains(&first))
}

/// A title without the spinner and marks agents put before it, which change while they work, and without the user and
/// machine shells put before their folder.
pub fn plain_title(title: &str) -> &str {
    let title = title
        .trim_start_matches(|c: char| {
            c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c) || "✳✶✻✽✢·•●○◐◑◒◓⏳".contains(c)
        })
        .trim_end();
    match title.split_once(':') {
        Some((machine, folder)) if machine.contains('@') && !machine.contains(' ') => {
            folder.trim().rsplit('/').next().unwrap_or(folder)
        }
        _ => title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agents() -> Agents {
        Agents::new(Vec::new()).unwrap()
    }

    #[test]
    fn an_agent_is_its_program_or_the_script_an_interpreter_runs() {
        let name = |line: &str| {
            let arguments: Vec<String> = line.split(' ').map(Into::into).collect();
            agents().of_process(&arguments).map(|agent| agent.name.clone())
        };
        assert_eq!(name("/usr/local/bin/claude --continue").as_deref(), Some("claude"));
        assert_eq!(name("node --no-warnings /opt/codex/bin/codex.js").as_deref(), Some("codex"));
        assert_eq!(name("bash /opt/homebrew/bin/castro --resume").as_deref(), Some("castro"));
        assert_eq!(name("vim claude.md"), None);
        assert_eq!(name("-zsh"), None);
    }

    #[test]
    fn questions_outrank_work() {
        let agents = agents();
        let claude = agents.named("claude").unwrap();
        let read = |title, screen| claude.read(title, screen, false);
        assert_eq!(read("⠙ Fixing", "> "), AgentState::Working);
        assert_eq!(read("", "Pondering… (12s · esc to interrupt)"), AgentState::Working);
        assert_eq!(read("⠙ x", "Do you want to make this edit to a.rs?\n❯ 1. Yes"), AgentState::Blocked);
        assert_eq!(read("✳ Done", "> "), AgentState::Idle);
        assert_eq!(plain_title("⠙ Fixing the test"), "Fixing the test");
        assert_eq!(plain_title("me@mac:~/projects/casterm"), "casterm");
    }
}
