//! What the editor asks language servers, through the daemon that runs them.

use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use casterm_lang::uri;
use casterm_proto::Request;
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, RopeExt,
};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    GotoDefinitionResponse, Hover, LocationLink, Range, TextEdit,
};
use ropey::Rope;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::places;
use crate::search;
use crate::window::hub::{ask, request};

/// The language servers of one file.
#[derive(Clone)]
pub struct Intelligence {
    pub path: PathBuf,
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
        lsp.set_completion_highlighter(Rc::new(|typed, item| {
            search::letters_of(&typed[typed.trim_end_matches(is_of_word).len()..], &item.label)
        }));
    }

    /// Hands the daemon the text the next questions are about.
    pub fn tell(&self, text: &Rope, saved: bool, cx: &mut App) {
        request(Request::LspText { path: self.path.clone(), text: Some(text.to_string()), saved }, cx);
    }

    pub fn ask<T: DeserializeOwned + 'static>(
        &self,
        method: &str,
        mut params: Value,
        cx: &mut App,
    ) -> Task<Result<Option<T>>> {
        params["textDocument"] = json!({ "uri": uri(&self.path) });
        let answer = ask(Request::Lsp { path: self.path.clone(), lsp: method.to_owned(), params }, cx);
        cx.spawn(async move |_| {
            let answer = answer.await.map_err(|error| anyhow!(error))?;
            Ok(serde_json::from_value(answer)?)
        })
    }

    pub fn at(&self, text: &Rope, offset: usize) -> Value {
        json!({ "position": places::for_server(text, offset) })
    }
}

impl CompletionProvider for Intelligence {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        self.tell(text, false, cx);
        let line = text.slice(text.line_start_offset(text.offset_to_point(offset).row)..offset).to_string();
        let word = &line[line.trim_end_matches(is_of_word).len()..];
        let place = Range::new(text.offset_to_position(offset - word.len()), text.offset_to_position(offset));
        let mut params = self.at(text, offset);
        // What the editor calls the trigger is all that was typed since the menu opened.
        params["context"] = match line.chars().next_back().filter(|_| word.is_empty()) {
            Some(typed) => json!({ "triggerKind": 2, "triggerCharacter": typed }),
            None => json!({ "triggerKind": 1 }),
        };
        let answer = self.ask::<CompletionResponse>("textDocument/completion", params, cx);
        let (word, text) = (word.to_owned(), text.clone());
        cx.spawn(async move |_| {
            let items = match answer.await? {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => Vec::new(),
            };
            Ok(CompletionResponse::Array(fitting(items, &word, place, &text)))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().next_back().is_some_and(|last| last.is_alphanumeric() || "_.:>\"'/@<".contains(last))
    }
}

fn is_of_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The completions that a word may become, of all that a server says are possible at a place, the best first.
fn fitting(mut items: Vec<CompletionItem>, word: &str, place: Range, text: &Rope) -> Vec<CompletionItem> {
    let shown = |range: &mut Range| *range = places::for_editor(text, *range);
    for item in &mut items {
        match &mut item.text_edit {
            Some(CompletionTextEdit::Edit(edit)) => shown(&mut edit.range),
            Some(CompletionTextEdit::InsertAndReplace(edit)) => {
                shown(&mut edit.insert);
                shown(&mut edit.replace);
            }
            // One that does not say what it replaces is for the word.
            None => {
                let new_text = item.insert_text.as_ref().unwrap_or(&item.label).clone();
                item.text_edit = Some(CompletionTextEdit::Edit(TextEdit { range: place, new_text }));
            }
        }
        item.additional_text_edits.iter_mut().flatten().for_each(|edit| shown(&mut edit.range));
    }
    items.sort_by(|a, b| a.sort_text.as_ref().unwrap_or(&a.label).cmp(b.sort_text.as_ref().unwrap_or(&b.label)));
    let names = items.iter().map(|item| item.filter_text.as_ref().unwrap_or(&item.label).as_str());
    search::completing(word, names).into_iter().map(|index| items[index].clone()).collect()
}

impl HoverProvider for Intelligence {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let (asked, text) = (self.ask::<Hover>("textDocument/hover", self.at(text, offset), cx), text.clone());
        cx.spawn(async move |_| {
            let shown = |hover: Hover| Hover { range: hover.range.map(|it| places::for_editor(&text, it)), ..hover };
            Ok(asked.await?.map(shown))
        })
    }
}

impl DefinitionProvider for Intelligence {
    fn definitions(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Vec<LocationLink>>> {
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
        let place = Range::new(places::for_server(&text, range.start), places::for_server(&text, range.end));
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
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let this = self.clone();
        window.spawn(cx, async move |cx| {
            // A server may leave the edit out until the action is chosen.
            let action = if action.edit.is_some() {
                action
            } else {
                let asked = cx.update(|_, cx| this.ask::<CodeAction>("codeAction/resolve", json!(action), cx))?;
                asked.await?.unwrap_or(action)
            };
            if let Some(edit) = action.edit {
                cx.update(|window, cx| super::edits::apply(&edit, window, cx))??;
            }
            Ok(())
        })
    }
}
