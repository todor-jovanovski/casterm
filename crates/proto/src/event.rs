//! What goes over the socket, a JSON line each: requests out, and answers and events back.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::debugger::DebuggerState;
use crate::{PaneId, Request, State};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope {
    pub id: u64,
    #[serde(flatten)]
    pub request: Request,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    Result { id: u64, result: Value },
    Error { id: u64, error: String },
    Event { event: Box<Event> },
}

/// What the daemon tells the clients that subscribed.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "data", rename_all = "kebab-case")]
pub enum Event {
    /// The whole state, whenever it changes; it is small, and a client that has it all has nothing to merge.
    State(State),
    Notification {
        pane: Option<PaneId>,
        title: String,
        body: String,
    },
    /// Something for the clipboard, from a program (OSC 52).
    Clipboard {
        text: String,
    },
    /// An editor should show a line, from 1.
    Reveal {
        path: PathBuf,
        line: u32,
    },
    /// A language server's diagnostics for a file, as LSP describes them.
    Diagnostics {
        path: PathBuf,
        diagnostics: Value,
    },
    /// What a language server does, such as indexing; `None` once it is ready. One that is missing comes with the
    /// command that installs it.
    LanguageServer {
        name: String,
        status: Option<String>,
        install: Option<String>,
    },
    Debugger(DebuggerState),
    /// A request only a window can answer, with [`Request::Answer`].
    Ask {
        id: u64,
        request: Request,
    },
}

/// The protocol this program speaks. It follows from the types, so that a window and a daemon of different builds notice
/// when they may not understand each other, without anyone minding a number.
pub fn protocol() -> String {
    let mut hash = DefaultHasher::new();
    for schema in [schema_for!(Request), schema_for!(Event)] {
        schema.to_value().to_string().hash(&mut hash);
    }
    format!("{}-{:016x}", env!("CARGO_PKG_VERSION"), hash.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Pane, PaneContent, Side};

    #[test]
    fn a_request_is_one_json_line_with_a_method_and_its_parameters() {
        let line = r#"{"id":7,"method":"split","params":{"side":"down","command":["htop"]}}"#;
        let envelope: Envelope = serde_json::from_str(line).unwrap();
        let Request::Split { side, open, .. } = envelope.request else { panic!("a split") };
        assert_eq!((side, open.command), (Side::Down, vec!["htop".to_owned()]));
        assert!(serde_json::from_str::<Envelope>(r#"{"id":1,"method":"state"}"#).is_ok());
    }

    #[test]
    fn a_state_event_survives_its_line() {
        let mut state = State::default();
        let pane =
            Pane { id: 7, content: PaneContent::Git, title: "git".into(), cwd: "/".into(), agent: None, exited: None };
        state.panes.insert(7, pane);
        let line = serde_json::to_string(&Reply::Event { event: Box::new(Event::State(state.clone())) }).unwrap();
        let Reply::Event { event } = serde_json::from_str(&line).unwrap() else { panic!("an event") };
        assert!(matches!(*event, Event::State(read) if read == state));
    }
}
