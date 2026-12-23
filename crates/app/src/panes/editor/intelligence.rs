//! What the editor asks language servers, through the daemon that runs them.

use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use casterm_proto::Request;
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, RopeExt,
};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionResponse, GotoDefinitionResponse, Hover,
    LocationLink, Uri,
};
use ropey::Rope;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::window::hub::Hub;

/// The language servers of one file.
#[derive(Clone)]
pub struct Intelligence {
    pub path: PathBuf,
    pub hub: Entity<Hub>,
}

pub fn uri(path: &std::path::Path) -> String {
    url::Url::from_file_path(path).map(String::from).unwrap_or_default()
}

pub fn path_of(uri: &Uri) -> Option<PathBuf> {
    url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()
}

impl Intelligence {
    /// Gives an editor everything the file's servers can do.
    pub fn install(&self, editor: &mut EditorState) {
        let provider = Rc::new(self.clone());
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(provider.clone());
        lsp.hover_provider = Some(provider.clone());
        lsp.definition_provider = Some(provider.clone());
        lsp.code_action_providers = vec![provider];
    }

    /// Hands the daemon the text the next questions are about.
    pub fn tell(&self, text: &Rope, saved: bool, cx: &mut App) {
        let request = Request::LspText { path: self.path.clone(), text: Some(text.to_string()), saved };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
    }

    pub fn ask<T: DeserializeOwned + 'static>(&self, method: &str, params: Value, cx: &mut App) -> Task<Result<Option<T>>> {
        let mut params = params;
        params["textDocument"] = json!({ "uri": uri(&self.path) });
        let request = Request::Lsp { path: self.path.clone(), lsp: method.to_owned(), params };
        let answer = self.hub.update(cx, |hub, _| hub.ask(request));
        cx.spawn(async move |_| {
            let answer = answer.await.map_err(|error| anyhow!(error))?;
            Ok(serde_json::from_value(answer)?)
        })
    }

    pub fn at(&self, text: &Rope, offset: usize) -> Value {
        json!({ "position": text.offset_to_position(offset) })
    }
}

impl CompletionProvider for Intelligence {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        self.tell(text, false, cx);
        let mut params = self.at(text, offset);
        params["context"] = json!(trigger);
        let answer = self.ask("textDocument/completion", params, cx);
        cx.spawn(async move |_| Ok(answer.await?.unwrap_or(CompletionResponse::Array(Vec::new()))))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().next_back().is_some_and(|last| last.is_alphanumeric() || "_.:>\"'/@<".contains(last))
    }
}

impl HoverProvider for Intelligence {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        self.ask("textDocument/hover", self.at(text, offset), cx)
    }
}

impl DefinitionProvider for Intelligence {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let answer = self.ask("textDocument/definition", self.at(text, offset), cx);
        cx.spawn(async move |_| Ok(answer.await?.map(links).unwrap_or_default()))
    }
}

fn links(answer: GotoDefinitionResponse) -> Vec<LocationLink> {
    let link = |place: lsp_types::Location| LocationLink {
        origin_selection_range: None,
        target_uri: place.uri,
        target_range: place.range,
        target_selection_range: place.range,
    };
    match answer {
        GotoDefinitionResponse::Scalar(place) => vec![link(place)],
        GotoDefinitionResponse::Array(places) => places.into_iter().map(link).collect(),
        GotoDefinitionResponse::Link(links) => links,
    }
}

impl CodeActionProvider for Intelligence {
    fn id(&self) -> SharedString {
        "language-server".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeAction>>> {
        let text = state.read(cx).text().clone();
        let place = json!({ "start": text.offset_to_position(range.start), "end": text.offset_to_position(range.end) });
        let params = json!({ "range": place, "context": { "diagnostics": [] } });
        let answer = self.ask::<Vec<CodeActionOrCommand>>("textDocument/codeAction", params, cx);
        cx.spawn(async move |_| {
            let actions = answer.await?.unwrap_or_default().into_iter().filter_map(|action| match action {
                CodeActionOrCommand::CodeAction(action) => Some(action),
                CodeActionOrCommand::Command(_) => None,
            });
            Ok(actions.collect())
        })
    }

    fn perform_code_action(
        &self,
        _: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let this = self.clone();
        cx.spawn(async move |cx| {
            // A server may leave the edit out until the action is chosen.
            let action = if action.edit.is_some() {
                action
            } else {
                let asked = cx.update(|cx| this.ask::<CodeAction>("codeAction/resolve", json!(action), cx));
                asked.await?.unwrap_or(action)
            };
            if let Some(edit) = action.edit {
                cx.update(|cx| super::edits::apply(&edit, &this.hub, cx))?;
            }
            Ok(())
        })
    }
}
