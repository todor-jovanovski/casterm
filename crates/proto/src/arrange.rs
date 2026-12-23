//! How sessions, tabs and panes move, open and close: every change to the arrangement, whatever runs in the panes.

use anyhow::{Context, Result, ensure};

use crate::{Layout, PaneId, SessionId, Side, State, Tab, TabId};

impl State {
    pub fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Goes to a pane, wherever it is.
    pub fn focus(&mut self, pane: PaneId) -> Result<()> {
        let (session, tab) = self.place(pane).context("no such pane")?;
        self.active_session = session;
        self.session_mut(session).context("no such session")?.active_tab = tab;
        let tab = self.tab_mut(tab).context("no such tab")?;
        tab.active_pane = pane;
        tab.zoomed = tab.zoomed.filter(|zoomed| *zoomed == pane);
        Ok(())
    }

    /// Lets a pane fill its tab, or gives it its size back.
    pub fn zoom(&mut self, pane: PaneId) -> Result<()> {
        let tab = self.tab_of(pane)?;
        tab.zoomed = if tab.zoomed == Some(pane) { None } else { Some(pane) };
        tab.active_pane = pane;
        Ok(())
    }

    /// Puts a pane that is in no tab yet beside another one.
    pub fn put_beside(&mut self, target: PaneId, side: Side, pane: PaneId) -> Result<&mut Tab> {
        let tab = self.tab_of(target)?;
        tab.layout.insert(target, side, pane);
        tab.zoomed = None;
        Ok(tab)
    }

    /// Puts a pane that is in no tab yet beside everything in the tab of another one.
    pub fn put_at_edge(&mut self, target: PaneId, side: Side, pane: PaneId) -> Result<&mut Tab> {
        let tab = self.tab_of(target)?;
        tab.layout.insert_at_edge(side, pane);
        tab.zoomed = None;
        Ok(tab)
    }

    /// Moves a pane beside another one, in whichever tab that is.
    pub fn move_pane(&mut self, pane: PaneId, target: PaneId, side: Side) -> Result<()> {
        ensure!(pane != target, "a pane cannot move beside itself");
        self.place(pane).and(self.place(target)).context("no such pane")?;
        self.take_out(pane);
        self.put_beside(target, side, pane)?;
        self.focus(pane)
    }

    pub fn swap_panes(&mut self, a: PaneId, b: PaneId) -> Result<()> {
        let tab = self.tab_of(a)?;
        ensure!(tab.layout.contains(b), "the panes are in different tabs");
        tab.layout.swap(a, b);
        Ok(())
    }

    /// Moves a pane to a tab of its own, after the one it was in.
    pub fn pane_to_tab(&mut self, pane: PaneId) -> Result<()> {
        let (session, tab) = self.place(pane).context("no such pane")?;
        if matches!(self.tab_of(pane)?.layout, Layout::Pane(_)) {
            return Ok(());
        }
        self.take_out(pane);
        let own = self.add_tab(session, Some(tab), None, pane)?;
        self.session_mut(session).context("no such session")?.active_tab = own;
        Ok(())
    }

    /// Takes a pane out of its tab, and closes the tab and its session when it was their last.
    pub fn take_out(&mut self, pane: PaneId) {
        let Some((_, id)) = self.place(pane) else { return };
        let Some(tab) = self.tab_mut(id) else { return };
        // The pane that takes the focus is the one that takes the space.
        let next = [Side::Left, Side::Up, Side::Right, Side::Down]
            .into_iter()
            .find_map(|side| tab.layout.neighbour(pane, side));
        let Some(layout) = tab.layout.clone().remove(pane) else { return self.remove_tab(id) };
        if tab.active_pane == pane {
            tab.active_pane = next.unwrap_or_else(|| layout.panes()[0]);
        }
        tab.zoomed = tab.zoomed.filter(|zoomed| *zoomed != pane);
        tab.layout = layout;
    }

    /// Adds a tab that shows one pane, after another tab or at the end.
    pub fn add_tab(
        &mut self,
        session: SessionId,
        after: Option<TabId>,
        name: Option<String>,
        pane: PaneId,
    ) -> Result<TabId> {
        let id = self.next_id();
        let session = self.session_mut(session).context("no such session")?;
        let before = session.tabs.iter().position(|tab| Some(tab.id) == after);
        let at = before.map_or(session.tabs.len(), |index| index + 1);
        session.tabs.insert(at, Tab { id, name, layout: Layout::Pane(pane), active_pane: pane, zoomed: None });
        if session.tabs.len() == 1 {
            session.active_tab = id;
        }
        Ok(id)
    }

    /// Removes a tab, and its session with its last one.
    pub fn remove_tab(&mut self, id: TabId) {
        if let Some((session, _)) = self.take_tab(id) {
            self.close_if_empty(session);
        }
    }

    /// Moves a tab to another place, also in another session.
    pub fn move_tab(&mut self, id: TabId, index: usize, to: Option<SessionId>) -> Result<()> {
        ensure!(to.is_none_or(|to| self.session(to).is_some()), "no such session");
        let was_active = self.sessions.iter().any(|session| session.active_tab == id);
        let (from, tab) = self.take_tab(id).context("no such tab")?;
        let to = to.unwrap_or(from);
        let session = self.session_mut(to).context("no such session")?;
        session.tabs.insert(index.min(session.tabs.len()), tab);
        if was_active || from != to {
            session.active_tab = id;
        }
        if from != to {
            self.active_session = to;
            self.close_if_empty(from);
        }
        Ok(())
    }

    pub fn move_session(&mut self, id: SessionId, index: usize) -> Result<()> {
        let from = self.sessions.iter().position(|session| session.id == id).context("no such session")?;
        let session = self.sessions.remove(from);
        self.sessions.insert(index.min(self.sessions.len()), session);
        Ok(())
    }

    pub fn remove_session(&mut self, id: SessionId) {
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else { return };
        self.sessions.remove(index);
        if self.active_session == id {
            let next = self.sessions.get(index).or(self.sessions.last());
            self.active_session = next.map_or(0, |session| session.id);
        }
    }

    fn tab_of(&mut self, pane: PaneId) -> Result<&mut Tab> {
        let (_, tab) = self.place(pane).context("no such pane")?;
        self.tab_mut(tab).context("no such tab")
    }

    /// Takes a tab out of its session, which stays although it may be empty now.
    fn take_tab(&mut self, id: TabId) -> Option<(SessionId, Tab)> {
        self.sessions.iter_mut().find_map(|session| {
            let index = session.tabs.iter().position(|tab| tab.id == id)?;
            let tab = session.tabs.remove(index);
            if session.active_tab == id {
                let next = session.tabs.get(index).or(session.tabs.last());
                session.active_tab = next.map_or(0, |tab| tab.id);
            }
            Some((session.id, tab))
        })
    }

    pub fn close_if_empty(&mut self, session: SessionId) {
        if self.session(session).is_some_and(|session| session.tabs.is_empty()) {
            self.remove_session(session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    /// Two sessions: 1 with the tabs 11, of the panes 101 beside 102, and 12, and 2 with the tab 21.
    fn state() -> State {
        let session =
            |id| Session { id, name: String::new(), root: "/".into(), tabs: Vec::new(), active_tab: 0, branch: None };
        let mut state = State { sessions: vec![session(1), session(2)], active_session: 1, ..State::default() };
        for (session, tab, pane) in [(1, 11, 101), (1, 12, 120), (2, 21, 210)] {
            state.last_id = tab - 1;
            state.add_tab(session, None, None, pane).unwrap();
        }
        state.put_beside(101, Side::Right, 102).unwrap();
        state.last_id = 1000;
        state
    }

    fn tabs(state: &State, session: SessionId) -> Vec<TabId> {
        state.session(session).map(|session| session.tabs.iter().map(|tab| tab.id).collect()).unwrap_or_default()
    }

    #[test]
    fn a_tab_that_leaves_takes_the_user_along_and_closes_a_session_it_empties() {
        let mut state = state();
        state.move_tab(12, 0, None).unwrap();
        assert_eq!((tabs(&state, 1), state.session(1).unwrap().active_tab), (vec![12, 11], 11));
        state.move_tab(21, 1, Some(1)).unwrap();
        assert_eq!((tabs(&state, 1), state.focused()), (vec![12, 21, 11], Some(210)));
        assert!(state.session(2).is_none());
        assert!(state.move_tab(12, 0, Some(2)).is_err());
        assert_eq!(tabs(&state, 1), [12, 21, 11]);
    }

    #[test]
    fn a_pane_that_leaves_gives_its_place_and_the_focus_to_its_neighbour() {
        let mut state = state();
        state.focus(102).unwrap();
        state.zoom(102).unwrap();
        state.pane_to_tab(102).unwrap();
        assert_eq!((tabs(&state, 1), state.focused()), (vec![11, 1001, 12], Some(102)));
        assert_eq!((state.tab(11).unwrap().active_pane, state.tab(11).unwrap().zoomed), (101, None));

        state.move_pane(210, 101, Side::Down).unwrap();
        assert_eq!(state.tab(11).unwrap().layout.panes(), [101, 210]);
        assert!(state.session(2).is_none());
        assert!(state.move_pane(101, 7, Side::Left).is_err());
        assert_eq!(state.tab(11).unwrap().layout.panes(), [101, 210]);
    }
}
