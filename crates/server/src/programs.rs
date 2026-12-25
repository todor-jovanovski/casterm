//! Starting the programs in terminals, with what they should know and without what would mislead them.

use std::process::Command;

use anyhow::{Context, Result, bail};
use casterm_proto::terminal::Size;
use casterm_proto::{PaneContent, PaneId, paths};
use casterm_term::{Engine, shell_words};

use crate::core::{Core, Message};
use crate::pty::{FromProgram, Program, Pty};
use crate::terminals::{DEFAULT_SIZE, Terminal};

/// Variables of a terminal the daemon was started from.
const MISLEADING: [&str; 10] = [
    "TMUX",
    "TMUX_PANE",
    "HERDR_ENV",
    "HERDR_PANE_ID",
    "HERDR_SOCKET_PATH",
    "TERN_PANE",
    "KITTY_WINDOW_ID",
    "WEZTERM_PANE",
    "ITERM_SESSION_ID",
    "VSCODE_INJECTION",
];

impl Core {
    /// Starts a pane's program, on the screen it had before when there is one.
    pub(crate) fn start_terminal(&mut self, pane: PaneId, screen: Option<Engine>) -> Result<()> {
        let program = self.program(pane)?;
        let engine = self.engine_or_new(screen)?;
        let (run, deliver) = self.deliver(pane);
        let pty = Pty::start(program, engine.size(), deliver).context("the program does not start")?;
        self.terminals.insert(pane, Terminal::new(engine, pty, run));
        Ok(())
    }

    pub(crate) fn engine_or_new(&self, screen: Option<Engine>) -> Result<Engine> {
        match screen {
            Some(engine) => Ok(engine),
            None => {
                let size = Size { cell: self.cell, ..DEFAULT_SIZE };
                Ok(Engine::new(size, self.config.scrollback, &self.colors)?)
            }
        }
    }

    /// Starts a terminal's program again in its pane, for whoever watches it.
    pub(crate) fn restart(&mut self, pane: PaneId) -> Result<()> {
        let Terminal { engine, viewers, pty, .. } = self.terminals.remove(&pane).context("no such terminal")?;
        pty.hang_up();
        self.start_terminal(pane, Some(engine))?;
        let terminal = self.terminal(pane)?;
        terminal.viewers = viewers;
        terminal.clear();
        if let Some(pane) = self.state.panes.get_mut(&pane) {
            pane.exited = None;
        }
        self.changed();
        Ok(())
    }

    /// Where a terminal's reader hands over what its program writes.
    pub(crate) fn deliver(&mut self, pane: PaneId) -> (u64, impl Fn(FromProgram) + Send + use<>) {
        self.last_run += 1;
        let (messages, run) = (self.messages.clone(), self.last_run);
        let deliver = move |from| {
            let _ = messages.send(Message::Program(pane, run, from));
        };
        (run, deliver)
    }

    fn program(&self, id: PaneId) -> Result<Program> {
        let pane = self.state.panes.get(&id).context("no such pane")?;
        let PaneContent::Terminal { command, env, .. } = &pane.content else { bail!("pane {id} is no terminal") };
        let shell = self.config.shell();
        let mut program = Command::new(&shell);
        if command.is_empty() {
            program.arg("-l");
        } else {
            // Through the user's login shell, so the command has the PATH and variables it has when typed.
            program.args(["-l", "-i", "-c", &format!("exec {}", shell_words(command))]);
        }
        if shell.file_name().is_some_and(|name| name == "zsh") {
            if let Some(folder) = std::env::var_os("ZDOTDIR") {
                program.env("CASTERM_ZDOTDIR", folder);
            }
            program.env("ZDOTDIR", paths::home().join("shell/zsh"));
        }
        let binary = std::env::current_exe().unwrap_or_default();
        let mut path = std::env::var_os("PATH").unwrap_or_default();
        path.push(":");
        path.push(binary.parent().unwrap_or(&binary));
        for variable in MISLEADING {
            program.env_remove(variable);
        }
        let (plugins, folders) = crate::teaching::plugins();
        program
            .env(plugins, folders)
            .env("PATH", path)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "casterm")
            .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
            .env(paths::SOCKET_VAR, paths::socket())
            .envs(env)
            .env(paths::PANE_VAR, id.to_string());
        Ok(Program { command: program, cwd: pane.cwd.clone() })
    }
}
