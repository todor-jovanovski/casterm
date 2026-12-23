//! `casterm`: the window, the daemon, the command line and the MCP server, in one program.

mod cli;
mod mcp;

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
