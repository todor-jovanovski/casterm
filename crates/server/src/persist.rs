//! Keeping the state and the screens across restarts, and handing running programs to a newer daemon.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use casterm_proto::request::Kind;
use casterm_proto::{Pane, PaneContent, PaneId, State, paths};
use casterm_term::{Engine, shell_words};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::Core;
use crate::pty::{self, Pty};
use crate::remote::Remote;
use crate::terminals::{DEFAULT_SIZE, Terminal, Told};

/// What a daemon hands over: the socket it listens on, each pane's descriptor and process, what its program told, and
/// remote control's socket when that is on, with whether the user gave its address.
/// A daemon that cannot read it loses every program, so what an older version writes and reads stays as it is.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Handover {
    pub listener: RawFd,
    programs: BTreeMap<PaneId, (RawFd, i32)>,
    #[serde(default)]
    told: BTreeMap<PaneId, Told>,
    #[serde(default)]
    remote: Option<(RawFd, bool)>,
}

impl Handover {
    pub fn take(file: &Path) -> Option<Self> {
        let handover = std::fs::read(file).ok()?;
        let _ = std::fs::remove_file(file);
        serde_json::from_slice(&handover).ok()
    }
}

/// Puts a restored terminal's modes back to a shell's: no mouse, plain keys.
const TO_SHELL: &[u8] =
    b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1004l\x1b[<99u\x1b[?1l\x1b>\x1b[?25h\x1b[0m\r\n";
const TO_MAIN_SCREEN: &[u8] = b"\x1b[?1049l";

pub(crate) fn screen_file(pane: PaneId) -> PathBuf {
    paths::scrollback().join(pane.to_string())
}

/// Takes a terminal's screen as it is now, and gives the work that writes it.
pub(crate) fn saving(pane: PaneId, engine: &mut Engine) -> impl FnOnce() + Send + use<> {
    let screen = engine.snapshot();
    move || {
        let saved = screen
            .map_err(io::Error::other)
            .and_then(|screen| paths::write(&screen_file(pane), lz4_flex::compress_prepend_size(&screen)));
        if let Err(error) = saved {
            eprintln!("pane {pane}'s screen is not saved: {error}");
        }
    }
}

/// The state as it was saved, without the panes of a kind this version does not know, which another one may have.
fn read_state(saved: &[u8]) -> serde_json::Result<State> {
    let mut saved: Value = serde_json::from_slice(saved)?;
    let mut unknown = Vec::new();
    if let Some(panes) = saved["panes"].as_array_mut() {
        panes.retain(|pane| match pane["id"].as_u64() {
            Some(id) if Pane::deserialize(pane).is_err() => {
                unknown.push(id);
                false
            }
            _ => true,
        });
    }
    let mut state: State = serde_json::from_value(saved)?;
    unknown.into_iter().for_each(|pane| state.take_out(pane));
    Ok(state)
}

fn saved_screen(pane: PaneId) -> Option<Vec<u8>> {
    lz4_flex::decompress_size_prepended(&std::fs::read(screen_file(pane)).ok()?).ok()
}

impl Core {
    pub(crate) fn save(&self) {
        let state = serde_json::to_vec_pretty(&self.state);
        self.disk.run(move || {
            let saved = state.map_err(io::Error::from).and_then(|state| paths::write(&paths::state(), state));
            if let Err(error) = saved {
                eprintln!("the state is not saved: {error}");
            }
        });
    }

    /// Writes everything and waits for it, for a daemon that is about to end.
    fn save_all(&mut self) {
        for (pane, terminal) in &mut self.terminals {
            self.disk.run(saving(*pane, &mut terminal.engine));
        }
        self.save();
        self.disk.flush();
    }

    pub(crate) fn shut_down(&mut self) {
        self.save_all();
        self.terminals.values().for_each(|terminal| terminal.pty.hang_up());
        self.ended = true;
    }

    /// Brings back what the last daemon left: its running programs when it handed them over, or else its panes over
    /// their saved screens, with new shells and the conversations agents can resume.
    pub(crate) fn restore(&mut self, handover: Option<Handover>) {
        if let Some(remote) = handover.as_ref().and_then(|handover| handover.remote)
            && let Err(error) = self.take_over_remote(remote)
        {
            eprintln!("remote control does not go on: {error:#}");
        }
        let Ok(saved) = std::fs::read(paths::state()) else { return };
        match read_state(&saved) {
            Ok(state) => self.state = state,
            Err(error) => {
                // Kept aside rather than written over: it may be what a newer Casterm wrote.
                let _ = std::fs::rename(paths::state(), paths::state().with_extension("unread.json"));
                eprintln!("state.json cannot be read: {error}");
                return;
            }
        }
        // Whoever proposed an edit waited for the answer of the daemon that is gone.
        let proposals = self.state.panes.values().filter(|pane| pane.content.kind() == Kind::Proposal);
        proposals.map(|pane| pane.id).collect::<Vec<_>>().into_iter().for_each(|pane| self.close_pane(pane));
        let (programs, mut told) = handover.map(|handover| (handover.programs, handover.told)).unwrap_or_default();
        let is_terminal = |content: &PaneContent| matches!(content, PaneContent::Terminal { .. });
        let panes = self.state.panes.values();
        let terminals: Vec<PaneId> = panes.filter(|pane| is_terminal(&pane.content)).map(|pane| pane.id).collect();
        for id in terminals {
            let screen =
                saved_screen(id).and_then(|screen| Engine::restore(&screen, DEFAULT_SIZE.cell, &self.colors).ok());
            let restored = match programs.get(&id) {
                Some((descriptor, pid)) => {
                    let told = told.remove(&id).unwrap_or_default();
                    self.take_over(id, *descriptor, *pid, told, screen)
                }
                None => self.start_again(id, screen),
            };
            if let Err(error) = restored {
                eprintln!("pane {id} is not restored: {error:#}");
                self.close_pane(id);
            }
        }
        self.changed();
    }

    fn take_over(&mut self, id: PaneId, descriptor: RawFd, pid: i32, told: Told, screen: Option<Engine>) -> Result<()> {
        let (run, deliver) = self.deliver(id);
        let pty = Pty::adopt(pty::inherited(descriptor)?, pid, deliver)?;
        let engine = self.engine_or_new(screen)?;
        pty.resize(engine.size());
        let mut terminal = Terminal::new(engine, pty, run);
        terminal.told = told;
        self.terminals.insert(id, terminal);
        Ok(())
    }

    fn start_again(&mut self, id: PaneId, screen: Option<Engine>) -> Result<()> {
        let pane = self.state.panes.get_mut(&id).context("no such pane")?;
        if pane.exited.is_some() {
            // It had ended already; its last screen is all there is.
            self.close_pane(id);
            return Ok(());
        }
        let resume = pane.agent.take().and_then(|agent| match agent.resume {
            Some(command) => Some(shell_words(&command)),
            None => self.agents.named(&agent.name)?.resume.clone(),
        });
        if resume.is_some()
            && let PaneContent::Terminal { command, .. } = &mut pane.content
        {
            // Resumed from a shell, so the pane stays when the agent ends.
            command.clear();
        }
        let screen = screen.map(|mut engine| {
            if engine.full_screen() {
                engine.write(TO_MAIN_SCREEN);
            }
            engine.write(TO_SHELL);
            engine
        });
        self.start_terminal(id, screen)?;
        if let Some(resume) = resume {
            self.terminal(id)?.pty.write(format!("{resume}\r"));
        }
        Ok(())
    }

    /// Becomes another version of the daemon: the same process, so the programs stay its children, with their terminals'
    /// descriptors kept open, and the socket's, so nobody finds it silent and starts a second daemon.
    pub(crate) fn upgrade(&mut self, program: Option<PathBuf>) -> Result<()> {
        let program = program.map_or_else(std::env::current_exe, Ok)?;
        self.save_all();
        let listener = pty::hand_over(self.listener.as_raw_fd())?;
        let remote = self.remote.as_ref().map(Remote::hand_over).transpose()?;
        let mut handover = Handover { listener, programs: BTreeMap::new(), told: BTreeMap::new(), remote };
        for (id, terminal) in &self.terminals {
            handover.programs.insert(*id, (pty::hand_over(terminal.pty.descriptor())?, terminal.pty.pid));
            handover.told.insert(*id, terminal.told.clone());
        }
        let file = paths::home().join("handover.json");
        paths::write(&file, serde_json::to_vec(&handover)?)?;
        let error = Command::new(&program).args(["serve", "--handover"]).arg(file).exec();
        Err(error).with_context(|| format!("{} does not start", program.display()))
    }
}

#[cfg(test)]
mod tests {
    use casterm_proto::{Pane, PaneContent, Session, Side, State};
    use serde_json::json;

    use super::{Handover, read_state};

    #[test]
    fn programs_are_taken_over_from_a_version_that_told_less_or_more() {
        let handover = json!({ "listener": 3, "programs": { "4": [5, 600] } });
        let read: Handover = serde_json::from_value(handover.clone()).unwrap();
        assert_eq!(json!(read.programs), handover["programs"]);
        assert_eq!(read.remote, None);

        let mut newer = handover;
        newer["remote"] = json!([7, true]);
        newer["told"] = json!({ "4": { "reports": true, "of_a_later_version": 1 } });
        let read: Handover = serde_json::from_value(newer).unwrap();
        assert!(read.told[&4].reports);
        assert_eq!(read.remote, Some((7, true)));
        assert_eq!(json!(read)["programs"], json!({ "4": [5, 600] }));
    }

    #[test]
    fn a_pane_of_another_versions_kind_goes_and_the_rest_stays() {
        let session = |id| Session {
            id,
            name: format!("session {id}"),
            root: "/".into(),
            tabs: Vec::new(),
            active_tab: 0,
            branch: None,
        };
        let mut state = State { sessions: vec![session(1), session(2)], last_id: 100, ..State::default() };
        for id in [10, 11, 20] {
            let (content, title) = (PaneContent::Git, format!("pane {id}"));
            state.panes.insert(id, Pane { id, content, title, cwd: "/".into(), agent: None, exited: None });
        }
        state.add_tab(1, None, None, 10).unwrap();
        state.put_beside(10, Side::Right, 11).unwrap().active_pane = 11;
        state.add_tab(2, None, None, 20).unwrap();
        let mut saved = json!(state);
        for pane in [1, 2] {
            saved["panes"][pane]["content"] = json!({ "kind": "files" });
        }
        let state = read_state(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(state.panes.keys().copied().collect::<Vec<_>>(), [10]);
        // The user is in what is left of the tab, and a session with nothing else in it is gone.
        assert_eq!(state.sessions.iter().map(|session| session.id).collect::<Vec<_>>(), [1]);
        assert_eq!((state.sessions[0].panes(), state.sessions[0].tabs[0].active_pane), (vec![10], 10));
    }
}
