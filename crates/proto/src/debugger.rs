//! The debugged program, as the daemon tells of it.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DebuggerState {
    /// The run being debugged, while there is one.
    pub run: Option<String>,
    /// Why the program is stopped; `None` while it runs.
    pub stopped: Option<String>,
    pub frames: Vec<Frame>,
    /// The top frame's variables.
    pub variables: Vec<Variable>,
    pub breakpoints: Vec<Breakpoint>,
    /// What the program and the debugger wrote last.
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Asks for its members with `variables`; 0 when it has none.
    pub reference: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Breakpoint {
    pub path: PathBuf,
    pub line: u32,
    pub condition: Option<String>,
    pub log: Option<String>,
    /// Whether the debugger could set it; true while nothing is debugged.
    pub verified: bool,
}
