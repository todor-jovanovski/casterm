//! Closing panes, tabs and sessions. Only terminals at rest go at once. For anything else the user says first that they
//! mean it, since a key or a × that is hit by accident would end an agent.

use casterm_proto::{Agent, AgentState, Pane, PaneContent, PaneId, Request};
use gpui_kit::*;

use super::agents;
use super::hub::{ask, fail, request, state};
use super::windows;
use super::workspace::Workspace;
use crate::panes;

/// A pane that is about to close.
struct Closing<'a> {
    pane: &'a Pane,
    /// The program that runs in it.
    runs: Option<String>,
    /// How many files an editor has open besides the one it is named by.
    other_files: usize,
}

/// What closes, for the question that is asked before.
enum Closes {
    Pane,
    Tab,
    Session(String),
}

impl Workspace {
    /// Closes a tab, or what this window has of a session, once the user means it.
    pub fn close(&self, closing: Request, cx: &mut Context<Self>) {
        let state = state(cx);
        match closing {
            Request::Close { pane: Some(pane) } => close_pane(pane, cx),
            Request::CloseTab { tab } => {
                let panes = state.tab(tab).map(|tab| tab.layout.panes()).unwrap_or_default();
                once_meant(Closes::Tab, panes, vec![closing], cx);
            }
            Request::CloseSession { session } => {
                let Some(session) = state.session(session) else { return };
                let (panes, tabs) = (self.panes(session, cx), self.tabs(session, cx));
                let is_whole = tabs.len() == session.tabs.len();
                let tabs = tabs.into_iter().map(|tab| Request::CloseTab { tab: tab.id });
                let closing = if is_whole { vec![closing] } else { tabs.collect() };
                once_meant(Closes::Session(session.name.clone()), panes, closing, cx);
            }
            _ => {}
        }
    }
}

/// Closes a pane once the user means it.
pub fn close_pane(pane: PaneId, cx: &mut App) {
    once_meant(Closes::Pane, vec![pane], vec![Request::Close { pane: Some(pane) }], cx);
}

/// Closes some panes: at once if they are terminals at rest, or else once the user has said so, and what becomes of text
/// in them that cannot be saved.
fn once_meant(closes: Closes, panes: Vec<PaneId>, closing: Vec<Request>, cx: &mut App) {
    // The daemon looks now, as what it said last may be from before a program started.
    let running = ask(Request::Running { panes: panes.clone() }, cx);
    cx.spawn(async move |cx| {
        let running = running.await.and_then(|it| serde_json::from_value(it).map_err(|error| error.to_string()));
        cx.update(|cx| match running {
            Ok(running) => close_with(closes, panes, running, closing, cx),
            Err(error) => fail(error, cx),
        });
    })
    .detach();
}

/// Closes some panes with what runs in each.
fn close_with(closes: Closes, panes: Vec<PaneId>, running: Vec<Option<String>>, closing: Vec<Request>, cx: &mut App) {
    let known = state(cx);
    let there = panes.iter().zip(running).filter_map(|(id, runs)| {
        Some(Closing { pane: known.panes.get(id)?, runs, other_files: windows::other_files(*id, cx) })
    });
    let question = question(&closes, &there.collect::<Vec<_>>());
    let going = panes.clone();
    let close = move |cx: &mut App| {
        // They may have ended while the user was asked.
        let known = state(cx);
        if panes.iter().any(|pane| known.panes.contains_key(pane)) {
            closing.into_iter().for_each(|closing| request(closing, cx));
        }
    };
    let close = move |cx: &mut App| windows::once_settled(move |pane| going.contains(&pane), close, cx);
    match question {
        Some((question, detail)) => windows::once_agreed(question, detail, &["Close"], close, cx),
        None => close(cx),
    }
}

/// What the user is asked before some panes close, and what it is about. Nothing where all of them are terminals at rest.
fn question(closes: &Closes, panes: &[Closing]) -> Option<(String, String)> {
    let (mut at_work, mut ending, mut others) = (Vec::new(), Vec::new(), Vec::new());
    let is_at_work = |agent: &Agent| matches!(agent.state, AgentState::Working | AgentState::Blocked);
    for Closing { pane, runs, other_files } in panes {
        match (&pane.agent, runs) {
            (Some(agent), _) if is_at_work(agent) => at_work.push(agents::name(agent).to_string()),
            (Some(agent), _) => ending.push(agents::name(agent).to_string()),
            (None, Some(program)) => ending.push(program.clone()),
            (None, None) if matches!(pane.content, PaneContent::Terminal { .. }) => {}
            (None, None) => {
                others.push(panes::name(pane).to_string());
                match other_files {
                    0 => {}
                    1 => others.push("another file".into()),
                    more => others.push(format!("{more} other files")),
                }
            }
        }
    }
    let first = at_work.first().or(ending.first()).or(others.first())?;
    let question = match (closes, panes) {
        (Closes::Session(name), _) => format!("Close the session {name}?"),
        (_, [Closing { pane: Pane { agent: None, .. }, runs: Some(program), .. }]) => {
            format!("Close the terminal that runs {program}?")
        }
        (_, [Closing { other_files: more @ 1.., .. }]) => format!("Close the editor with {} files?", more + 1),
        (_, [_]) => format!("Close {first}?"),
        _ => "Close this tab with everything in it?".into(),
    };
    let mut says = Vec::new();
    if !at_work.is_empty() {
        says.push(said(
            &at_work,
            "is in the middle of its work, which ends.",
            "are in the middle of their work, which ends.",
        ));
    }
    if !ending.is_empty() {
        says.push(said(&ending, "ends with it.", "end with it."));
    }
    let proposes = panes.iter().any(|it| matches!(it.pane.content, PaneContent::Proposal { .. }));
    match others.len() {
        _ if proposes => says.push("The agent hears that you closed its edit.".into()),
        0 => {}
        _ if !says.is_empty() => says.push(said(&others, "closes too.", "close too.")),
        1 => says.push("Nothing runs in it, and you can open it again.".into()),
        _ => says.push(said(&others, "", "close. Nothing runs in them, and you can open them again.")),
    }
    Some((question, says.join(" ")))
}

/// Something that is said of one or of many by their names, of which a few are enough.
fn said(names: &[String], of_one: &str, of_many: &str) -> String {
    const MOST: usize = 4;
    let (last, before) = match names {
        [] => return String::new(),
        [name] => return format!("{name} {of_one}"),
        names if names.len() > MOST => (format!("{} more", names.len() - MOST), &names[..MOST]),
        [before @ .., last] => (last.clone(), before),
    };
    format!("{} and {last} {of_many}", before.join(", "))
}

#[cfg(test)]
mod tests {
    use casterm_proto::{Agent, AgentState, Pane, PaneContent};

    use super::{Closes, Closing, question};

    fn pane(content: PaneContent, title: &str, agent: Option<AgentState>) -> Pane {
        let agent = agent.map(|state| Agent {
            name: "claude".into(),
            state,
            message: None,
            ask: None,
            progress: None,
            since: 0,
            resume: None,
        });
        Pane { id: 1, content, title: title.into(), cwd: "/".into(), agent, exited: None }
    }

    fn terminal(agent: Option<AgentState>) -> Pane {
        let content = PaneContent::Terminal { command: Vec::new(), run: None, env: Default::default() };
        pane(content, "~/project", agent)
    }

    fn at(pane: &Pane, runs: Option<String>, other_files: usize) -> Closing<'_> {
        Closing { pane, runs, other_files }
    }

    #[test]
    fn an_editor_is_asked_about_with_all_its_files() {
        let editor = pane(PaneContent::Editor { path: "/main.rs".into() }, "main.rs", None);
        let asked = |closes, panes: &[Closing]| question(&closes, panes).unwrap();
        assert_eq!(asked(Closes::Pane, &[at(&editor, None, 0)]).0, "Close main.rs?");
        let (question, detail) = asked(Closes::Pane, &[at(&editor, None, 2)]);
        assert_eq!(question, "Close the editor with 3 files?");
        assert_eq!(detail, "main.rs and 2 other files close. Nothing runs in them, and you can open them again.");
        let works = terminal(Some(AgentState::Working));
        let (_, detail) = asked(Closes::Tab, &[at(&works, None, 0), at(&editor, None, 1)]);
        assert!(detail.ends_with("which ends. main.rs and another file close too."), "{detail}");
    }

    #[test]
    fn only_terminals_at_rest_close_without_a_question() {
        let rests = terminal(None);
        let question = |closes: Closes, panes: &[(&Pane, Option<&str>)]| {
            let closing = panes.iter().map(|(pane, runs)| at(pane, runs.map(Into::into), 0));
            question(&closes, &closing.collect::<Vec<_>>())
        };
        assert_eq!(question(Closes::Pane, &[(&rests, None)]), None);
        assert_eq!(question(Closes::Session("casterm".into()), &[(&rests, None), (&rests, None)]), None);

        let (idle, works) = (terminal(Some(AgentState::Idle)), terminal(Some(AgentState::Working)));
        let git = pane(PaneContent::Git, "git", None);
        let asked = |closes, panes: &[_]| question(closes, panes).unwrap();
        assert_eq!(
            asked(Closes::Pane, &[(&idle, Some("node"))]),
            ("Close Claude?".into(), "Claude ends with it.".into())
        );
        assert_eq!(asked(Closes::Pane, &[(&rests, Some("cargo"))]).0, "Close the terminal that runs cargo?");
        assert_eq!(asked(Closes::Tab, &[(&git, None)]).0, "Close Git?");
        let all = [(&works, Some("node")), (&rests, Some("cargo")), (&rests, None), (&git, None)];
        let (question, detail) = asked(Closes::Tab, &all);
        assert_eq!(question, "Close this tab with everything in it?");
        assert_eq!(detail, "Claude is in the middle of its work, which ends. cargo ends with it. Git closes too.");
        assert_eq!(asked(Closes::Session("casterm".into()), &all).0, "Close the session casterm?");
    }

    #[test]
    fn many_are_named_by_a_few() {
        let names = |count: usize| (1..=count).map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(super::said(&names(1), "ends", "end"), "1 ends");
        assert_eq!(super::said(&names(3), "ends", "end"), "1, 2 and 3 end");
        assert_eq!(super::said(&names(7), "ends", "end"), "1, 2, 3, 4 and 3 more end");
    }
}
