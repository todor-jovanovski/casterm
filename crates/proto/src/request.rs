//! Everything Casterm can be asked to do, and what it tells its windows.
//!
//! A variant's doc comment is its help on the command line and its description as an MCP tool, and its fields are the
//! flags, the JSON parameters and the tool's schema, so a new capability is added here and handled in the daemon.

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentState, PaneContent, PaneId, SessionId, Side, State, TabId};

/// What a new pane shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct Open {
    /// What the pane shows; told from the target when not given.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// The file, folder or address it shows.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The folder a terminal starts in and relative paths start from.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The command a terminal runs instead of the shell.
    #[arg(last = true)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Leaves the focus where it is.
    #[arg(long)]
    #[serde(default)]
    pub background: bool,
    /// Makes the terminal a run of this name, which keeps its pane when it ends. A new tab's run opens among the other
    /// runs instead.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Variables a terminal's program gets besides the user's.
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Terminal,
    Editor,
    Files,
    Git,
    Browser,
    Board,
    Notes,
    Canvas,
    Debug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Until {
    /// The pane's program ends.
    Exit,
    /// The pane's agent waits for the user, whether it is done, failed or asks something.
    Agent,
    /// The pane has written nothing for a second.
    Quiet,
    /// The pane shows some text.
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Continue,
    Pause,
    Over,
    Into,
    Out,
    Stop,
}

/// A place in a file, by the name on a line, as agents know it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct Symbol {
    pub path: PathBuf,
    /// The line it is on, from 1.
    pub line: u32,
    /// The name as the line writes it.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Subcommand)]
#[serde(tag = "method", content = "params", rename_all = "kebab-case")]
pub enum Request {
    /// Every session, tab and pane, with what each agent is doing.
    State,

    /// Opens a folder as a session, or goes to the session that has it.
    OpenSession {
        path: PathBuf,
        #[arg(long)]
        #[serde(default)]
        name: Option<String>,
        /// Runs this in a tab of the session, in place of the shell a new one opens with.
        #[arg(last = true)]
        #[serde(default)]
        command: Vec<String>,
    },
    CloseSession {
        session: SessionId,
    },
    RenameSession {
        session: SessionId,
        name: String,
    },
    /// Moves a session to another place in the list.
    MoveSession {
        session: SessionId,
        index: usize,
    },

    /// Opens a tab.
    NewTab {
        #[arg(long)]
        #[serde(default)]
        session: Option<SessionId>,
        /// The tab's name; its pane names it otherwise.
        #[arg(long)]
        #[serde(default)]
        name: Option<String>,
        /// The pane whose session gets the tab, when no session is given.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        #[command(flatten)]
        #[serde(flatten)]
        open: Open,
    },
    CloseTab {
        tab: TabId,
    },
    /// Names a tab; without a name, its pane names it again.
    RenameTab {
        tab: TabId,
        name: Option<String>,
    },
    /// Moves a tab to another place, also in another session.
    MoveTab {
        tab: TabId,
        index: usize,
        #[arg(long)]
        #[serde(default)]
        session: Option<SessionId>,
    },

    /// Splits a pane and opens another beside it.
    Split {
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        #[arg(long, value_enum, default_value = "right")]
        #[serde(default)]
        side: Side,
        #[command(flatten)]
        #[serde(flatten)]
        open: Open,
    },
    /// Moves a pane beside another one.
    MovePane {
        pane: PaneId,
        target: PaneId,
        #[arg(long, value_enum, default_value = "right")]
        #[serde(default)]
        side: Side,
    },
    /// Moves a pane to a tab of its own.
    PaneToTab {
        pane: PaneId,
    },
    SwapPanes {
        a: PaneId,
        b: PaneId,
    },
    /// Closes a pane, ending its program.
    Close {
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Starts a terminal's program again.
    Restart {
        #[arg(long, env = "CASTERM_PANE")]
        pane: PaneId,
    },
    /// Clears a terminal and its scrollback.
    Clear {
        #[arg(long, env = "CASTERM_PANE")]
        pane: PaneId,
    },
    /// Goes to a pane, wherever it is.
    Focus {
        pane: PaneId,
    },
    /// Lets a pane fill its tab, or gives it its size back.
    Zoom {
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Moves the divider after a child of the split at a path in a tab's layout.
    #[command(skip)]
    Resize {
        tab: TabId,
        path: Vec<usize>,
        index: usize,
        share: f32,
    },
    /// Gives every pane of a tab the same space.
    Balance {
        tab: TabId,
    },

    /// Opens a file, folder or address in the pane that suits it, in the pane that already has it if one does.
    Open {
        target: String,
        #[arg(long)]
        #[serde(default)]
        line: Option<u32>,
        /// Opens beside this pane; in a new tab without one.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },

    /// Types into a pane's program.
    Send {
        pane: PaneId,
        text: String,
        /// Presses Enter after the text.
        #[arg(long)]
        #[serde(default)]
        enter: bool,
    },
    /// What a terminal shows, or its last lines with its scrollback.
    Read {
        pane: PaneId,
        #[arg(long)]
        #[serde(default)]
        lines: Option<usize>,
        /// Keeps colours, as escape codes.
        #[arg(long)]
        #[serde(default)]
        ansi: bool,
    },
    /// Waits for something to happen in a pane.
    Wait {
        pane: PaneId,
        #[arg(long, value_enum)]
        until: Until,
        #[arg(long)]
        #[serde(default)]
        text: Option<String>,
        /// Seconds to wait at most.
        #[arg(long, default_value_t = 600)]
        #[serde(default = "default_wait")]
        timeout: u64,
    },
    /// Tells Casterm what the agent in a pane is doing, for agents that do not report it with OSC 7501.
    Report {
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        #[arg(long, value_enum)]
        state: AgentState,
        #[arg(long)]
        #[serde(default)]
        name: Option<String>,
        #[arg(long)]
        #[serde(default)]
        message: Option<String>,
        #[arg(long)]
        #[serde(default)]
        progress: Option<u8>,
        /// The command that brings the conversation back after a restart.
        #[arg(last = true)]
        #[serde(default)]
        resume: Option<Vec<String>>,
    },
    /// Shows a notification, and goes to the pane when it is clicked.
    Notify {
        title: String,
        #[arg(long, default_value = "")]
        #[serde(default)]
        body: String,
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Starts an agent in a tab of its own, in a new git worktree if asked.
    NewAgent {
        /// The agent's command, such as `castro` or `claude`; the configured default without one.
        #[arg(long)]
        #[serde(default)]
        agent: Option<String>,
        /// Its first message.
        #[arg(long)]
        #[serde(default)]
        prompt: Option<String>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
        /// The branch to make a worktree for, which opens as a session of its own.
        #[arg(long)]
        #[serde(default)]
        worktree: Option<String>,
        #[arg(long)]
        #[serde(default)]
        background: bool,
    },

    /// Where a symbol is defined.
    Definition {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
    },
    /// Everywhere a symbol is used.
    Usages {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
    },
    /// A symbol's type and documentation.
    Hover {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
    },
    /// The errors and warnings language servers report for files.
    Diagnostics {
        paths: Vec<PathBuf>,
    },
    /// Raw LSP, for the editor.
    #[command(skip)]
    Lsp {
        path: PathBuf,
        lsp: String,
        params: Value,
    },
    /// The text an editor holds for a file, saved or not; `None` as it closes.
    #[command(skip)]
    LspText {
        path: PathBuf,
        text: Option<String>,
        saved: bool,
    },

    /// A file's text as its project formats it, or nothing when it is formatted already.
    #[command(skip)]
    Format {
        path: PathBuf,
    },

    /// The project's run configurations, and which are running.
    Runs {
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Starts a run configuration, or restarts it when it runs.
    Run {
        name: String,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
        /// Starts it under the debugger.
        #[arg(long)]
        #[serde(default)]
        debug: bool,
    },
    StopRun {
        name: String,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },

    /// Sets a breakpoint, or removes it when it is there and nothing about it changes.
    Breakpoint {
        path: PathBuf,
        line: u32,
        /// Stops only where this holds.
        #[arg(long)]
        #[serde(default)]
        condition: Option<String>,
        /// Prints this instead of stopping, with expressions in braces.
        #[arg(long)]
        #[serde(default)]
        log: Option<String>,
    },
    /// Continues, pauses, steps or stops the debugged program.
    Debug {
        #[arg(value_enum)]
        step: Step,
    },
    /// The debugged program: whether it is stopped, its stack, its variables and its output.
    DebugState,
    /// The value of an expression where the program is stopped.
    Evaluate {
        expression: String,
        /// Which frame of the stack, from 0 for the top.
        #[arg(long, default_value_t = 0)]
        #[serde(default)]
        frame: usize,
    },
    /// A structured value's members, by the reference the debugger gave it.
    #[command(skip)]
    Variables {
        reference: i64,
    },

    /// A board's columns and cards.
    Board {
        #[arg(long)]
        #[serde(default)]
        path: Option<PathBuf>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Adds a card to a board.
    AddCard {
        text: String,
        /// The first column without one.
        #[arg(long)]
        #[serde(default)]
        column: Option<String>,
        #[arg(long)]
        #[serde(default)]
        path: Option<PathBuf>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Moves a card, named by its text or its start, to a column.
    MoveCard {
        card: String,
        column: String,
        #[arg(long)]
        #[serde(default)]
        path: Option<PathBuf>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Adds text to the end of a note, which it makes if there is none.
    Note {
        /// The note's name, or its path in the notes folder.
        name: String,
        text: String,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// The elements on a canvas, as Excalidraw describes them.
    Canvas {
        #[arg(long)]
        #[serde(default)]
        path: Option<PathBuf>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Draws on a canvas, which the user sees at once: adds elements, or replaces those with the same id.
    ///
    /// Elements are Excalidraw's, as a JSON array. Give `type` (rectangle, ellipse, diamond, arrow, line, freedraw,
    /// text), `x`, `y` and `width`, `height` or `points`; add `label` to put text in a shape and `start` and `end`
    /// with an `id` to tie an arrow to shapes. Everything else has a default.
    Draw {
        /// The elements, as JSON.
        #[arg(value_parser = json_argument)]
        elements: Value,
        /// The ids of elements to erase first, or `*` for all of them.
        #[arg(long)]
        #[serde(default)]
        erase: Vec<String>,
        #[arg(long)]
        #[serde(default)]
        path: Option<PathBuf>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Saves a canvas as an image and answers with its path.
    CanvasImage {
        #[arg(long)]
        #[serde(default)]
        path: Option<PathBuf>,
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },

    /// The page in a browser pane: its address, title, text, and its controls with references for `browser-act`.
    BrowserRead {
        #[arg(long)]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Clicks a control of the page or types into it, by the reference `browser-read` gave it.
    BrowserAct {
        reference: u32,
        /// Types this instead of clicking.
        #[arg(long)]
        #[serde(default)]
        text: Option<String>,
        /// Presses Enter after typing.
        #[arg(long)]
        #[serde(default)]
        submit: bool,
        #[arg(long)]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Runs JavaScript in the page and answers with its value.
    BrowserEval {
        script: String,
        #[arg(long)]
        #[serde(default)]
        pane: Option<PaneId>,
    },

    /// Lets phones and browsers on your network reach Casterm, and answers with the address to open.
    RemoteOn {
        /// The address to listen on; every network's without one.
        #[arg(long)]
        #[serde(default)]
        bind: Option<String>,
    },
    RemoteOff,
    /// Whether Casterm can be reached from other devices, and how.
    Remote,

    /// Replaces the daemon with the installed version, keeping every program running.
    Upgrade,
    /// Ends the daemon and every program in it.
    Shutdown,

    /// What a pane shows now, from the window that draws it, such as another file or page.
    #[command(skip)]
    Shows {
        pane: PaneId,
        content: PaneContent,
        title: String,
    },
    /// The window's colors, which programs ask their terminal for: foreground, background, cursor and the 16 ANSI ones.
    #[command(skip)]
    Colors {
        colors: Vec<[u8; 3]>,
        dark: bool,
    },
    /// Keeps the connection open for events.
    #[command(skip)]
    Subscribe {
        /// Whether the client is a window, which draws and drives browser panes.
        window: bool,
    },
    /// Turns the connection into a terminal's stream (see [`crate::stream`]).
    #[command(skip)]
    Attach {
        pane: PaneId,
        format: SnapshotFormat,
    },
    /// A window's answer to [`Event::Ask`].
    #[command(skip)]
    Answer {
        id: u64,
        result: Result<Value, String>,
    },
}

fn default_wait() -> u64 {
    600
}

fn json_argument(argument: &str) -> Result<Value, String> {
    serde_json::from_str(argument).map_err(|error| error.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SnapshotFormat {
    /// The terminal engine's own, which keeps everything.
    Native,
    /// Escape codes, which any terminal can draw.
    Vt,
}

impl Request {
    /// The requests agents get as MCP tools: what they cannot do better with a file or a shell command.
    pub const TOOLS: &'static [&'static str] = &[
        "state",
        "new-tab",
        "split",
        "close",
        "focus",
        "open",
        "send",
        "read",
        "wait",
        "notify",
        "new-agent",
        "definition",
        "usages",
        "hover",
        "diagnostics",
        "runs",
        "run",
        "stop-run",
        "breakpoint",
        "debug",
        "debug-state",
        "evaluate",
        "board",
        "add-card",
        "move-card",
        "note",
        "canvas",
        "draw",
        "canvas-image",
        "browser-read",
        "browser-act",
        "browser-eval",
    ];
}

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
#[derive(Clone, Debug, Serialize, Deserialize)]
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
    /// What a language server does, such as indexing; `None` once it is ready. One that is missing comes with the command
    /// that installs it.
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let pane = crate::Pane {
            id: 7,
            content: crate::PaneContent::shell(),
            title: "sh".into(),
            cwd: "/".into(),
            agent: None,
            exited: None,
        };
        state.panes.insert(7, pane);
        let line = serde_json::to_string(&Reply::Event { event: Box::new(Event::State(state.clone())) }).unwrap();
        let Reply::Event { event } = serde_json::from_str(&line).unwrap() else { panic!("an event") };
        assert!(matches!(*event, Event::State(read) if read == state));
    }

    #[test]
    fn every_tool_is_a_request() {
        let schema = serde_json::to_string(&schemars::schema_for!(Request)).unwrap();
        for tool in Request::TOOLS {
            assert!(schema.contains(&format!("\"const\":\"{tool}\"")), "{tool} is no request");
        }
    }
}
