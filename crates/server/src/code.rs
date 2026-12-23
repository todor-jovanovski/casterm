//! Requests about code: language servers, run configurations and the debugger. They take their time, so they run
//! beside the core.

use std::path::PathBuf;

use anyhow::Result;
use casterm_lang::{Debugger, Languages, Notice, runs};
use casterm_paper::Folder;
use casterm_proto::{Event, Request};
use flume::Sender;
use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;

use crate::config::Config;
use crate::core::{Core, Message, Work};

/// Starts the language side, whose news goes to every window.
pub(crate) fn start(
    core: &Sender<Message>,
    runtime: &tokio::runtime::Handle,
    config: &Config,
) -> Result<(Languages, Debugger)> {
    let (notices, mut noticed) = unbounded_channel();
    let (changed, mut changes) = unbounded_channel();
    let core = core.clone();
    runtime.spawn(async move {
        loop {
            let event = tokio::select! {
                Some(notice) = noticed.recv() => match notice {
                    Notice::Diagnostics { path, diagnostics } => Event::Diagnostics { path, diagnostics },
                    Notice::Status { name, status } => Event::LanguageServer { name, status, install: None },
                    Notice::Missing { name, install } => {
                        Event::LanguageServer { name, status: Some("not installed".into()), install }
                    }
                },
                Some(state) = changes.recv() => {
                    // A program that writes a lot changes the state for every line; the last one says it all.
                    let last = std::iter::from_fn(|| changes.try_recv().ok()).last();
                    Event::Debugger(last.unwrap_or(state))
                }
                else => break,
            };
            if core.send_async(Message::Then(Box::new(move |core| core.tell(&event)))).await.is_err() {
                break;
            }
        }
    });
    Ok((Languages::new(config.servers.clone(), notices)?, Debugger::new(changed)))
}

/// Where a folder's project starts, and where its run configurations may be besides the project itself.
fn project(folder: PathBuf) -> (PathBuf, PathBuf) {
    let root = casterm_git::checkout(&folder).unwrap_or(folder);
    let papers = Folder::of(&root).path().to_owned();
    (root, papers)
}

impl Core {
    /// The work a request about code takes, or the request back when it is about something else.
    pub(crate) fn about_code(&mut self, request: Request) -> Result<Work, Box<Request>> {
        let (languages, debugger) = (self.languages.clone(), self.debugger.clone());
        let core = self.messages.clone();
        Ok(match request {
            Request::Definition { symbol } => {
                Box::pin(async move { Ok(json!({ "text": languages.definition(&symbol).await? })) })
            }
            Request::Usages { symbol } => {
                Box::pin(async move { Ok(json!({ "text": languages.usages(&symbol).await? })) })
            }
            Request::Hover { symbol } => {
                Box::pin(async move { Ok(json!({ "text": languages.hover(&symbol).await? })) })
            }
            Request::Diagnostics { paths } => {
                Box::pin(async move { Ok(json!({ "text": languages.diagnostics(&paths).await? })) })
            }
            Request::Lsp { path, lsp, params } => Box::pin(async move { languages.ask(&path, &lsp, params).await }),
            Request::LspText { path, text, saved } => {
                // Here and not in the work, so that what is asked next is about this text.
                languages.hold(&path, text);
                Box::pin(async move {
                    languages.tell(&path, saved).await;
                    Ok(Value::Null)
                })
            }
            Request::Format { path } => Box::pin(async move { Ok(json!({ "text": languages.format(&path).await? })) }),

            Request::Runs { cwd } => {
                let (root, papers) = project(self.folder(cwd, None));
                Box::pin(async move {
                    let place = root.clone();
                    let found = tokio::task::spawn_blocking(move || runs::find(&root, &papers)).await?;
                    Core::then(&core, move |core| core.runs_with_panes(&found, &place)).await
                })
            }
            Request::Run { name, cwd, debug } => {
                let (root, papers) = project(self.folder(cwd, None));
                Box::pin(async move {
                    let place = root.clone();
                    let found = tokio::task::spawn_blocking(move || runs::find(&root, &papers)).await?;
                    let run = crate::runs::named(found, &name)?;
                    if debug {
                        debugger.start(&run).await?;
                        return Ok(Value::Null);
                    }
                    let pane = Core::then(&core, move |core| core.start_run(&run, &place)).await??;
                    Ok(json!({ "pane": pane }))
                })
            }
            Request::StopRun { name, cwd } => {
                let (root, _) = project(self.folder(cwd, None));
                Box::pin(async move {
                    Core::then(&core, move |core| core.stop_run(&name, &root)).await?.map(|()| Value::Null)
                })
            }

            Request::Breakpoint { path, line, condition, log } => Box::pin(async move {
                let set = debugger.toggle(path, line, condition, log).await?;
                Ok(json!({ "breakpoint": if set { "set" } else { "removed" } }))
            }),
            Request::Debug { step } => Box::pin(async move { debugger.step(step).await.map(|()| Value::Null) }),
            Request::DebugState => Box::pin(async move { Ok(serde_json::to_value(debugger.state())?) }),
            Request::Evaluate { expression, frame } => {
                Box::pin(async move { Ok(serde_json::to_value(debugger.evaluate(&expression, frame).await?)?) })
            }
            Request::Variables { reference } => {
                Box::pin(async move { Ok(serde_json::to_value(debugger.variables(reference).await?)?) })
            }
            other => return Err(Box::new(other)),
        })
    }
}
