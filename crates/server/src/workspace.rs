//! Opening and closing sessions, tabs and panes, with the programs in them. How they move is in `casterm_proto`'s
//! `arrange.rs`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use casterm_proto::request::{Browse, Kind, NewAgent, Open};
use casterm_proto::{Event, Pane, PaneContent, PaneId, Request, Session, SessionId, Side, TabId, paths};

use crate::core::{Answer, Core};
use crate::targets;

/// The share of a tab that two panes fit in side by side, with room for lines of code in each.
const WIDTH_FOR_TWO: f32 = 0.7;

impl Core {
    /// Opens a folder as a session, or goes to it, and runs a command in a tab of it when one is given.
    pub(crate) fn open_session(&mut self, path: &Path, name: Option<String>, open: Open) -> Result<SessionId> {
        let root = path.canonicalize().with_context(|| format!("no folder {}", path.display()))?;
        ensure!(root.is_dir(), "{} is no folder", root.display());
        let known = self.state.sessions.iter().find(|session| session.root == root).map(|session| session.id);
        let id = known.unwrap_or_else(|| self.add_session(root.clone(), name));
        self.state.active_session = id;
        self.changed();
        if known.is_none() || !open.command.is_empty() {
            self.new_tab(Some(id), None, None, Open { cwd: Some(root), ..open })?;
        }
        Ok(id)
    }

    fn add_session(&mut self, root: PathBuf, name: Option<String>) -> SessionId {
        let id = self.state.next_id();
        let folder = root.file_name().map(|name| name.to_string_lossy().into_owned());
        let name = name.or(folder).unwrap_or_else(|| paths::short(&root));
        let branch = casterm_git::branch(&root);
        self.state.sessions.push(Session { id, name, root, tabs: Vec::new(), active_tab: 0, branch });
        if self.state.sessions.len() == 1 {
            self.state.active_session = id;
        }
        id
    }

    pub(crate) fn close_session(&mut self, id: SessionId) -> Result<()> {
        let panes = self.state.session(id).context("no such session")?.panes();
        panes.into_iter().for_each(|pane| self.forget_pane(pane));
        self.state.remove_session(id);
        Ok(())
    }

    /// Opens a tab after a pane's own, or after the one the session shows.
    pub(crate) fn new_tab(
        &mut self,
        session: Option<SessionId>,
        beside: Option<PaneId>,
        name: Option<String>,
        open: Open,
    ) -> Result<PaneId> {
        let id = match self.session_for(session, beside) {
            Some(id) => id,
            None => self.add_session(open.cwd.clone().unwrap_or_else(paths::user_home), None),
        };
        let own = beside.and_then(|pane| self.state.place(pane)).filter(|(session, _)| *session == id);
        let shown = self.state.session(id).context("no such session")?.active_tab;
        let (background, before) = (open.background, own.map_or(shown, |(_, tab)| tab));
        let pane = self.make_pane(open, beside, id).inspect_err(|_| self.state.close_if_empty(id))?;
        self.state.add_tab(id, Some(before), name, pane)?;
        if !background {
            self.state.focus(pane)?;
        }
        Ok(pane)
    }

    /// The session something new belongs in: the one that is given, a pane's own, or the one the user is in.
    pub(crate) fn session_for(&self, session: Option<SessionId>, beside: Option<PaneId>) -> Option<SessionId> {
        let own = || beside.and_then(|pane| self.state.place(pane)).map(|(session, _)| session);
        session.or_else(own).or_else(|| self.state.active().map(|session| session.id))
    }

    pub(crate) fn close_tab(&mut self, id: TabId) -> Result<()> {
        let panes = self.state.tab(id).context("no such tab")?.layout.panes();
        panes.into_iter().for_each(|pane| self.forget_pane(pane));
        self.state.remove_tab(id);
        Ok(())
    }

    /// Opens something beside a pane, or beside the whole of its tab.
    pub(crate) fn split(&mut self, pane: Option<PaneId>, side: Side, whole: bool, open: Open) -> Result<PaneId> {
        let Ok(beside) = self.pane_or_focused(pane) else { return self.new_tab(None, None, None, open) };
        let (session, _) = self.state.place(beside).context("the pane is in no tab")?;
        let background = open.background;
        let added = self.make_pane(open, Some(beside), session)?;
        let tab = if whole {
            self.state.put_at_edge(beside, side, added)?
        } else {
            self.state.put_beside(beside, side, added)?
        };
        if !background {
            tab.active_pane = added;
        }
        Ok(added)
    }

    /// Closes a pane, and its tab and session when it was their last.
    pub(crate) fn close_pane(&mut self, pane: PaneId) {
        self.state.take_out(pane);
        self.forget_pane(pane);
    }

    /// Forgets a pane and ends its program.
    fn forget_pane(&mut self, pane: PaneId) {
        self.state.panes.remove(&pane);
        self.locations.forget(pane);
        self.proposals.remove(&pane);
        if let Some(terminal) = self.terminals.remove(&pane) {
            terminal.pty.hang_up();
            self.disk.run(move || drop(std::fs::remove_file(crate::persist::screen_file(pane))));
        }
        self.changed();
    }

    /// Makes a pane that is in no tab yet, starting its program when it is a terminal.
    fn make_pane(&mut self, open: Open, beside: Option<PaneId>, session: SessionId) -> Result<PaneId> {
        let root = self.state.session(session).map(|session| session.root.clone());
        let near = beside.and_then(|pane| self.state.panes.get(&pane)).map(|pane| pane.cwd.clone());
        let cwd = open.cwd.clone().or(near).or(root).unwrap_or_else(paths::user_home);
        let content = targets::content(&open, &cwd)?;
        self.add_pane(targets::title(&content), content, cwd)
    }

    fn add_pane(&mut self, title: String, content: PaneContent, cwd: PathBuf) -> Result<PaneId> {
        let (id, kind) = (self.state.next_id(), content.kind());
        self.state.panes.insert(id, Pane { id, content, title, cwd, agent: None, exited: None });
        self.changed();
        if kind == Kind::Terminal
            && let Err(error) = self.start_terminal(id, None)
        {
            self.state.panes.remove(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// Opens a file or address where it belongs: in the pane that has it, or beside the one that asks. A folder is in no
    /// pane, but among the files of its project.
    pub(crate) fn open_target(
        &mut self,
        target: &str,
        line: Option<u32>,
        pane: Option<PaneId>,
        cwd: Option<PathBuf>,
        background: bool,
    ) -> Result<Option<PaneId>> {
        let cwd = self.folder(cwd, pane);
        let (target, named_line) = targets::with_line(target, &cwd);
        if let Some(folder) = targets::folder(&target, &cwd) {
            self.show_folder(folder, pane.filter(|_| !background))?;
            return Ok(None);
        }
        let open = Open { target: Some(target), cwd: Some(cwd.clone()), background, ..Open::default() };
        let content = targets::content(&open, &cwd)?;
        let opened = if let Some(there) = self.pane_with(&content, pane) {
            if !background {
                self.state.focus(there)?;
            }
            there
        } else if let Some(pane) = pane {
            match self.reusable_beside(pane, &content) {
                Some(reused) => {
                    if !background {
                        self.state.focus(reused)?;
                    }
                    let pane = self.state.panes.get_mut(&reused).context("no such pane")?;
                    pane.title = targets::title(&content);
                    pane.content = content;
                    reused
                }
                None => {
                    let (target, side) = self.room_beside(pane);
                    self.split(Some(target), side, false, open)?
                }
            }
        } else {
            self.new_tab(None, None, None, open)?
        };
        self.changed();
        if let Some(line) = line.or(named_line)
            && let Some(path) = self.state.panes[&opened].content.path()
        {
            self.tell(&Event::Reveal { path: path.clone(), line });
        }
        Ok(Some(opened))
    }

    /// Shows a folder among the files of a pane's project, where the user goes to see it.
    fn show_folder(&mut self, folder: PathBuf, pane: Option<PaneId>) -> Result<()> {
        let session =
            self.session_for(None, pane).and_then(|id| self.state.session(id)).context("no session is open")?;
        ensure!(
            folder.starts_with(&session.root),
            "{} is not in {}; `casterm open-session` opens it as a session",
            folder.display(),
            session.name
        );
        if let Some(pane) = pane {
            self.arrange(|state| state.focus(pane))?;
        }
        self.tell(&Event::Folder { path: folder });
        Ok(())
    }

    /// Shows something that is no target of its own beside a pane, or in the pane of the tab that has a review already.
    pub(crate) fn show_beside(
        &mut self,
        beside: Option<PaneId>,
        content: PaneContent,
        title: String,
        cwd: PathBuf,
    ) -> Result<PaneId> {
        let beside = self.pane_or_focused(beside)?;
        let shown = match self.reusable_beside(beside, &content) {
            Some(reused) => {
                let pane = self.state.panes.get_mut(&reused).context("no such pane")?;
                (pane.content, pane.title, pane.cwd) = (content, title, cwd);
                reused
            }
            None => {
                let (target, side) = self.room_beside(beside);
                let added = self.add_pane(title, content, cwd)?;
                self.state.put_beside(target, side, added)?;
                added
            }
        };
        self.changed();
        self.state.focus(shown)?;
        Ok(shown)
    }

    /// Where something opens beside a pane: next to what has opened there already, so that the pane keeps its size, and
    /// at its right only while there is width for two.
    fn room_beside(&self, pane: PaneId) -> (PaneId, Side) {
        let Some(tab) = self.state.place(pane).and_then(|(_, tab)| self.state.tab(tab)) else {
            return (pane, Side::Right);
        };
        let opened = |other: &PaneId| self.state.panes[other].content.kind() != Kind::Terminal;
        let sides = [Side::Right, Side::Left].into_iter();
        let beside = sides.filter_map(|side| tab.layout.neighbour(pane, side)).find(opened).unwrap_or(pane);
        let wide = tab.layout.width(beside).is_some_and(|width| width > WIDTH_FOR_TWO);
        (beside, if wide { Side::Right } else { Side::Down })
    }

    /// The pane of a session that shows a file or an address already.
    fn pane_with(&self, content: &PaneContent, beside: Option<PaneId>) -> Option<PaneId> {
        let session = self.state.session(self.session_for(None, beside)?)?;
        session.panes().into_iter().find(|id| match (&self.state.panes[id].content, content) {
            (PaneContent::Browser { url }, PaneContent::Browser { url: wanted }) => url == wanted,
            (shown, wanted) => wanted.path().is_some() && shown.path() == wanted.path(),
        })
    }

    /// The pane of the tab that can show this too: another browser or review, or an editor, which opens files as its own
    /// tabs, those that are opened from itself first.
    fn reusable_beside(&self, pane: PaneId, content: &PaneContent) -> Option<PaneId> {
        let kind = Some(content.kind()).filter(|kind| matches!(kind, Kind::Browser | Kind::Editor | Kind::Review))?;
        let (_, tab) = self.state.place(pane)?;
        let is_that = |id: &PaneId| self.state.panes[id].content.kind() == kind;
        if kind == Kind::Editor && is_that(&pane) {
            return Some(pane);
        }
        self.state.tab(tab)?.layout.panes().into_iter().find(|id| *id != pane && is_that(id))
    }

    /// Hands what an agent does with a page to the window that draws the browser pane it means: a pane itself, one in its
    /// tab, or one in its session. The user stays where they are, also as the first one opens.
    pub(crate) fn browse(&mut self, pane: Option<PaneId>, dialog: Option<String>, action: Browse, answer: Answer) {
        // The user's pane is no stand-in for one that is gone.
        if let Some(gone) = pane.filter(|pane| !self.state.panes.contains_key(pane)) {
            return drop(answer.send(Err(format!("there is no pane {gone}"))));
        }
        let near = pane.or_else(|| self.state.focused());
        let browser = match near.and_then(|near| self.browser_near(near)) {
            Some(browser) => Ok(browser),
            None if matches!(action, Browse::Open { .. }) => {
                let (beside, side) = near.map_or((None, Side::Right), |near| {
                    let (beside, side) = self.room_beside(near);
                    (Some(beside), side)
                });
                let open = Open { kind: Some(Kind::Browser), background: true, ..Open::default() };
                self.split(beside, side, false, open).map_err(|error| format!("{error:#}"))
            }
            None => Err("this session has no browser pane; `open` opens one".into()),
        };
        match browser {
            Ok(browser) => self.ask_window(Request::Browser { pane: Some(browser), dialog, action }, answer),
            Err(error) => drop(answer.send(Err(error))),
        }
    }

    fn browser_near(&self, pane: PaneId) -> Option<PaneId> {
        let (session, tab) = self.state.place(pane)?;
        let beside = self.state.tab(tab)?.layout.panes();
        let mut near = std::iter::once(pane).chain(beside).chain(self.state.session(session)?.panes());
        near.find(|id| self.state.panes[id].content.kind() == Kind::Browser)
    }

    pub(crate) fn new_agent(&self, agent: NewAgent) -> impl Future<Output = Result<PaneId>> + Send + use<> {
        let NewAgent { agent, prompt, cwd, worktree, background } = agent;
        let agent = agent.unwrap_or_else(|| self.config.agent.clone());
        let (core, folder) = (self.messages.clone(), self.folder(cwd, None));
        async move {
            let mut command: Vec<String> = agent.split_whitespace().map(Into::into).collect();
            ensure!(!command.is_empty(), "which agent?");
            command.extend(prompt);
            let Some(branch) = worktree else {
                let open = Open { cwd: Some(folder), command, background, ..Open::default() };
                return Self::then(&core, |core| core.new_tab(None, None, None, open)).await?;
            };
            // A checkout of a large project takes a while, which no terminal should wait for.
            let checkout = move || anyhow::Ok((casterm_git::add_worktree(&folder, &branch)?, branch));
            let (cwd, branch) = tokio::task::spawn_blocking(checkout).await??;
            let open = Open { cwd: Some(cwd.clone()), command, background, ..Open::default() };
            let start = |core: &mut Self| {
                let session = core.add_session(cwd, Some(branch));
                core.new_tab(Some(session), None, None, open)
            };
            Self::then(&core, start).await?
        }
    }

    pub(crate) fn check_branch(&mut self, pane: PaneId) {
        if let Some((session, _)) = self.state.place(pane)
            && let Some(session) = self.state.session_mut(session)
        {
            session.branch = casterm_git::branch(&session.root);
        }
    }
}
