//! Casterm's boards, notes and canvases.
//!
//! They are plain files in formats other tools know (Obsidian's Kanban boards, Markdown, Excalidraw), so agents edit
//! them with what they have, and a file that changes shows at once wherever it is open.

pub mod board;
pub mod canvas;
mod folder;
pub mod notes;

pub use folder::Folder;
