//! What an IDE knows about code: language servers, debug adapters and how a project runs.
//!
//! The daemon holds these rather than the window, so the user's editor and every agent ask the same servers, see the
//! same unsaved text and share the program that is debugged.

mod debugger;
mod languages;
mod launch;
pub mod runs;
pub mod text;
mod tools;
mod wire;

pub use debugger::{Debugger, Start, Step};
pub use languages::{Language, Languages, ServerRule, path_of, uri};
pub use launch::Launch;
