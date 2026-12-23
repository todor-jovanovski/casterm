//! The sessions, tabs and panes the daemon holds and every window shows. How they change is in [`crate::arrange`].

use std::collections::BTreeMap;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::request::Kind;
use crate::{Agent, AgentState, Layout, Revert};

pub type SessionId = u64;
pub type TabId = u64;
pub type PaneId = u64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct State {
    pub sessions: Vec<Session>,
    /// Every pane, by its id; written as a list, since each pane carries its id.
    #[serde(with = "pane_list")]
    #[schemars(with = "Vec<Pane>")]
    pub panes: BTreeMap<PaneId, Pane>,
    pub active_session: SessionId,
    /// The last id given out; sessions, tabs and panes share one count, so an id names one thing.
    pub last_id: u64,
    /// What the user reverted in reviews that their agents have not been told of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reverted: Vec<Revert>,
}

mod pane_list {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer};

    use super::{Pane, PaneId};

    pub fn serialize<S: Serializer>(panes: &BTreeMap<PaneId, Pane>, to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(panes.values())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<BTreeMap<PaneId, Pane>, D::Error> {
        Ok(Vec::<Pane>::deserialize(from)?.into_iter().map(|pane| (pane.id, pane)).collect())
    }
}

/// A project's folder and the tabs open for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Session {
    pub id: SessionId,
    pub name: String,
    pub root: PathBuf,
    pub tabs: Vec<Tab>,
    pub active_tab: TabId,
    /// The checkout's branch, when the folder is in a git repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Tab {
    pub id: TabId,
    /// The name the user gave it; otherwise its active pane names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub layout: Layout,
    pub active_pane: PaneId,
    /// The pane that fills the tab for now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoomed: Option<PaneId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Pane {
    pub id: PaneId,
    pub content: PaneContent,
    pub title: String,
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    /// The exit code of a terminal's program that ended while its pane stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<i32>,
}

/// What a pane shows. The daemon runs terminals; the window draws the rest from files and addresses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PaneContent {
    Terminal {
        /// The program and its arguments; the user's shell when empty.
        #[serde(default)]
        command: Vec<String>,
        /// The run configuration it runs, which names it and restarts it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// Variables its program gets besides the user's.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        env: BTreeMap<String, String>,
    },
    Editor {
        path: PathBuf,
    },
    Files,
    Git,
    Browser {
        url: String,
    },
    Board {
        path: PathBuf,
    },
    Notes {
        path: PathBuf,
    },
    Canvas {
        path: PathBuf,
    },
    Debug,
    /// What changed since a commit, for the user to look through and revert.
    Review {
        base: String,
        /// The commit it ends at; the files as they are now without one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
        /// The conversation whose agent is told what the user reverts.
        conversation: String,
    },
    /// An edit an agent proposes, which waits for the user.
    Proposal {
        path: PathBuf,
        /// The file that holds the text it would have.
        text: PathBuf,
    },
}

impl PaneContent {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Terminal { .. } => Kind::Terminal,
            Self::Editor { .. } => Kind::Editor,
            Self::Files => Kind::Files,
            Self::Git => Kind::Git,
            Self::Browser { .. } => Kind::Browser,
            Self::Board { .. } => Kind::Board,
            Self::Notes { .. } => Kind::Notes,
            Self::Canvas { .. } => Kind::Canvas,
            Self::Debug => Kind::Debug,
            Self::Review { .. } => Kind::Review,
            Self::Proposal { .. } => Kind::Proposal,
        }
    }

    /// The file the pane shows, for finding a pane that already has it open.
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            Self::Editor { path } | Self::Board { path } | Self::Notes { path } | Self::Canvas { path } => Some(path),
            _ => None,
        }
    }

    /// The name of the run configuration a terminal runs.
    pub fn run(&self) -> Option<&str> {
        match self {
            Self::Terminal { run, .. } => run.as_deref(),
            _ => None,
        }
    }

    /// Whether it is a terminal at a shell, rather than one that runs a command.
    pub fn is_shell(&self) -> bool {
        matches!(self, Self::Terminal { command, .. } if command.is_empty())
    }
}

impl Pane {
    pub fn agent_state(&self) -> Option<AgentState> {
        self.agent.as_ref().map(|agent| agent.state)
    }
}

impl State {
    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    pub fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    pub fn active(&self) -> Option<&Session> {
        self.session(self.active_session).or_else(|| self.sessions.first())
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.sessions.iter().flat_map(|session| &session.tabs).find(|tab| tab.id == id)
    }

    pub fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.sessions.iter_mut().flat_map(|session| &mut session.tabs).find(|tab| tab.id == id)
    }

    /// The session and tab that hold a pane.
    pub fn place(&self, pane: PaneId) -> Option<(SessionId, TabId)> {
        self.sessions.iter().find_map(|session| {
            session.tabs.iter().find(|tab| tab.layout.contains(pane)).map(|tab| (session.id, tab.id))
        })
    }

    /// The pane the user is in.
    pub fn focused(&self) -> Option<PaneId> {
        let session = self.active()?;
        session.tab(session.active_tab).map(|tab| tab.active_pane)
    }

    /// The panes whose agents want the user, the most urgent first and then the longest waiting.
    pub fn waiting(&self) -> Vec<PaneId> {
        let mut waiting: Vec<(&Pane, &Agent)> = self
            .panes
            .values()
            .filter_map(|pane| pane.agent.as_ref().map(|agent| (pane, agent)))
            .filter(|(_, agent)| agent.state.wants_user())
            .collect();
        waiting.sort_by_key(|(_, agent)| (std::cmp::Reverse(agent.state.urgency()), agent.since));
        waiting.into_iter().map(|(pane, _)| pane.id).collect()
    }

    /// The most urgent state among some panes' agents, or none where no pane has one.
    pub fn urgency(&self, panes: &[PaneId]) -> Option<AgentState> {
        panes.iter().filter_map(|id| self.panes.get(id)?.agent_state()).max_by_key(|state| state.urgency())
    }

    /// Whether any agent works.
    pub fn is_busy(&self) -> bool {
        self.panes.values().any(|pane| pane.agent_state() == Some(AgentState::Working))
    }

    /// The agent nearest to a pane: in its tab, or else in its session.
    pub fn agent_near(&self, pane: PaneId) -> Option<PaneId> {
        let (session, tab) = self.place(pane)?;
        let beside = self.tab(tab)?.layout.panes();
        beside.into_iter().chain(self.session(session)?.panes()).find(|id| self.panes[id].agent.is_some())
    }
}

impl Session {
    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn panes(&self) -> Vec<PaneId> {
        self.tabs.iter().flat_map(|tab| tab.layout.panes()).collect()
    }
}
