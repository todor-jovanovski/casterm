//! What is open, as an agent reads it.

use casterm_proto::{AgentState, Pane, PaneContent, PaneId, Session, paths};

use crate::core::Core;

impl Core {
    /// The tabs and panes of a pane's session, and what other sessions there are, or their panes too.
    pub(crate) fn overview(&self, near: Option<PaneId>, all: bool) -> String {
        let own = self.session_for(None, near);
        let (mut own, others): (Vec<&Session>, Vec<&Session>) =
            self.state.sessions.iter().partition(|session| Some(session.id) == own);
        let mut parts = Vec::new();
        if all {
            own.extend(&others);
        }
        parts.extend(own.into_iter().map(|session| self.outline(session, near)));
        if !all && !others.is_empty() {
            let named = others.iter().map(|session| format!("  {} in {}", session.name, paths::short(&session.root)));
            parts.push(format!("Other sessions, whose panes `all` shows:\n{}", named.collect::<Vec<_>>().join("\n")));
        }
        if parts.is_empty() { "Nothing is open".into() } else { parts.join("\n\n") }
    }

    fn outline(&self, session: &Session, near: Option<PaneId>) -> String {
        let branch = session.branch.as_ref().map(|branch| format!(", on {branch}")).unwrap_or_default();
        let mut lines = vec![format!("{} in {}{branch}", session.name, paths::short(&session.root))];
        let user = self.state.focused();
        for tab in &session.tabs {
            let name = tab.name.as_ref().map(|name| format!(" \"{name}\"")).unwrap_or_default();
            lines.push(format!("  tab {}{name}", tab.id));
            for id in tab.layout.panes() {
                let Some(pane) = self.state.panes.get(&id) else { continue };
                let whose = match (Some(id) == near, Some(id) == user) {
                    (true, true) => " (yours, where the user is)",
                    (true, false) => " (yours)",
                    (false, true) => " (where the user is)",
                    (false, false) => "",
                };
                lines.push(format!("    pane {id}: {}{whose}", shows(pane)));
            }
        }
        lines.join("\n")
    }
}

/// What a pane shows, and what goes on in it.
fn shows(pane: &Pane) -> String {
    if let Some(agent) = &pane.agent {
        let does = match agent.state {
            AgentState::Working => "is working",
            AgentState::Blocked => "asks the user",
            AgentState::Done => "is done",
            AgentState::Failed => "failed",
            AgentState::Idle => "is idle",
        };
        let says = agent.message.as_ref().map(|says| format!(": {says}")).unwrap_or_default();
        return format!("the agent {} {does}{says}", agent.name);
    }
    let kind = pane.content.kind().name();
    let ended = pane.exited.map(|code| format!(", ended with exit code {code}")).unwrap_or_default();
    match &pane.content {
        PaneContent::Terminal { run: Some(run), .. } => format!("the run {run}{ended}"),
        PaneContent::Terminal { .. } => format!("terminal \"{}\"{ended}", pane.title),
        PaneContent::Browser { url } => format!("browser \"{}\" at {url}", pane.title),
        content => match content.path() {
            Some(path) => format!("{kind} of {}", paths::short(path)),
            None => kind,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_is_told_by_what_it_shows() {
        let pane =
            |content| Pane { id: 1, content, title: "zsh".into(), cwd: "/".into(), agent: None, exited: Some(1) };
        let run = PaneContent::Terminal { command: Vec::new(), run: Some("npm:dev".into()), env: Default::default() };
        assert_eq!(shows(&pane(run)), "the run npm:dev, ended with exit code 1");
        assert_eq!(shows(&pane(PaneContent::Git)), "git");
        assert_eq!(shows(&pane(PaneContent::Editor { path: "/a/b.rs".into() })), "editor of /a/b.rs");
    }
}
