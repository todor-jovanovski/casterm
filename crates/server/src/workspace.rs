//! Sessions, tabs and panes: opening, moving and closing them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use casterm_proto::request::{Kind, Open};
use casterm_proto::{Event, Layout, Pane, PaneContent, PaneId, Session, SessionId, Side, Tab, TabId, paths};

use crate::core::Core;
use crate::terminals::shell_words;

impl Core {
    /// Opens a folder as a session, or goes to it, and runs a command in a tab of it when one is given.
    pub(crate) fn open_session(&mut self, path: &Path, name: Option<String>, open: Open) -> Result<SessionId> {
        let root = path.canonicalize().with_context(|| format!("no folder {}", path.display()))?;
        ensure!(root.is_dir(), "{} is no folder", root.display());
        if let Some(existing) = self.state.sessions.iter().find(|session| session.root == root) {
            let id = existing.id;
            self.go_to_session(id);
            if !open.command.is_empty() {
                self.new_tab(Some(id), None, None, Open { cwd: Some(root), ..open })?;
            }
            return Ok(id);
        }
        let id = self.add_session(root.clone(), name);
        self.new_tab(Some(id), None, None, Open { cwd: Some(root), ..open })?;
        Ok(id)
    }

    fn add_session(&mut self, root: PathBuf, name: Option<String>) -> SessionId {
        let id = self.state.next_id();
        let folder = root.file_name().map(|name| name.to_string_lossy().into_owned());
        let name = name.or(folder).unwrap_or_else(|| paths::short(&root));
        let branch = casterm_git::branch(&root);
        self.state.sessions.push(Session { id, name, root, tabs: Vec::new(), active_tab: 0, branch });
        self.state.active_session = id;
        self.changed();
        id
    }

    fn go_to_session(&mut self, id: SessionId) {
        self.state.active_session = id;
        self.changed();
    }

    pub(crate) fn close_session(&mut self, id: SessionId) -> Result<()> {
        let session = self.state.session(id).context("no such session")?;
        for pane in session.panes() {
            self.drop_pane(pane);
        }
        self.remove_session(id);
        Ok(())
    }

    fn remove_session(&mut self, id: SessionId) {
        let Some(index) = self.state.sessions.iter().position(|session| session.id == id) else { return };
        self.state.sessions.remove(index);
        if self.state.active_session == id {
            let next = self.state.sessions.get(index).or(self.state.sessions.last());
            self.state.active_session = next.map_or(0, |session| session.id);
        }
        self.changed();
    }

    pub(crate) fn move_session(&mut self, id: SessionId, index: usize) -> Result<()> {
        let from = self.state.sessions.iter().position(|session| session.id == id).context("no such session")?;
        let session = self.state.sessions.remove(from);
        self.state.sessions.insert(index.min(self.state.sessions.len()), session);
        self.changed();
        Ok(())
    }

    pub(crate) fn new_tab(
        &mut self,
        session: Option<SessionId>,
        beside: Option<PaneId>,
        name: Option<String>,
        open: Open,
    ) -> Result<PaneId> {
        let own = beside.and_then(|pane| self.state.place(pane)).map(|(session, _)| session);
        if open.run.is_some() && name.is_none() {
            let session = session.or(own).or(self.state.active().map(|session| session.id));
            return self.open_run(session.context("no session is open")?, open);
        }
        let active = self.state.active().map(|session| session.id);
        let id = match session.or(own).or(active) {
            Some(id) => id,
            None => self.add_session(open.cwd.clone().unwrap_or_else(paths::user_home), None),
        };
        let (background, last) = (open.background, self.state.session(id).context("no such session")?.active_tab);
        let pane = self.make_pane(open, beside, id)?;
        let tab = self.state.next_id();
        let session = self.state.session_mut(id).context("no such session")?;
        // Beside the tab it came from, as browsers do.
        let at = session.tabs.iter().position(|tab| tab.id == last).map_or(session.tabs.len(), |index| index + 1);
        session.tabs.insert(at, Tab { id: tab, name, layout: Layout::Pane(pane), active_pane: pane, zoomed: None });
        if !background || session.tabs.len() == 1 {
            session.active_tab = tab;
            self.state.active_session = id;
        }
        self.changed();
        Ok(pane)
    }

    pub(crate) fn close_tab(&mut self, id: TabId) -> Result<()> {
        let panes = self.state.tab(id).context("no such tab")?.layout.panes();
        panes.into_iter().for_each(|pane| self.drop_pane(pane));
        self.remove_tab(id);
        Ok(())
    }

    fn remove_tab(&mut self, id: TabId) {
        for session in &mut self.state.sessions {
            let Some(index) = session.tabs.iter().position(|tab| tab.id == id) else { continue };
            session.tabs.remove(index);
            if session.active_tab == id {
                let next = session.tabs.get(index).or(session.tabs.last());
                session.active_tab = next.map_or(0, |tab| tab.id);
            }
            if session.tabs.is_empty() {
                let session = session.id;
                self.remove_session(session);
            }
            break;
        }
        self.changed();
    }

    pub(crate) fn move_tab(&mut self, id: TabId, index: usize, to: Option<SessionId>) -> Result<()> {
        let from = self
            .state
            .sessions
            .iter()
            .find(|session| session.tabs.iter().any(|tab| tab.id == id))
            .map(|session| session.id)
            .context("no such tab")?;
        let to = to.unwrap_or(from);
        ensure!(self.state.session(to).is_some(), "no such session");
        let tab = self.state.tab(id).cloned().context("no such tab")?;
        if from == to {
            let session = self.state.session_mut(from).context("no such session")?;
            session.tabs.retain(|tab| tab.id != id);
            session.tabs.insert(index.min(session.tabs.len()), tab);
        } else {
            // Into its new session first, so the old one may close without taking it along.
            let session = self.state.session_mut(to).context("no such session")?;
            session.tabs.insert(index.min(session.tabs.len()), tab);
            session.active_tab = id;
            self.remove_tab_from(from, id);
            self.state.active_session = to;
        }
        self.changed();
        Ok(())
    }

    fn remove_tab_from(&mut self, session: SessionId, id: TabId) {
        let Some(from) = self.state.session_mut(session) else { return };
        let index = from.tabs.iter().position(|tab| tab.id == id).unwrap_or_default();
        from.tabs.retain(|tab| tab.id != id);
        if from.active_tab == id {
            from.active_tab = from.tabs.get(index).or(from.tabs.last()).map_or(0, |tab| tab.id);
        }
        if from.tabs.is_empty() {
            self.remove_session(session);
        }
    }

    pub(crate) fn split(&mut self, pane: Option<PaneId>, side: Side, open: Open) -> Result<PaneId> {
        let Ok(beside) = self.pane_or_focused(pane) else { return self.new_tab(None, None, None, open) };
        let (session, tab) = self.state.place(beside).context("the pane is in no tab")?;
        let background = open.background;
        let added = self.make_pane(open, Some(beside), session)?;
        let tab = self.state.tab_mut(tab).context("no such tab")?;
        tab.layout.insert(beside, side, added);
        tab.zoomed = None;
        if !background {
            tab.active_pane = added;
        }
        self.changed();
        Ok(added)
    }

    pub(crate) fn move_pane(&mut self, pane: PaneId, target: PaneId, side: Side) -> Result<()> {
        ensure!(pane != target, "a pane cannot move beside itself");
        let (_, from) = self.state.place(pane).context("no such pane")?;
        let (to_session, to) = self.state.place(target).context("no such target")?;
        self.take_out(from, pane);
        let tab = self.state.tab_mut(to).context("no such tab")?;
        tab.layout.insert(target, side, pane);
        tab.active_pane = pane;
        tab.zoomed = None;
        self.state.active_session = to_session;
        if let Some(session) = self.state.session_mut(to_session) {
            session.active_tab = to;
        }
        self.changed();
        Ok(())
    }

    pub(crate) fn pane_to_tab(&mut self, pane: PaneId) -> Result<()> {
        let (session, from) = self.state.place(pane).context("no such pane")?;
        if self.state.tab(from).is_some_and(|tab| tab.layout.panes().len() == 1) {
            return Ok(());
        }
        self.take_out(from, pane);
        let id = self.state.next_id();
        let session = self.state.session_mut(session).context("no such session")?;
        let at = session.tabs.iter().position(|tab| tab.id == from).map_or(session.tabs.len(), |index| index + 1);
        session.tabs.insert(at, Tab { id, name: None, layout: Layout::Pane(pane), active_pane: pane, zoomed: None });
        session.active_tab = id;
        self.changed();
        Ok(())
    }

    pub(crate) fn swap_panes(&mut self, a: PaneId, b: PaneId) -> Result<()> {
        let (_, tab) = self.state.place(a).context("no such pane")?;
        let tab = self.state.tab_mut(tab).context("no such tab")?;
        ensure!(tab.layout.contains(b), "the panes are in different tabs");
        tab.layout.swap(a, b);
        self.changed();
        Ok(())
    }

    pub(crate) fn focus(&mut self, pane: PaneId) -> Result<()> {
        let (session, tab) = self.state.place(pane).context("no such pane")?;
        self.state.active_session = session;
        let session = self.state.session_mut(session).context("no such session")?;
        session.active_tab = tab;
        let tab = self.state.tab_mut(tab).context("no such tab")?;
        tab.active_pane = pane;
        if tab.zoomed.is_some_and(|zoomed| zoomed != pane) {
            tab.zoomed = None;
        }
        self.changed();
        Ok(())
    }

    pub(crate) fn zoom(&mut self, pane: Option<PaneId>) -> Result<()> {
        let pane = self.pane_or_focused(pane)?;
        let (_, tab) = self.state.place(pane).context("no such pane")?;
        let tab = self.state.tab_mut(tab).context("no such tab")?;
        tab.zoomed = if tab.zoomed == Some(pane) { None } else { Some(pane) };
        tab.active_pane = pane;
        self.changed();
        Ok(())
    }

    /// Closes a pane, and its tab and session when it was their last.
    pub(crate) fn close_pane(&mut self, pane: PaneId) {
        let place = self.state.place(pane);
        self.drop_pane(pane);
        if let Some((_, tab)) = place {
            self.take_out(tab, pane);
        }
        self.changed();
    }

    /// Takes a pane out of its tab's layout, leaving the pane itself.
    fn take_out(&mut self, tab: TabId, pane: PaneId) {
        let Some(place) = self.state.tab_mut(tab) else { return };
        // The pane that takes the focus is the one that takes the space.
        let next = [Side::Left, Side::Up, Side::Right, Side::Down]
            .into_iter()
            .find_map(|side| place.layout.neighbour(pane, side));
        match place.layout.clone().remove(pane) {
            Some(layout) => {
                place.layout = layout;
                if place.active_pane == pane {
                    place.active_pane = next.unwrap_or_else(|| place.layout.panes()[0]);
                }
                place.zoomed = place.zoomed.filter(|zoomed| *zoomed != pane);
            }
            None => self.remove_tab(tab),
        }
    }

    /// Forgets a pane and ends its program.
    fn drop_pane(&mut self, pane: PaneId) {
        self.state.panes.remove(&pane);
        if let Some(terminal) = self.terminals.remove(&pane) {
            terminal.pty.hang_up();
        }
        let _ = std::fs::remove_file(crate::persist::screen_file(pane));
        self.changed();
    }

    /// Makes a pane that is in no tab yet, starting its program when it is a terminal.
    fn make_pane(&mut self, open: Open, beside: Option<PaneId>, session: SessionId) -> Result<PaneId> {
        let root = self.state.session(session).map(|session| session.root.clone());
        let near = beside.and_then(|pane| self.state.panes.get(&pane)).map(|pane| pane.cwd.clone());
        let cwd = open.cwd.clone().or(near).or(root).unwrap_or_else(paths::user_home);
        let content = self.content(&open, &cwd)?;
        let title = match &content {
            PaneContent::Terminal { run: Some(run), .. } => run.clone(),
            PaneContent::Terminal { command, .. } => {
                command.first().map_or_else(|| "terminal".into(), |_| shell_words(command))
            }
            content => content_title(content),
        };
        let id = self.state.next_id();
        self.state.panes.insert(id, Pane { id, content, title, cwd, agent: None, exited: None });
        if self.state.panes[&id].content.is_terminal()
            && let Err(error) = self.start_terminal(id, None)
        {
            self.state.panes.remove(&id);
            return Err(error);
        }
        Ok(id)
    }

    fn content(&self, open: &Open, cwd: &Path) -> Result<PaneContent> {
        let target = open.target.as_deref();
        let kind = match (open.kind, target) {
            (Some(kind), _) => kind,
            (None, Some(target)) if open.command.is_empty() => kind_of(target, cwd),
            _ => Kind::Terminal,
        };
        let path = || target.map(|target| cwd.join(paths::expand(target)));
        let folder = casterm_paper::Folder::of(cwd);
        Ok(match kind {
            Kind::Terminal => {
                PaneContent::Terminal { command: open.command.clone(), run: open.run.clone(), env: open.env.clone() }
            }
            Kind::Editor => PaneContent::Editor { path: path().context("an editor needs a file")? },
            Kind::Files => PaneContent::Files,
            Kind::Git => PaneContent::Git,
            Kind::Browser => PaneContent::Browser { url: address(target.unwrap_or("about:blank")) },
            Kind::Board => PaneContent::Board { path: path().unwrap_or_else(|| folder.board()) },
            Kind::Notes => PaneContent::Notes { path: path().unwrap_or_else(|| folder.notes()) },
            Kind::Canvas => PaneContent::Canvas { path: path().unwrap_or_else(|| folder.canvas()) },
            Kind::Debug => PaneContent::Debug,
        })
    }

    /// Opens a file, folder or address where it belongs: in the pane that has it, or beside the one that asks.
    pub(crate) fn open_target(
        &mut self,
        target: &str,
        line: Option<u32>,
        pane: Option<PaneId>,
        cwd: Option<PathBuf>,
    ) -> Result<PaneId> {
        let cwd = self.folder(cwd, pane);
        let (target, named_line) = file_link(target).unwrap_or_else(|| split_line(target, &cwd));
        let line = line.or(named_line);
        let open = Open { target: Some(target.clone()), cwd: Some(cwd.clone()), ..Open::default() };
        let content = self.content(&open, &cwd)?;
        let session = pane.and_then(|pane| self.state.place(pane)).map(|(session, _)| session);
        let session = session.or(self.state.active().map(|session| session.id));
        let open_in = |session: &Session| {
            let same = |id: &PaneId| {
                self.state.panes.get(id).is_some_and(|pane| match (&pane.content, &content) {
                    (PaneContent::Browser { url }, PaneContent::Browser { url: wanted }) => url == wanted,
                    (open, wanted) => wanted.path().is_some() && open.path() == wanted.path(),
                })
            };
            session.panes().into_iter().find(same)
        };
        let found = session.and_then(|id| self.state.session(id)).and_then(open_in);
        let opened = match (found, pane) {
            (Some(found), _) => {
                self.focus(found)?;
                found
            }
            // Beside whoever asked, in the pane already beside it when that shows the same kind of thing.
            (None, Some(pane)) => match self.reusable_beside(pane, &content) {
                Some(reused) => {
                    let title = content_title(&content);
                    if let Some(reused) = self.state.panes.get_mut(&reused) {
                        reused.content = content;
                        reused.title = title;
                    }
                    self.focus(reused)?;
                    reused
                }
                None => self.split(Some(pane), Side::Right, open)?,
            },
            (None, None) => self.new_tab(session, None, None, open)?,
        };
        if let Some(line) = line
            && let Some(path) = self.state.panes.get(&opened).and_then(|pane| pane.content.path())
        {
            self.tell(&Event::Reveal { path: path.clone(), line });
        }
        Ok(opened)
    }

    /// Another pane of the tab that shows the same kind of thing and can show this instead. An editor cannot: it may
    /// hold unsaved text, and the window opens files as its tabs itself.
    fn reusable_beside(&self, pane: PaneId, content: &PaneContent) -> Option<PaneId> {
        let (_, tab) = self.state.place(pane)?;
        self.state.tab(tab)?.layout.panes().into_iter().filter(|id| *id != pane).find(|id| {
            matches!(
                (&self.state.panes[id].content, content),
                (PaneContent::Browser { .. }, PaneContent::Browser { .. })
                    | (PaneContent::Editor { .. }, PaneContent::Editor { .. })
            )
        })
    }

    pub(crate) fn new_agent(
        &mut self,
        agent: Option<String>,
        prompt: Option<String>,
        cwd: Option<PathBuf>,
        worktree: Option<String>,
        background: bool,
    ) -> Result<PaneId> {
        let agent = agent.unwrap_or_else(|| self.config.agent.clone());
        let mut command: Vec<String> = agent.split_whitespace().map(Into::into).collect();
        ensure!(!command.is_empty(), "which agent?");
        command.extend(prompt);
        let mut cwd = self.folder(cwd, None);
        let mut session = None;
        if let Some(branch) = worktree {
            cwd = casterm_git::add_worktree(&cwd, &branch)?;
            let was = self.state.active_session;
            session = Some(self.add_session(cwd.clone(), Some(branch)));
            if background {
                self.state.active_session = was;
            }
        }
        self.new_tab(session, None, None, Open { cwd: Some(cwd), command, background, ..Open::default() })
    }

    pub(crate) fn check_branch(&mut self, pane: PaneId) {
        let Some((id, _)) = self.state.place(pane) else { return };
        let Some(session) = self.state.session_mut(id) else { return };
        let branch = casterm_git::branch(&session.root);
        if session.branch != branch {
            session.branch = branch;
            self.changed();
        }
    }
}

fn content_title(content: &PaneContent) -> String {
    let file = |path: &Path| path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    match content {
        PaneContent::Terminal { .. } => "terminal".into(),
        PaneContent::Editor { path } => file(path),
        PaneContent::Canvas { path } => file(&path.with_extension("")),
        PaneContent::Files => "files".into(),
        PaneContent::Git => "git".into(),
        PaneContent::Browser { url } => url.split("//").nth(1).unwrap_or(url).trim_end_matches('/').to_owned(),
        PaneContent::Board { .. } => "board".into(),
        PaneContent::Notes { .. } => "notes".into(),
        PaneContent::Debug => "debug".into(),
    }
}

fn is_address(target: &str) -> bool {
    ["http://", "https://", "file://", "about:", "data:"].iter().any(|scheme| target.starts_with(scheme))
}

fn kind_of(target: &str, cwd: &Path) -> Kind {
    if is_address(target) || target.starts_with("localhost:") {
        return Kind::Browser;
    }
    let path = cwd.join(paths::expand(target));
    if path.is_dir() {
        return Kind::Files;
    }
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("excalidraw") => Kind::Canvas,
        Some("html" | "htm") if !path.exists() => Kind::Browser,
        Some("md") if casterm_paper::board::is_board(&path) => Kind::Board,
        _ => Kind::Editor,
    }
}

fn address(target: &str) -> String {
    if is_address(target) { target.to_owned() } else { format!("http://{target}") }
}

/// The file and line of a link programs print for files: `file://`, or Castro's `castro:`, with a `#L12` at its end.
fn file_link(target: &str) -> Option<(String, Option<u32>)> {
    let link = target.strip_prefix("castro:").or_else(|| target.strip_prefix("file:"))?;
    let path = link.strip_prefix("//").map_or(link, |rest| &rest[rest.find('/').unwrap_or(0)..]);
    let (path, fragment) = path.split_once('#').unwrap_or((path, ""));
    let digits: String = fragment.trim_start_matches(['L', 'l']).chars().take_while(char::is_ascii_digit).collect();
    let mut bytes = Vec::new();
    let mut rest = path.as_bytes();
    while let Some((byte, after)) = rest.split_first() {
        let escaped = (*byte == b'%').then(|| after.get(..2)).flatten();
        let escaped = escaped.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        bytes.push(escaped.unwrap_or(*byte));
        rest = if escaped.is_some() { &after[2..] } else { after };
    }
    Some((String::from_utf8_lossy(&bytes).into_owned(), digits.parse().ok()))
}

/// Splits `path:line` or `path:line:column`, unless a file has that very name.
fn split_line(target: &str, cwd: &Path) -> (String, Option<u32>) {
    if is_address(target) || cwd.join(paths::expand(target)).exists() {
        return (target.to_owned(), None);
    }
    let mut parts = target.splitn(3, ':');
    let path = parts.next().unwrap_or(target);
    match parts.next().and_then(|line| line.parse().ok()) {
        Some(line) if path != "localhost" => (path.to_owned(), Some(line)),
        _ => (target.to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_opens_as_what_it_is() {
        let cwd = Path::new("/");
        assert_eq!(kind_of("https://a.io", cwd), Kind::Browser);
        assert_eq!(kind_of("localhost:5173", cwd), Kind::Browser);
        assert_eq!(kind_of("tmp", cwd), Kind::Files);
        assert_eq!(kind_of("plan.excalidraw", cwd), Kind::Canvas);
        assert_eq!(kind_of("src/main.rs", cwd), Kind::Editor);
        assert_eq!(split_line("src/main.rs:12:4", cwd), ("src/main.rs".into(), Some(12)));
        assert_eq!(split_line("localhost:5173", cwd), ("localhost:5173".into(), None));
        assert_eq!(file_link("castro:///a%20b/c.ts#L12C5"), Some(("/a b/c.ts".into(), Some(12))));
        assert_eq!(file_link("file://mac.local/a/b.rs"), Some(("/a/b.rs".into(), None)));
        assert_eq!(file_link("https://a.io"), None);
    }
}
