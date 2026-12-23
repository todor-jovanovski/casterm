//! Edits a language server makes to several files, as a rename does. Files that are open change in their editors, where
//! they can be undone, and the rest on disk.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use casterm_lang::path_of;
use gpui_kit::component::input::{EditorState, RopeExt};
use gpui_kit::*;
use lsp_types::{DocumentChangeOperation, DocumentChanges, OneOf, Position, TextEdit, WorkspaceEdit};
use ropey::Rope;

use super::{EditorPane, read};

/// Every editor pane, for edits to the files they hold.
#[derive(Clone, Default)]
struct Editors(Vec<WeakEntity<EditorPane>>);

impl Global for Editors {}

pub fn register(editor: WeakEntity<EditorPane>, cx: &mut App) {
    let editors = &mut cx.default_global::<Editors>().0;
    editors.retain(|editor| editor.upgrade().is_some());
    editors.push(editor);
}

pub fn apply(edit: &WorkspaceEdit, window: &mut Window, cx: &mut App) -> Result<()> {
    let editors = cx.default_global::<Editors>().clone();
    for (path, edits) in by_file(edit) {
        let mut editors = editors.0.iter().filter_map(WeakEntity::upgrade);
        if let Some(editor) = editors.find(|editor| editor.read(cx).holds(&path)) {
            editor.update(cx, |editor, cx| editor.take_edits(&path, edits, window, cx));
            continue;
        }
        let (text, form) = read(&path).map_err(|why| anyhow!("{}: {why}", path.display()))?;
        let mut changes = ranges(&Rope::from(text.as_str()), edits);
        changes.sort_by_key(|(range, _)| Reverse(range.start));
        let changed = changes.into_iter().fold(text, |mut text, (range, new)| {
            text.replace_range(range, &new);
            text
        });
        std::fs::write(&path, form.write(&changed).map_err(|why| anyhow!("{}: {why}", path.display()))?)?;
    }
    Ok(())
}

/// Edits as ranges of a text's bytes.
pub fn ranges(text: &Rope, edits: Vec<TextEdit>) -> Vec<(Range<usize>, String)> {
    let place = |position: &Position| text.position_to_offset(position);
    edits.into_iter().map(|edit| (place(&edit.range.start)..place(&edit.range.end), edit.new_text)).collect()
}

fn by_file(edit: &WorkspaceEdit) -> BTreeMap<PathBuf, Vec<TextEdit>> {
    let mut files: BTreeMap<PathBuf, Vec<TextEdit>> = BTreeMap::new();
    for (uri, edits) in edit.changes.iter().flatten() {
        if let Some(path) = path_of(uri.as_str()) {
            files.entry(path).or_default().extend(edits.clone());
        }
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
        if let Some(path) = path_of(document.text_document.uri.as_str()) {
            files.entry(path).or_default().extend(edits);
        }
    }
    files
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
