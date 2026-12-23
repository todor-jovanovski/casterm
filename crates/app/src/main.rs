//! `casterm`: the window, the daemon, the command line and the MCP server, in one program.

mod cli;
mod keyboard;
mod mcp;
mod panes;
mod search;
mod ui;
mod watch;
mod window;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("casterm: {error:#}");
            ExitCode::FAILURE
        }
    }
}
