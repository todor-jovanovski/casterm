//! Where the user is in each editor pane, for the agents beside them.

use casterm_proto::{Event, Location, PaneId};

use crate::core::Core;

/// What each editor pane is at, the one the user was in last at the end.
#[derive(Default)]
pub(crate) struct Locations(Vec<(PaneId, Location)>);

impl Locations {
    fn put(&mut self, pane: PaneId, location: Location) {
        match self.0.iter_mut().find(|(known, _)| *known == pane) {
            Some((_, known)) => *known = location,
            // The user may never have been in it.
            None => self.0.insert(0, (pane, location)),
        }
    }

    pub fn forget(&mut self, pane: PaneId) {
        self.0.retain(|(known, _)| *known != pane);
    }

    fn visited(&mut self, pane: PaneId) {
        if let Some(index) = self.0.iter().position(|(known, _)| *known == pane) {
            self.0[index..].rotate_left(1);
        }
    }
}

impl Core {
    pub(crate) fn editing(&mut self, pane: PaneId, location: Location) {
        if self.state.panes.contains_key(&pane) {
            self.locations.put(pane, location);
            self.tell_locations();
        }
    }

    /// Where the user is in the editor of a pane's session: in the one they were in last.
    pub(crate) fn location(&self, pane: Option<PaneId>) -> Option<&Location> {
        let session = self.state.session(self.session_for(None, pane)?)?;
        let own = session.panes();
        self.locations.0.iter().rev().find(|(pane, _)| own.contains(pane)).map(|(_, location)| location)
    }

    /// Tells the agents that listen where the user is now, when that is somewhere else.
    pub(crate) fn tell_locations(&mut self) {
        if let Some(pane) = self.state.focused() {
            self.locations.visited(pane);
        }
        let mut subscribers = std::mem::take(&mut self.subscribers);
        subscribers.retain_mut(|subscriber| {
            let Some(agent) = &mut subscriber.agent else { return true };
            let location = self.state.panes.get(&agent.pane).and_then(|_| self.location(Some(agent.pane)));
            if agent.told.as_ref().is_some_and(|told| told.as_ref() == location) {
                return true;
            }
            agent.told = Some(location.cloned());
            subscriber.events.send(Event::Location(location.cloned())).is_ok()
        });
        self.subscribers = subscribers;
    }
}
