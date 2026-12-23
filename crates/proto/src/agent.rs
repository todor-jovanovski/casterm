//! What a pane's agent is doing, as it reports it (OSC 7501 or the API) or as the daemon reads it off its screen.

use clap::{Args, ValueEnum};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum AgentState {
    /// Waiting for a prompt, with nothing new to see.
    #[default]
    Idle,
    Working,
    /// Waiting for an answer or a permission.
    Blocked,
    /// Finished since the user last looked at the pane.
    Done,
    Failed,
}

impl AgentState {
    /// Whether the user has something to do or see in the pane.
    pub fn wants_user(self) -> bool {
        matches!(self, Self::Blocked | Self::Done | Self::Failed)
    }

    /// How urgent the state is, for a tab or session that shows its most urgent pane's.
    pub fn urgency(self) -> u8 {
        match self {
            Self::Blocked => 4,
            Self::Failed => 3,
            Self::Done => 2,
            Self::Working => 1,
            Self::Idle => 0,
        }
    }
}

/// An agent's own word about what it does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
#[group(skip)]
pub struct Report {
    #[arg(long, value_enum)]
    pub state: AgentState,
    #[arg(long)]
    #[serde(default)]
    pub name: Option<String>,
    #[arg(long)]
    #[serde(default)]
    pub message: Option<String>,
    #[arg(long)]
    #[serde(default)]
    pub progress: Option<u8>,
    /// The command that brings the conversation back after a restart.
    #[arg(last = true)]
    #[serde(default)]
    pub resume: Option<Vec<String>>,
}

/// What an agent asks, with the answers it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Ask {
    pub question: String,
    /// What it is about, such as the command the agent wants to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub answers: Vec<String>,
}

impl Ask {
    /// Whether the first answer lets the agent go on, and the last one does not.
    pub fn is_yes_or_no(&self) -> bool {
        const YES: [&str; 8] = ["yes", "allow", "approve", "accept", "proceed", "continue", "run", "ok"];
        const NO: [&str; 9] = ["no", "deny", "reject", "cancel", "don't", "do not", "skip", "stop", "exit"];
        let starts = |answer: Option<&String>, words: &[&str]| {
            let answer = answer.map(|answer| answer.to_lowercase()).unwrap_or_default();
            let rest = words.iter().find_map(|word| answer.strip_prefix(word));
            rest.is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
        };
        starts(self.answers.first(), &YES) && starts(self.answers.last(), &NO)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Agent {
    /// The agent's program, such as `castro`, `claude` or `codex`.
    pub name: String,
    pub state: AgentState,
    /// What it works on or asks, in a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Its question, once its screen shows one that can be answered from elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    /// When the state began, in seconds since the epoch.
    pub since: u64,
    /// The command that brings its conversation back after a restart, when the agent told it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Vec<String>>,
}
