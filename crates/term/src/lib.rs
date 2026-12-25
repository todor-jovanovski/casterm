//! A terminal without a window: what a program wrote becomes a screen to draw, and what the user does becomes the
//! bytes the program expects.
//!
//! The daemon and the window each run an [`Engine`] for a pane, on the same bytes, so the daemon keeps every screen
//! while no window is open and a window draws without asking. Only this crate knows the engine is Ghostty's.

mod effects;
mod engine;
mod frame;
mod input;
pub mod keys;
mod links;

pub use effects::Effect;
pub use engine::{Engine, Result};
pub use frame::{Area, Cursor, CursorShape, Frame, Image, Line, Run, RunStyle, Underline};
pub use input::{KeyPress, MouseInput, shell_words};
pub use libghostty_vt::color::Rgb;
pub use libghostty_vt::key::{Action as KeyAction, Key, Mods};
pub use libghostty_vt::mouse::{Action as MouseAction, Button};
pub use links::Link;
