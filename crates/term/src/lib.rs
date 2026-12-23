//! A terminal without a window: what a program wrote becomes a screen to draw, and what the user does becomes the
//! bytes the program expects.
//!
//! The daemon and the window each run an [`Engine`] for a pane, on the same bytes, so the daemon keeps every screen
//! while no window is open and a window draws without asking. Only this crate knows the engine is Ghostty's.

mod effects;
mod engine;
mod frame;
mod input;
mod links;

pub use effects::{Effect, Status, StatusState};
pub use engine::{Colors, Engine, Result, Size};
pub use frame::{Cursor, CursorShape, Frame, Image, Line, Run, RunStyle, Underline};
pub use input::{Button, KeyPress, MouseAction, MouseInput};
pub use libghostty_vt::color::Rgb;
pub use libghostty_vt::key::{Action as KeyAction, Key, Mods};
pub use links::Link;
