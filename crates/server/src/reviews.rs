//! What agents show the user before or after they change it: edits to accept or reject, and changes to look through and
//! revert.

use std::path::PathBuf;

use anyhow::{Context, Result};
use casterm_git::Repo;
use casterm_proto::request::NewReview;
use casterm_proto::{PaneContent, PaneId, Revert};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::core::{Answer, Core};

/// An edit that waits for the user.
pub(crate) struct Proposal {
    /// Takes their word on it; without one, it goes with the pane.
    decision: oneshot::Sender<Value>,
    /// The pane it came from.
    beside: Option<PaneId>,
}

const MOST_REVERTS: usize = 500;

/// A commit as people read it: by its name, or by the start of its hash.
fn short(commit: &str) -> &str {
    let is_hash = commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
    if is_hash { &commit[..10] } else { commit }
}

/// What an agent's conversation goes by: its own name for it, or its pane.
fn conversation(name: Option<String>, pane: Option<PaneId>) -> String {
    name.or_else(|| pane.map(|pane| pane.to_string())).unwrap_or_default()
}

impl Core {
    /// Opens a review beside a pane, in the place of the one that is there.
    pub(crate) fn review(&self, review: NewReview) -> impl Future<Output = Result<Value>> + Send + use<> {
        let (core, folder) = (self.messages.clone(), self.folder(review.cwd, review.pane));
        let NewReview { base, to, title, conversation: name, pane, .. } = review;
        async move {
            let read = move || {
                let repo = Repo::at(&folder)?;
                let title = title.unwrap_or_else(|| match &to {
                    Some(to) => format!("{} to {}", short(&base), short(to)),
                    None => format!("since {}", short(&base)),
                });
                let (base, to) = (repo.start_of(&base)?, to.map(|to| repo.start_of(&to)).transpose()?);
                let content = PaneContent::Review { base, to, conversation: conversation(name, pane) };
                anyhow::Ok((content, title, repo.root))
            };
            let (content, title, root) = tokio::task::spawn_blocking(read).await??;
            let pane = Self::then(&core, move |core| core.show_beside(pane, content, title, root)).await??;
            Ok(json!({ "pane": pane }))
        }
    }

    /// Shows an edit beside a pane until the user decides on it, or whoever asks goes away.
    pub(crate) fn propose(&mut self, path: PathBuf, text: PathBuf, beside: Option<PaneId>, mut answer: Answer) {
        let title = format!("edit to {}", path.file_name().unwrap_or_default().to_string_lossy());
        let folder = self.folder(None, beside);
        let content = PaneContent::Proposal { path, text };
        let pane = match self.show_beside(beside, content, title, folder) {
            Ok(pane) => pane,
            Err(error) => return drop(answer.send(Err(format!("{error:#}")))),
        };
        let (decision, decided) = oneshot::channel();
        self.proposals.insert(pane, Proposal { decision, beside });
        let core = self.messages.clone();
        self.runtime.spawn(async move {
            tokio::select! {
                decision = decided => {
                    let text = "The user closed the edit without a word on it.";
                    let closed = json!({ "accepted": false, "closed": true, "reason": "", "text": text });
                    let _ = answer.send(Ok(decision.unwrap_or(closed)));
                }
                () = answer.closed() => drop(Self::then(&core, move |core| core.end_proposal(pane)).await),
            }
        });
    }

    pub(crate) fn decide(&mut self, pane: PaneId, accepted: bool, reason: &str) -> Result<()> {
        let proposal = self.end_proposal(pane).context("nobody waits for an answer to this edit any more")?;
        let text = match (accepted, reason) {
            (true, _) => "The user accepted the edit, as its file has it now.".to_owned(),
            (false, "") => "The user rejected the edit.".to_owned(),
            (false, reason) => format!("The user rejected the edit and said: {reason}"),
        };
        let _ = proposal.decision.send(json!({ "accepted": accepted, "reason": reason, "text": text }));
        Ok(())
    }

    /// Closes an edit's pane, from which the user goes back to where it came from.
    fn end_proposal(&mut self, pane: PaneId) -> Option<Proposal> {
        let proposal = self.proposals.remove(&pane)?;
        let was_in_it = self.state.focused() == Some(pane);
        self.close_pane(pane);
        if let Some(beside) = proposal.beside.filter(|_| was_in_it) {
            let _ = self.state.focus(beside);
        }
        Some(proposal)
    }

    /// Keeps what the user reverted in a review for its agent, or forgets what they undid.
    pub(crate) fn note_revert(
        &mut self,
        pane: PaneId,
        path: String,
        changes: Option<usize>,
        undone: bool,
    ) -> Result<()> {
        let pane = self.state.panes.get(&pane).context("no such pane")?;
        let PaneContent::Review { conversation, .. } = &pane.content else { return Ok(()) };
        let revert = Revert { conversation: conversation.clone(), review: pane.title.clone(), path, changes };
        let known = &mut self.state.reverted;
        if !undone {
            known.push(revert);
            // Not every agent asks.
            known.drain(..known.len().saturating_sub(MOST_REVERTS));
        } else if let Some(at) = known.iter().rposition(|known| *known == revert) {
            known.remove(at);
        }
        self.changed();
        Ok(())
    }

    /// What the user reverted in the reviews of a conversation since this was last asked.
    pub(crate) fn take_reverted(&mut self, name: Option<String>, pane: Option<PaneId>) -> Value {
        let conversation = conversation(name, pane);
        let reverted = self.state.reverted.extract_if(.., |revert| revert.conversation == conversation);
        let reverted = by_file(reverted.collect());
        if reverted.is_empty() {
            return json!({ "reverted": [], "text": "The user reverted nothing since you last asked." });
        }
        self.changed();
        let lines: Vec<String> = reverted.iter().map(|revert| format!("{revert} ({})", revert.review)).collect();
        json!({ "reverted": reverted, "text": format!("The user reverted:\n{}", lines.join("\n")) })
    }
}

/// What was reverted of each file in a review, together.
fn by_file(reverted: Vec<Revert>) -> Vec<Revert> {
    let mut files: Vec<Revert> = Vec::new();
    for revert in reverted {
        match files.iter_mut().find(|file| (&file.review, &file.path) == (&revert.review, &revert.path)) {
            Some(file) => file.changes = file.changes.zip(revert.changes).map(|(some, more)| some + more),
            None => files.push(revert),
        }
    }
    files
}
