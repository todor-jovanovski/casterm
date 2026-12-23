//! Casterm's daemon: it owns the sessions and runs the terminals, so they outlive every window, and answers the
//! windows, the command line, agents and remote devices alike.

mod agents;
mod code;
mod config;
mod core;
mod environment;
mod papers;
mod persist;
mod pty;
mod remote;
mod runs;
mod socket;
mod terminals;
mod waits;
mod workspace;

use std::path::PathBuf;

use anyhow::Result;
use casterm_proto::paths;

use crate::config::Config;
use crate::core::{Core, Message};

/// Messages that may wait for the core; past this, terminals' readers wait and their programs with them.
const QUEUE: usize = 256;

/// Runs the daemon until it is asked to end. `handover` holds the programs of the daemon this one replaces.
pub fn serve(handover: Option<PathBuf>) -> Result<()> {
    // SAFETY: a daemon keeps running when a client goes away or the terminal it was started from closes.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    // While there is one thread, since a variable another thread reads must not change.
    environment::adopt();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let (messages, received) = flume::bounded::<Message>(QUEUE);
    let listener = {
        let _in_runtime = runtime.enter();
        socket::listen(&paths::socket())?
    };
    write_shell_integration()?;
    let mut core = Core::new(messages.clone(), runtime.handle().clone(), Config::load())?;
    core.restore(handover.as_deref());
    if core.config.remote.on {
        let starting = core.remote(Some(true), None);
        runtime.spawn(async move {
            if let Err(error) = starting.await {
                eprintln!("remote control does not start: {error:#}");
            }
        });
    }
    runtime.spawn(socket::accept(listener, messages));
    core.run(&received);
    let _ = std::fs::remove_file(paths::socket());
    Ok(())
}

fn write_shell_integration() -> Result<()> {
    let file = paths::home().join("shell/zsh/.zshenv");
    Ok(persist::write_atomically(&file, include_bytes!("../shell/zsh/.zshenv"))?)
}
