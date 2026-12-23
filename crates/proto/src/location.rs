//! Where the user is in the editor, for the agents beside it.

use std::fmt;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Location {
    pub path: PathBuf,
    /// The cursor's line and column, from 1; nothing in a picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// The word at the cursor, when nothing is selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    /// How many errors the file has.
    #[serde(default)]
    pub errors: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Selection {
    /// Its lines, from 1.
    pub from: u32,
    pub to: u32,
    /// What is selected, when it is within a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// As agents read it: `/src/app.ts:12:5 on "total", 2 errors`.
impl fmt::Display for Location {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        write!(to, "{}", self.path.display())?;
        for place in [self.line, self.column].into_iter().flatten() {
            write!(to, ":{place}")?;
        }
        match (&self.selection, &self.word) {
            (Some(Selection { text: Some(text), .. }), _) => write!(to, ", selected {text:?}")?,
            (Some(Selection { from, to: last, .. }), _) if from == last => write!(to, ", line {from} selected")?,
            (Some(Selection { from, to: last, .. }), _) => write!(to, ", lines {from}-{last} selected")?,
            (None, Some(word)) => write!(to, " on {word:?}")?,
            (None, None) => {}
        }
        match self.errors {
            0 => Ok(()),
            1 => write!(to, ", 1 error"),
            errors => write!(to, ", {errors} errors"),
        }
    }
}
