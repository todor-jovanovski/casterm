//! Edits a language server makes to several files, as a rename does. Files that are open change in their editors, where
//! they can be undone, and the rest on disk.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use gpui_kit::component::input::{EditorState, RopeExt};
use gpui_kit::*;
use lsp_types::{DocumentChangeOperation, DocumentChanges, OneOf, TextEdit, WorkspaceEdit};
use ropey::Rope;

use super::intelligence::path_of;
use crate::window::hub::Hub;

pub fn apply(edit: &WorkspaceEdit, hub: &Entity<Hub>, cx: &mut App) -> Result<()> {
    for (path, edits) in by_file(edit) {
        // An open editor takes its edits and says so by taking them out.
        let edits = std::rc::Rc::new(std::cell::RefCell::new(Some(edits)));
        let offered = edits.clone();
        let file = path.clone();
        hub.update(cx, |hub, cx| hub.offer_edits(&file, &offered, cx));
        if let Some(edits) = edits.borrow_mut().take() {
            let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
            std::fs::write(&path, with_edits(&text, edits))?;
        }
    }
    Ok(())
}

fn by_file(edit: &WorkspaceEdit) -> BTreeMap<PathBuf, Vec<TextEdit>> {
    let mut files: BTreeMap<PathBuf, Vec<TextEdit>> = BTreeMap::new();
    for (uri, edits) in edit.changes.iter().flatten() {
        files.entry(path_of(uri).unwrap_or_default()).or_default().extend(edits.clone());
    }
    let documents = match &edit.document_changes {
        Some(DocumentChanges::Edits(edits)) => edits.clone(),
        Some(DocumentChanges::Operations(operations)) => operations
            .iter()
            .filter_map(|operation| match operation {
                DocumentChangeOperation::Edit(edit) => Some(edit.clone()),
                DocumentChangeOperation::Op(_) => None,
            })
            .collect(),
        None => Vec::new(),
    };
    for document in documents {
        let edits = document.edits.into_iter().map(|edit| match edit {
            OneOf::Left(edit) => edit,
            OneOf::Right(annotated) => annotated.text_edit,
        });
        files.entry(path_of(&document.text_document.uri).unwrap_or_default()).or_default().extend(edits);
    }
    files.remove(&PathBuf::new());
    files
}

fn with_edits(text: &str, edits: Vec<TextEdit>) -> String {
    let rope = Rope::from(text);
    let mut changes: Vec<(usize, usize, String)> = edits
        .into_iter()
        .map(|edit| {
            (rope.position_to_offset(&edit.range.start), rope.position_to_offset(&edit.range.end), edit.new_text)
        })
        .collect();
    changes.sort_by_key(|(start, end, _)| (*start, *end));
    let mut text = text.to_owned();
    for (start, end, new) in changes.into_iter().rev() {
        text.replace_range(start..end, &new);
    }
    text
}

/// Changes ranges of an editor's text as one step to undo.
pub fn change(
    editor: &mut EditorState,
    mut changes: Vec<(Range<usize>, String)>,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    // From the end, so that no change moves the next one.
    changes.sort_by_key(|(range, _)| Reverse(range.start));
    let text = editor.text().clone();
    let edits = changes
        .into_iter()
        .map(|(range, new_text)| {
            let range = lsp_types::Range {
                start: text.offset_to_position(range.start),
                end: text.offset_to_position(range.end),
            };
            TextEdit { range, new_text }
        })
        .collect();
    editor.begin_undo_group();
    editor.apply_lsp_edits(&edits, window, cx);
    editor.end_undo_group();
}

/// Edits for a file, which the first editor that has it open takes.
pub type Offered = std::rc::Rc<std::cell::RefCell<Option<Vec<TextEdit>>>>;

impl Hub {
    fn offer_edits(&mut self, path: &std::path::Path, edits: &Offered, cx: &mut Context<Self>) {
        for editor in self.editors.clone() {
            editor(path, edits, cx);
        }
    }
}
