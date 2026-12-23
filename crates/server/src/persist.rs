//! Keeping the state and the screens across restarts, and handing running programs to a newer daemon.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use casterm_proto::{PaneId, State, paths};
use casterm_term::Engine;
use serde::{Deserialize, Serialize};

use crate::core::Core;
use crate::pty::{self, Pty};
use crate::terminals::{Terminal, shell_words};

/// The programs a daemon hands over: each pane's descriptor and process.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Handover {
    programs: BTreeMap<PaneId, (RawFd, i32)>,
}

/// Puts a restored terminal's modes back to a shell's: no mouse, plain keys.
const TO_SHELL: &[u8] =
    b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1004l\x1b[<99u\x1b[?1l\x1b>\x1b[?25h\x1b[0m\r\n";

pub(crate) fn screen_file(pane: PaneId) -> PathBuf {
    paths::scrollback().join(pane.to_string())
}

/// Replaces a file as one step, so a crash leaves the old one or the new one.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.new", std::process::id()));
    let new = path.with_file_name(name);
    std::fs::write(&new, bytes)?;
    std::fs::rename(new, path)
}

impl Core {
    pub(crate) fn save(&self) {
        let saved = serde_json::to_vec_pretty(&self.state)
            .map_err(io::Error::from)
            .and_then(|state| write_atomically(&paths::state(), &state));
        if let Err(error) = saved {
            eprintln!("the state is not saved: {error}");
        }
    }

    pub(crate) fn save_screens(&mut self) {
        for (pane, terminal) in self.terminals.iter_mut().filter(|(_, terminal)| terminal.unsaved) {
            let Ok(screen) = terminal.engine.snapshot() else { continue };
            match write_atomically(&screen_file(*pane), &lz4_flex::compress_prepend_size(&screen)) {
                Ok(()) => terminal.unsaved = false,
                Err(error) => eprintln!("pane {pane}'s screen is not saved: {error}"),
            }
        }
    }

    fn saved_screen(&self, pane: PaneId) -> Option<Engine> {
        let packed = std::fs::read(screen_file(pane)).ok()?;
        let screen = lz4_flex::decompress_size_prepended(&packed).ok()?;
        Engine::restore(&screen, crate::terminals::DEFAULT_SIZE.cell, &self.colors).ok()
    }

    /// Brings back what the last daemon left: its running programs when it handed them over, or else its panes over
    /// their saved screens, with new shells and the conversations agents can resume.
    pub(crate) fn restore(&mut self, handover: Option<&Path>) {
        let Ok(saved) = std::fs::read(paths::state()) else { return };
        match serde_json::from_slice::<State>(&saved) {
            Ok(state) => self.state = state,
            Err(error) => {
                // Kept aside rather than written over: it may be what a newer Casterm wrote.
                let _ = std::fs::rename(paths::state(), paths::state().with_extension("unread.json"));
                eprintln!("state.json cannot be read: {error}");
                return;
            }
        }
        let handover = handover.and_then(take_handover).unwrap_or_default();
        let terminals: Vec<PaneId> =
            self.state.panes.values().filter(|pane| pane.content.is_terminal()).map(|pane| pane.id).collect();
        for id in terminals {
            let screen = self.saved_screen(id);
            let restored = match handover.programs.get(&id) {
                Some((descriptor, pid)) => self.take_over(id, *descriptor, *pid, screen),
                None => self.start_again(id, screen),
            };
            if let Err(error) = restored {
                eprintln!("pane {id} is not restored: {error:#}");
                self.close_pane(id);
            }
        }
        self.changed();
    }

    fn take_over(&mut self, id: PaneId, descriptor: RawFd, pid: i32, screen: Option<Engine>) -> Result<()> {
        let (run, deliver) = self.deliver(id);
        let pty = Pty::adopt(pty::inherited(descriptor)?, pid, deliver)?;
        let engine = match screen {
            Some(engine) => engine,
            None => Engine::new(crate::terminals::DEFAULT_SIZE, self.config.scrollback, &self.colors)?,
        };
        pty.resize(engine.size());
        self.terminals.insert(id, Terminal::new(engine, pty, run));
        Ok(())
    }

    fn start_again(&mut self, id: PaneId, screen: Option<Engine>) -> Result<()> {
        let pane = self.state.panes.get_mut(&id).context("no such pane")?;
        if pane.exited.is_some() {
            // It had ended already; its last screen is all there is.
            self.close_pane(id);
            return Ok(());
        }
        let agent = pane.agent.take();
        let resume = agent.and_then(|agent| {
            agent.resume.map(|command| shell_words(&command)).or_else(|| self.agents.named(&agent.name)?.resume.clone())
        });
        if resume.is_some()
            && let casterm_proto::PaneContent::Terminal { command, .. } = &mut pane.content
        {
            // Resumed from a shell, so the pane stays when the agent ends.
            command.clear();
        }
        let screen = screen.map(|mut engine| {
            if engine.full_screen() {
                engine.write(b"\x1b[?1049l");
            }
            engine.write(TO_SHELL);
            engine
        });
        self.start_terminal(id, screen)?;
        if let (Some(resume), Some(terminal)) = (resume, self.terminals.get(&id)) {
            terminal.pty.write(format!("{resume}\r"));
        }
        Ok(())
    }

    /// Becomes the installed version of the daemon: the same process, so the programs stay its children, with their
    /// terminals' descriptors kept open.
    pub(crate) fn upgrade(&mut self) -> Result<()> {
        self.terminals.values_mut().for_each(|terminal| terminal.unsaved = true);
        self.save_screens();
        self.save();
        let mut handover = Handover::default();
        for (id, terminal) in &self.terminals {
            handover.programs.insert(*id, (terminal.pty.descriptor_to_keep()?, terminal.pty.pid));
        }
        let file = paths::home().join("handover.json");
        write_atomically(&file, &serde_json::to_vec(&handover)?)?;
        let error = Command::new(std::env::current_exe()?).args(["serve", "--handover"]).arg(file).exec();
        Err(error).context("the new version does not start")
    }
}

fn take_handover(file: &Path) -> Option<Handover> {
    let handover = std::fs::read(file).ok()?;
    let _ = std::fs::remove_file(file);
    serde_json::from_slice(&handover).ok()
}
