//! The programs under the debugger, as the daemon tells of them.

use std::path::{Path, PathBuf};

use clap::ValueEnum;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::PaneId;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DebuggerState {
    /// The program of each project that debugs one, or debugged one last.
    pub programs: Vec<Program>,
    /// Those of every project, which outlive what is debugged.
    pub breakpoints: Vec<Breakpoint>,
    pub exceptions: Exceptions,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Program {
    /// Where its project starts.
    pub root: PathBuf,
    /// The run configuration or the command it was started by.
    pub name: String,
    /// The pane of the agent that debugs it; `None` where the user does.
    pub agent: Option<PaneId>,
    /// Whether it still runs, stopped or not.
    pub runs: bool,
    pub exit_code: Option<i64>,
    /// Why it is stopped; `None` while it goes on.
    pub stopped: Option<String>,
    pub frames: Vec<Frame>,
    /// The top frame's variables.
    pub variables: Vec<Variable>,
    /// What it and the debugger wrote last.
    pub output: String,
}

// Which exceptions stop a program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Exceptions {
    Thrown,
    // What a program handles is its own business.
    #[default]
    Unhandled,
    None,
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

impl DebuggerState {
    /// The program of the project a folder is in, or of one in that folder.
    pub fn program(&self, folder: &Path) -> Option<&Program> {
        self.programs.iter().find(|program| program.is_in(folder))
    }
}

impl Program {
    pub fn is_in(&self, folder: &Path) -> bool {
        folder.starts_with(&self.root) || self.root.starts_with(folder)
    }

    /// Where it is stopped: the nearest place in the stack whose file is here, as those that libraries were made from are
    /// not.
    pub fn place(&self) -> Option<(&Path, u32)> {
        let here = |frame: &Frame| frame.path.as_ref().is_some_and(|path| path.is_file());
        self.frames.iter().find(|frame| here(frame)).and_then(|frame| Some((frame.path.as_deref()?, frame.line)))
    }
}
