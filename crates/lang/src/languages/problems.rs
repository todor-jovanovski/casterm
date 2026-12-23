//! What is wrong with a file, which servers have three ways to say: some are asked, some tell of every text they get,
//! and TypeScript's tells only of a file whose problems changed.

use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::server::{Server, path_of, uri};
use crate::wire::lock;

/// What a server said is wrong with a file, as LSP describes it.
#[derive(Default)]
pub struct Found {
    asked: Vec<Value>,
    /// What it told on its own, which may be beside what it was asked, as what a build found is.
    told: Vec<Value>,
    told_at: Option<Instant>,
}

impl Found {
    pub fn all(&self) -> Vec<Value> {
        [self.asked.clone(), self.told.clone()].concat()
    }
}

/// How long a server may take to tell what is wrong with a text.
const TOLD_WITHIN: Duration = Duration::from_secs(8);
/// How long it tells nothing new once it told everything, which it often does in parts.
const SETTLED: Duration = Duration::from_millis(500);

impl Server {
    /// The problems in a file's present text, and whether the server is known to have looked at it.
    pub async fn problems(&self, path: &Path) -> Result<(Vec<Value>, bool)> {
        if self.has_ended() {
            bail!(self.end_error());
        }
        if self.name == "vtsls" {
            return Ok((self.ask_typescript(path).await?, true));
        }
        if !self.is_asked_for_problems() {
            let looked = self.told_everything(path).await;
            return Ok((self.found.borrow().get(path).map(|found| found.told.clone()).unwrap_or_default(), looked));
        }
        let mut problems = self.ask_for_problems(path).await?;
        let text_at = self.document(path, |document| document.told);
        if let Some(found) = self.found.borrow().get(path).filter(|found| found.told_at >= text_at) {
            problems.extend(found.told.clone());
        }
        Ok((problems, true))
    }

    pub(super) async fn ask_for_problems(&self, path: &Path) -> Result<Vec<Value>> {
        let report = self.ask("textDocument/diagnostic", json!({ "textDocument": { "uri": uri(path) } })).await?;
        let problems = report["items"].as_array().cloned().unwrap_or_default();
        self.find(path, |found| found.asked.clone_from(&problems));
        Ok(problems)
    }

    /// Asks TypeScript itself, by the command that vtsls has for it.
    async fn ask_typescript(&self, path: &Path) -> Result<Vec<Value>> {
        let mut problems = Vec::new();
        for check in ["syntacticDiagnosticsSync", "semanticDiagnosticsSync"] {
            let command = json!({ "command": "typescript.tsserverRequest", "arguments": [check, { "file": path }] });
            let answer = self.ask("workspace/executeCommand", command).await?;
            problems.extend(answer["body"].as_array().into_iter().flatten().map(from_typescript));
        }
        Ok(problems)
    }

    pub(super) fn hear_problems(&self, params: &Value) {
        let Some(path) = params["uri"].as_str().and_then(path_of) else { return };
        let present = self.document(&path, |document| i64::from(document.version));
        // One about an earlier text is followed by one about this.
        if params["version"].as_i64().zip(present).is_some_and(|(version, present)| version < present) {
            return;
        }
        self.find(&path, |found| {
            found.told = params["diagnostics"].as_array().cloned().unwrap_or_default();
            found.told_at = Some(Instant::now());
        });
    }

    /// Keeps what was found in a file, and shows it.
    fn find(&self, path: &Path, change: impl FnOnce(&mut Found)) {
        self.found.send_modify(|files| change(files.entry(path.to_owned()).or_default()));
        self.show_problems(path);
    }

    /// Waits for the server to have told what is wrong with a file's present text, and says whether it did.
    async fn told_everything(&self, path: &Path) -> bool {
        let mut found = self.found.subscribe();
        let until = Instant::now() + TOLD_WITHIN;
        loop {
            let text_at = self.document(path, |document| document.told);
            let told_at = found.borrow_and_update().get(path).and_then(|found| found.told_at);
            let settled_at = told_at.unwrap_or(until).max(*lock(&self.told)) + SETTLED;
            let looked = told_at >= text_at;
            let wake_at = if looked { settled_at.min(until) } else { until };
            if Instant::now() >= wake_at {
                return looked;
            }
            let _ = tokio::time::timeout_at(wake_at, found.changed()).await;
        }
    }
}

/// A problem as TypeScript describes it, as LSP would.
fn from_typescript(problem: &Value) -> Value {
    let position = |at: &Value| {
        let from_zero = |number: &Value| number.as_u64().unwrap_or(1).saturating_sub(1);
        json!({ "line": from_zero(&at["line"]), "character": from_zero(&at["offset"]) })
    };
    let severity = match problem["category"].as_str() {
        Some("error") => 1,
        Some("warning") => 2,
        _ => 4,
    };
    json!({
        "range": { "start": position(&problem["start"]), "end": position(&problem["end"]) },
        "severity": severity,
        "message": problem["text"],
        "code": problem["code"],
        "source": "ts",
    })
}
