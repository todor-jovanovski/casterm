//! What the user reverted of an agent's work, until the agent is told.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Revert {
    /// The conversation whose agent is to know.
    pub conversation: String,
    /// What was reviewed.
    pub review: String,
    /// The file, in its repository.
    pub path: String,
    /// How many of its changes; all of them without a number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<usize>,
}

/// As agents read it: `src/app.ts, 2 changes`.
impl fmt::Display for Revert {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        let Self { path, changes, .. } = self;
        match changes {
            None => write!(to, "{path}, the whole file"),
            Some(1) => write!(to, "{path}, 1 change"),
            Some(changes) => write!(to, "{path}, {changes} changes"),
        }
    }
}
