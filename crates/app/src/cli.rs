//! The command line: every [`Request`] is a command, beside the few that are not requests.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use casterm_proto::client::Connection;
use casterm_proto::{Request, paths};
use clap::{Parser, Subcommand};
use serde_json::Value;

/// A terminal for working with agents.
///
/// Without a command it opens the window. Every other command talks to the running Casterm, from any pane or shell.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The folder to open as a session.
    folder: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Runs the daemon, which starts by itself when it is needed.
    Serve {
        #[arg(long, hide = true)]
        handover: Option<PathBuf>,
    },
    /// Speaks the Model Context Protocol on standard input and output, for agents that take their tools that way.
    Mcp,
    #[command(flatten)]
    Request(Box<Request>),
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Serve { handover }) => casterm_server::serve(handover),
        Some(Command::Mcp) => crate::mcp::serve(),
        Some(Command::Request(request)) => ask(*request),
        None => crate::window::open(cli.folder.map(|folder| folder.canonicalize().unwrap_or(folder))),
    }
}

fn ask(request: Request) -> Result<()> {
    let answer = Connection::open_or_start(&paths::socket())?.ask(in_this_folder(request)?)?;
    print(&answer)
}

/// Fills in the current folder, which the daemon cannot know, and makes paths whole.
pub fn in_this_folder(mut request: Request) -> Result<Request> {
    let here = std::env::current_dir()?;
    match &mut request {
        Request::NewTab { open, .. } | Request::Split { open, .. } => {
            let cwd = open.cwd.get_or_insert_with(|| here.clone());
            *cwd = here.join(&*cwd);
        }
        Request::Open { cwd, .. }
        | Request::NewAgent { cwd, .. }
        | Request::Runs { cwd }
        | Request::Run { cwd, .. }
        | Request::StopRun { cwd, .. }
        | Request::Board { cwd, .. }
        | Request::AddCard { cwd, .. }
        | Request::MoveCard { cwd, .. }
        | Request::Note { cwd, .. }
        | Request::Canvas { cwd, .. }
        | Request::Draw { cwd, .. }
        | Request::CanvasImage { cwd, .. } => {
            let cwd = cwd.get_or_insert_with(|| here.clone());
            *cwd = here.join(&*cwd);
        }
        Request::OpenSession { path, .. } | Request::Breakpoint { path, .. } => *path = here.join(&*path),
        Request::Definition { symbol } | Request::Usages { symbol } | Request::Hover { symbol } => {
            symbol.path = here.join(&symbol.path);
        }
        Request::Diagnostics { paths } => paths.iter_mut().for_each(|path| *path = here.join(&*path)),
        _ => {}
    }
    Ok(request)
}

/// Prints an answer: a text as it is, and anything else as JSON for the next program.
fn print(answer: &Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    match answer {
        Value::Null => {}
        Value::String(text) => writeln!(out, "{text}")?,
        Value::Object(fields) if fields.len() == 1 && fields.values().all(|value| !value.is_object() && !value.is_array()) => {
            let value = fields.values().next().unwrap_or(&Value::Null);
            match value.as_str() {
                Some(text) => writeln!(out, "{text}")?,
                None => writeln!(out, "{value}")?,
            }
        }
        value => writeln!(out, "{}", serde_json::to_string_pretty(value)?)?,
    }
    Ok(())
}
