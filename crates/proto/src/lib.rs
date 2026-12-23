//! What Casterm's window, daemon, command line and agents say to each other.
//!
//! The daemon owns the [`State`]: sessions hold tabs, tabs hold a [`Layout`] of panes. Everything that changes it goes
//! through one [`Request`] enum, which is at once the socket API, the command line and the MCP tools, so a capability
//! is written once and every kind of caller has it.

pub mod agent;
pub mod client;
pub mod layout;
pub mod paths;
pub mod request;
pub mod state;
pub mod stream;

pub use agent::{Agent, AgentState};
pub use layout::{Axis, Layout, Side};
pub use request::{Event, Reply, Request};
pub use state::{Pane, PaneContent, PaneId, Session, SessionId, State, Tab, TabId};
