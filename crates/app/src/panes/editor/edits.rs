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
use lsp_types::{DocumentChangeOperation, DocumentChanges, OneOf, TextEdit, WorkspaceEdit};
use ropey::Rope;

use super::{EditorPane, places, read};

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

/// A server's edits as ranges of a text's bytes.
pub fn ranges(text: &Rope, edits: Vec<TextEdit>) -> Vec<(Range<usize>, String)> {
    let place = |place| places::offset(text, place);
    edits.into_iter().map(|edit| (place(edit.range.start)..place(edit.range.end), edit.new_text)).collect()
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

/// Changes ranges of an editor's text as one step to undo. The cursors and what is in view stay on their text, where the
/// editor would put the cursor behind the last change.
pub fn change(
    editor: &mut EditorState,
    mut changes: Vec<(Range<usize>, String)>,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    if changes.is_empty() {
        return;
    }
    changes.sort_by_key(|(range, _)| range.start);
    let (text, selections) = (editor.text().clone(), editor.selections());
    let top = editor.line_height().map(|height| {
        let (height, y) = (f64::from(f32::from(height)), -editor.scroll_y_f64());
        let line = editor.display_map().display_row_to_buffer_line((y / height) as usize);
        let within = y - editor.display_map().buffer_line_to_display_row(line) as f64 * height;
        (text.line_start_offset(line), within, height)
    });
    // From the end, so that no change moves the next one.
    let edits = changes.iter().rev().map(|(range, new_text)| {
        let range =
            lsp_types::Range { start: text.offset_to_position(range.start), end: text.offset_to_position(range.end) };
        TextEdit { range, new_text: new_text.clone() }
    });
    let edits = edits.collect();
    editor.begin_undo_group();
    editor.apply_lsp_edits(&edits, window, cx);
    editor.end_undo_group();

    let stay =
        |(range, reversed): (Range<usize>, bool)| (moved(range.start, &changes)..moved(range.end, &changes), reversed);
    editor.set_selections(selections.into_iter().map(stay).collect(), cx);
    let Some((start, within, height)) = top else { return };
    // From the start of a text, its start stays in view.
    if start > 0 || within > 0.0 {
        let line = editor.text().offset_to_point(moved(start, &changes)).row;
        let row = editor.display_map().buffer_line_to_display_row(line);
        editor.set_scroll_y_f64(-(row as f64 * height + within), cx);
    }
}

/// Where a place in a text is after changes to it, which come in their order.
fn moved(offset: usize, changes: &[(Range<usize>, String)]) -> usize {
    let mut shift = 0;
    for (range, new) in changes {
        let new_start = (range.start as isize + shift) as usize;
        if offset > range.start && offset < range.end {
            return new_start + new.floor_char_boundary(offset - range.start);
        }
        // Lines that are put before a line's start come before whoever is there.
        let is_past = offset > range.start || offset == range.start && new.ends_with('\n');
        if !is_past || offset < range.end {
            break;
        }
        shift += new.len() as isize - range.len() as isize;
    }
    (offset as isize + shift) as usize
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_place_stays_on_its_text_whatever_changes_around_it() {
        // "one two three": "zero\n" before it, "2" for "two", and " four" behind it.
        let changes = [(0..0, "zero\n".to_owned()), (4..7, "2".to_owned()), (13..13, " four".to_owned())];
        let place = |offset| moved(offset, &changes);
        assert_eq!([0, 3, 4, 5, 7, 8, 13].map(place), [5, 8, 9, 10, 10, 11, 16]);
    }
}
