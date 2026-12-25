//! Everything Casterm can be asked to do.
//!
//! A variant's doc comment is its help on the command line and its description as an MCP tool, and its fields are the
//! flags, the JSON parameters and the tool's schema, so a new capability is added here and handled in the daemon's
//! `requests.rs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::Report;
use crate::debugger::Exceptions;
use crate::terminal::Colors;
use crate::{Location, PaneContent, PaneId, SessionId, Side, TabId};

/// What a new pane shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct Open {
    /// What the pane shows; told from the target when not given.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// The file or address it shows.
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
    #[schemars(skip)]
    pub background: bool,
    /// Makes the terminal a run of this name, which keeps its pane when it ends. A new tab's run opens among the other
    /// runs instead.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub run: Option<String>,
    /// Variables a terminal's program gets besides the user's.
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(skip)]
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Terminal,
    Editor,
    Git,
    Browser,
    Board,
    Notes,
    Canvas,
    Debug,
    // Requests of their own open these two.
    #[value(hide = true)]
    #[schemars(skip)]
    Review,
    #[value(hide = true)]
    #[schemars(skip)]
    Proposal,
}

impl Kind {
    /// Its name, as requests have it.
    pub fn name(self) -> String {
        self.to_possible_value().map(|value| value.get_name().to_owned()).unwrap_or_default()
    }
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
    /// The pane's last lines have some text.
    Text,
}

/// What is done with a debugged program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Subcommand)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum Debugging {
    /// Starts a run configuration by its name, or a command, such as a test, in place of what the project debugs now.
    Start {
        #[serde(default)]
        name: Option<String>,
        /// Such as `npx vitest run cart` or `cargo test parses`.
        #[arg(last = true)]
        #[serde(default)]
        command: Vec<String>,
    },
    /// Sets a breakpoint, in place of the one the line has.
    Break {
        path: PathBuf,
        line: u32,
        /// Stops only where this holds.
        #[arg(long)]
        #[serde(default)]
        condition: Option<String>,
        /// Writes this instead of stopping, with expressions in braces.
        #[arg(long)]
        #[serde(default)]
        log: Option<String>,
    },
    /// Removes a breakpoint.
    Clear { path: PathBuf, line: u32 },
    /// Stops where exceptions are `thrown`, where they are `unhandled`, as it does without this, or at `none`.
    Exceptions {
        #[arg(value_enum)]
        stop: Exceptions,
    },
    /// Where it is stopped, with its variables, and what it wrote since you last asked.
    Look {
        /// The variables of another place in the stack, by its number there; the project's own nearest one without it.
        #[arg(long)]
        #[serde(default)]
        frame: Option<usize>,
    },
    /// The value of an expression where it is stopped.
    Eval {
        expression: String,
        /// Which place in the stack; the project's own nearest one without it.
        #[arg(long)]
        #[serde(default)]
        frame: Option<usize>,
    },
    /// Goes on until the next stop.
    Continue,
    /// Goes on to the next line.
    Over,
    /// Goes on into what the line calls.
    Into,
    /// Goes on to where this was called.
    Out,
    /// Stops it wherever it is.
    Pause,
    /// Waits until it stops or ends.
    Wait {
        /// Seconds to wait at most.
        #[arg(long, default_value_t = default_wait())]
        #[serde(default = "default_wait")]
        timeout: u64,
    },
    /// Ends it.
    Stop,
}

/// A place in a file, by the name on a line, as agents know it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct Symbol {
    pub path: PathBuf,
    /// Its line, from 1.
    pub line: u32,
    /// As the line writes it.
    pub name: String,
    /// Which one it is where the line has the name more than once, from 1.
    #[arg(long)]
    #[serde(default)]
    // They are hardly ever two symbols, so agents' tools do without.
    #[schemars(skip)]
    pub occurrence: Option<u32>,
}

/// What is done with a page. What is on it is named by references such as `e5`, which `look` gives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Subcommand)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum Browse {
    /// Goes to an address, in a pane that opens beside you if there is none, and answers with the page.
    Open {
        address: String,
    },
    /// The page as a tree of what is on it, with references such as e5 for what can be used.
    Look {
        /// Only what this element holds.
        #[arg(long)]
        #[serde(default)]
        r#ref: Option<String>,
        /// Only what has these words, with what is around it.
        #[arg(long)]
        #[serde(default)]
        find: Option<String>,
        /// Waits until the page says this.
        #[arg(long)]
        #[serde(default)]
        until: Option<String>,
    },
    /// Clicks an element.
    Click {
        r#ref: String,
        #[arg(long)]
        #[serde(default)]
        double: bool,
        /// Opens its context menu.
        #[arg(long)]
        #[serde(default)]
        right: bool,
    },
    /// Holds the pointer over an element.
    Hover {
        r#ref: String,
    },
    /// Puts text in a field, in place of what is in it.
    Type {
        r#ref: String,
        text: String,
        /// Presses Enter after it.
        #[arg(long)]
        #[serde(default)]
        submit: bool,
    },
    /// Presses a key, such as Enter, Escape, ArrowDown or Meta+K, in an element or where the page has its focus.
    Press {
        key: String,
        #[arg(long)]
        #[serde(default)]
        r#ref: Option<String>,
    },
    /// Chooses options of a list, by their words.
    Select {
        r#ref: String,
        #[arg(required = true)]
        options: Vec<String>,
    },
    /// Ticks a checkbox, or unticks it.
    Check {
        r#ref: String,
        #[arg(long)]
        #[serde(default)]
        off: bool,
    },
    /// Scrolls to an element, or the page up, down, or to its top or bottom.
    Scroll {
        to: String,
    },
    /// Drags an element onto another.
    Drag {
        r#ref: String,
        to: String,
    },
    /// Gives files to the field or the button that asks for them.
    Upload {
        r#ref: String,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    Back,
    Forward,
    Reload,
    /// Gives the page a view of another size, such as 390x844, whatever its pane has, until it is `pane` again.
    Resize {
        size: String,
    },
    /// A picture of the page as it is in view, or of an element.
    Screenshot {
        #[arg(long)]
        #[serde(default)]
        r#ref: Option<String>,
    },
    /// What the page wrote to its console, and which of its requests failed, since you last asked.
    Logs,
    /// The value of JavaScript in the page: an expression, or statements with a `return`, which may `await`.
    Eval {
        script: String,
    },
}

/// How long a question about code may take.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct Patience {
    /// Seconds to wait for a language server that is still loading the project. The answer then says what it is doing.
    #[arg(long, default_value_t = default_patience())]
    #[serde(default = "default_patience")]
    // An agent can only ask again, so its tools do without.
    #[schemars(skip)]
    pub wait: u64,
}

impl Patience {
    pub fn time(self) -> Duration {
        Duration::from_secs(self.wait)
    }
}

/// Which board or canvas: a file, or the one of the project a folder is in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct Paper {
    /// Its file; the project's own without one.
    #[arg(long)]
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// A folder of the project; yours without one.
    #[arg(long)]
    #[serde(default)]
    #[schemars(skip)]
    pub cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct NewAgent {
    /// The agent's command, such as `castro` or `claude`; the configured default without one.
    #[arg(long)]
    #[serde(default)]
    pub agent: Option<String>,
    /// Its first message.
    #[arg(long)]
    #[serde(default)]
    pub prompt: Option<String>,
    /// The folder it works in.
    #[arg(long)]
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// The branch to make a worktree for, which opens as a session of its own.
    #[arg(long)]
    #[serde(default)]
    pub worktree: Option<String>,
    /// Leaves the focus where it is.
    #[arg(long)]
    #[serde(default)]
    #[schemars(skip)]
    pub background: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema, Args)]
pub struct NewReview {
    /// The commit it starts from; for a branch, where yours left it.
    pub base: String,
    /// The commit it ends at; the files as they are now without one.
    #[arg(long)]
    #[serde(default)]
    pub to: Option<String>,
    /// What it is of, such as `the login form`.
    #[arg(long)]
    #[serde(default)]
    pub title: Option<String>,
    /// A name for your conversation, to ask what was reverted from another pane too.
    #[arg(long)]
    #[serde(default)]
    #[schemars(skip)]
    pub conversation: Option<String>,
    /// A folder of the project; yours without one.
    #[arg(long)]
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Opens beside this pane.
    #[arg(long, env = "CASTERM_PANE")]
    #[serde(default)]
    pub pane: Option<PaneId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Subcommand)]
#[serde(tag = "method", content = "params", rename_all = "kebab-case")]
pub enum Request {
    /// Every session, tab and pane, with what each agent is doing.
    State,
    /// What is open in your session, with the ids of its panes, and which other sessions there are.
    Panes {
        /// Shows the panes of the others too.
        #[arg(long)]
        #[serde(default)]
        all: bool,
        /// A pane of the session; yours without one.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },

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
    /// Closes a session, ending the programs in it.
    CloseSession { session: SessionId },
    /// Names a session.
    RenameSession { session: SessionId, name: String },
    /// Moves a session to another place in the list.
    MoveSession { session: SessionId, index: usize },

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
    /// Closes a tab, ending the programs in it.
    CloseTab { tab: TabId },
    /// Names a tab; without a name, its pane names it again.
    RenameTab { tab: TabId, name: Option<String> },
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
        /// Your own pane without one.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        #[arg(long, value_enum, default_value = "right")]
        #[serde(default)]
        side: Side,
        /// Opens it beside everything in the tab, rather than beside the pane alone.
        #[arg(long)]
        #[serde(default)]
        #[schemars(skip)]
        whole: bool,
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
    PaneToTab { pane: PaneId },
    /// Lets two panes trade places.
    SwapPanes { a: PaneId, b: PaneId },
    /// What runs in each of some panes and would end with it: its program's name, or nothing for one at rest.
    #[command(skip)]
    Running { panes: Vec<PaneId> },
    /// Closes a pane, ending its program.
    Close {
        /// Your own pane without one.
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
    Focus { pane: PaneId },
    /// Lets a pane fill its tab, or gives it its size back.
    Zoom {
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Moves the divider after a child of the split at a path in a tab's layout.
    #[command(skip)]
    Resize { tab: TabId, path: Vec<usize>, index: usize, share: f32 },
    /// Gives every pane of a tab the same space.
    Balance { tab: TabId },

    /// Opens a file or address in the pane that suits it, in the pane that already has it if one does. A folder of the
    /// project shows among its files, beside the panes.
    Open {
        target: String,
        #[arg(long)]
        #[serde(default)]
        line: Option<u32>,
        /// Opens beside this pane; in a new tab without one.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        /// The folder a relative path starts from.
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
        /// Leaves the focus where it is.
        #[arg(long)]
        #[serde(default)]
        #[schemars(skip)]
        background: bool,
    },

    /// Where the user is in the editor beside you: the file, the line, what is selected and the file's errors.
    Location {
        /// A pane of the session; yours without one.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Shows the user what changed since a commit, beside you, where they can revert any of it.
    Review(NewReview),
    /// What the user reverted in your reviews since you last asked. Do not redo it unless they ask for it.
    Reverted {
        /// The name the reviews gave your conversation.
        #[arg(long)]
        #[serde(default)]
        #[schemars(skip)]
        conversation: Option<String>,
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },
    /// Shows the user an edit before it is made, and answers once they accept, reject or close it.
    Propose {
        /// The file the edit is to, which may not be there yet.
        path: PathBuf,
        /// A file with the text it would have. The user may change that text before they accept it.
        text: PathBuf,
        /// Opens beside this pane.
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
    },

    /// Types into a pane's program, and answers with what it shows then.
    Send {
        pane: PaneId,
        text: String,
        /// Presses Enter after the text.
        #[arg(long)]
        #[serde(default)]
        enter: bool,
    },
    /// Presses keys in a pane's program, one after the other, and answers with what it shows then.
    Press {
        pane: PaneId,
        /// Such as Enter, Escape, Down, Ctrl+C or y.
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// What a terminal shows, or its last lines with its scrollback.
    Read {
        pane: PaneId,
        /// How many of its last lines; what it shows now without it.
        #[arg(long)]
        #[serde(default)]
        lines: Option<usize>,
        /// Keeps colours, as escape codes.
        #[arg(long)]
        #[serde(default)]
        ansi: bool,
    },
    /// Waits for something to happen in a pane, and answers with what it shows then.
    Wait {
        pane: PaneId,
        #[arg(long, value_enum)]
        until: Until,
        /// The text to wait for.
        #[arg(long)]
        #[serde(default)]
        text: Option<String>,
        /// Seconds to wait at most.
        #[arg(long, default_value_t = default_wait())]
        #[serde(default = "default_wait")]
        timeout: u64,
    },
    /// Tells Casterm what the agent in a pane is doing, for agents that do not report it with OSC 7501.
    Report {
        #[arg(long, env = "CASTERM_PANE")]
        #[serde(default)]
        pane: Option<PaneId>,
        #[command(flatten)]
        #[serde(flatten)]
        report: Report,
    },
    /// Gives the agent in a pane one of the answers it offers, by its place from 1.
    Reply { pane: PaneId, answer: usize },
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
    NewAgent(NewAgent),

    /// Where a symbol is defined.
    Definition {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
        #[command(flatten)]
        #[serde(flatten)]
        patience: Patience,
    },
    /// Everywhere a symbol is used.
    Usages {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
        #[command(flatten)]
        #[serde(flatten)]
        patience: Patience,
    },
    /// A symbol's type and documentation.
    Hover {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
        #[command(flatten)]
        #[serde(flatten)]
        patience: Patience,
    },
    /// Renames a symbol wherever it is used, in every file.
    Rename {
        #[command(flatten)]
        #[serde(flatten)]
        symbol: Symbol,
        /// Its new name.
        to: String,
        #[command(flatten)]
        #[serde(flatten)]
        patience: Patience,
    },
    /// The errors and warnings language servers report for files.
    Diagnostics {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[command(flatten)]
        #[serde(flatten)]
        patience: Patience,
    },
    /// Raw LSP, for the editor.
    #[command(skip)]
    Lsp { path: PathBuf, lsp: String, params: Value },
    /// The text an editor holds for a file, saved or not; `None` as it closes.
    #[command(skip)]
    LspText { path: PathBuf, text: Option<String>, saved: bool },

    /// A file's text as its project formats it, or nothing when it is formatted already.
    #[command(skip)]
    Format { path: PathBuf },

    /// The project's run configurations, and which are running.
    Runs {
        /// A folder of the project; yours without one.
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Starts a run configuration, or restarts it when it runs, and answers with what it wrote as it started.
    Run {
        name: String,
        /// A folder of the project; yours without one.
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Ends a run configuration that runs.
    StopRun {
        name: String,
        /// A folder of the project; yours without one.
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },

    /// Debugs a program of the project, one at a time, which the user sees too. What lets it go on answers at its next
    /// stop.
    Debug {
        /// A folder of the project; yours without one.
        #[arg(long, global = true)]
        #[serde(default)]
        cwd: Option<PathBuf>,
        /// The agent's pane, beside which the user sees the program; none where the user debugs.
        #[arg(skip)]
        #[serde(default)]
        #[schemars(skip)]
        pane: Option<PaneId>,
        #[command(subcommand)]
        #[serde(flatten)]
        action: Debugging,
    },
    /// A structured value's members, by the reference the debugger gave it.
    #[command(skip)]
    Variables { cwd: Option<PathBuf>, reference: i64 },

    /// A board's columns and cards.
    Board {
        #[command(flatten)]
        #[serde(flatten)]
        paper: Paper,
    },
    /// Adds a card to a board.
    AddCard {
        text: String,
        /// The first column without one.
        #[arg(long)]
        #[serde(default)]
        column: Option<String>,
        #[command(flatten)]
        #[serde(flatten)]
        paper: Paper,
    },
    /// Moves a card, named by its text or its start, to a column.
    MoveCard {
        card: String,
        column: String,
        #[command(flatten)]
        #[serde(flatten)]
        paper: Paper,
    },
    /// Adds text to the end of a note, which it makes if there is none.
    Note {
        /// The note's name, or its path in the notes folder.
        name: String,
        text: String,
        /// A folder of the project; yours without one.
        #[arg(long)]
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// What is on a canvas, a line for each element with its id.
    Canvas {
        #[command(flatten)]
        #[serde(flatten)]
        paper: Paper,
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
        #[command(flatten)]
        #[serde(flatten)]
        paper: Paper,
    },
    /// Saves a canvas as an image and answers with its path.
    CanvasImage {
        #[command(flatten)]
        #[serde(flatten)]
        paper: Paper,
    },

    /// Uses the page in your session's browser pane, which the user sees too. Whatever changes it answers with what did.
    Browser {
        /// The browser pane, or any pane of its session; yours without one.
        #[arg(long, env = "CASTERM_PANE", global = true)]
        #[serde(default)]
        pane: Option<PaneId>,
        /// What to answer when the page asks something in a dialog: `no`, or the words it wants. Yes without it.
        #[arg(long, global = true)]
        #[serde(default)]
        dialog: Option<String>,
        #[command(subcommand)]
        #[serde(flatten)]
        action: Browse,
    },

    /// Lets phones and browsers on your network reach Casterm, and answers with the address to open.
    RemoteOn {
        /// The address to listen on; without one, Tailscale's, or else the local network's.
        #[arg(long)]
        #[serde(default)]
        bind: Option<String>,
    },
    /// Closes Casterm to other devices again.
    RemoteOff,
    /// Whether Casterm can be reached from other devices, and how.
    Remote,

    /// Makes this version the running daemon, keeping every program running.
    Upgrade {
        /// The program to become; the daemon's own as it is installed now, without one.
        #[arg(skip = std::env::current_exe().ok())]
        #[serde(default)]
        program: Option<PathBuf>,
    },
    /// The protocol the daemon speaks (see [`crate::event::protocol`]).
    #[command(skip)]
    Protocol,
    /// Ends the daemon and every program in it.
    Shutdown,

    /// What a pane shows now, from the window that draws it, such as another file or page.
    #[command(skip)]
    Shows { pane: PaneId, content: PaneContent, title: String },
    /// Where the user is in an editor pane, from the window that draws it.
    #[command(skip)]
    Editing { pane: PaneId, location: Location },
    /// The user reverted some of a file's changes in a review pane, or all of them without a number, or undid that.
    #[command(skip)]
    Reverts { pane: PaneId, path: String, changes: Option<usize>, undone: bool },
    /// The user's word on the edit in a pane: whether they accept it, and otherwise what they say instead.
    #[command(skip)]
    Decide { pane: PaneId, accepted: bool, reason: String },
    /// The window's colors, which programs ask their terminal for.
    #[command(skip)]
    Colors(Colors),
    /// Keeps the connection open for events.
    #[command(skip)]
    Subscribe {
        /// Whether the client is a window, which draws and drives browser panes.
        window: bool,
        /// An agent's pane, for a client that is to hear nothing but where the user is in the editor beside it.
        #[serde(default)]
        pane: Option<PaneId>,
        /// The protocol a window speaks. One of another version is asked nothing, as it could not answer.
        #[serde(default)]
        protocol: Option<String>,
    },
    /// Turns the connection into a terminal's stream (see [`crate::stream`]).
    #[command(skip)]
    Attach { pane: PaneId, format: SnapshotFormat },
    /// A window's answer to [`Event::Ask`](crate::Event::Ask).
    #[command(skip)]
    Answer { id: u64, result: Result<Value, String> },
}

fn default_wait() -> u64 {
    600
}

fn default_patience() -> u64 {
    60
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
    /// Opens a file or folder beside a pane, or in a tab of its own without one.
    pub fn open(path: &Path, line: Option<u32>, beside: Option<PaneId>) -> Self {
        Self::Open { target: path.to_string_lossy().into_owned(), line, pane: beside, cwd: None, background: false }
    }

    /// The same, but leaving the user where they are, for whoever opens something that they have not asked for.
    pub fn in_background(mut self) -> Self {
        if let Self::Open { background, .. }
        | Self::NewTab { open: Open { background, .. }, .. }
        | Self::Split { open: Open { background, .. }, .. }
        | Self::NewAgent(NewAgent { background, .. }) = &mut self
        {
            *background = true;
        }
        self
    }

    pub fn open_session(path: PathBuf) -> Self {
        Self::OpenSession { path, name: None, command: Vec::new() }
    }

    /// Opens a tab in the session of a pane, or in the one the user is in without it.
    pub fn new_tab(beside: Option<PaneId>, open: Open) -> Self {
        Self::NewTab { session: None, name: None, pane: beside, open }
    }

    /// Those of [`Request::TOOLS`] that only look at something, for which agents need not ask the user.
    pub const LOOKS: &'static [&'static str] = &[
        "panes",
        "location",
        "read",
        "wait",
        "definition",
        "usages",
        "hover",
        "diagnostics",
        "runs",
        "board",
        "canvas",
        "canvas-image",
    ];

    /// The requests agents get as MCP tools: what they cannot do better with a file or a shell command.
    pub const TOOLS: &'static [&'static str] = &[
        "panes",
        "split",
        "close",
        "focus",
        "open",
        "location",
        "review",
        "reverted",
        "send",
        "press",
        "read",
        "wait",
        "notify",
        "new-agent",
        "definition",
        "usages",
        "hover",
        "rename",
        "diagnostics",
        "runs",
        "run",
        "stop-run",
        "debug",
        "board",
        "add-card",
        "move-card",
        "note",
        "canvas",
        "draw",
        "canvas-image",
        "browser",
    ];
}
