//! Edits as LSP describes them, by lines and UTF-16 units from 0: what changed from one text to another, and a text with
//! edits applied.

use serde_json::{Value, json};

/// The one part in which two texts differ, as a change of the first to the second. Servers read again only what it says.
pub fn change(old: &str, new: &str) -> Value {
    let same = |(a, b): &(char, char)| a == b;
    let mut start: usize = old.chars().zip(new.chars()).take_while(same).map(|(c, _)| c.len_utf8()).sum();
    // Between the two characters of a line's end is no place LSP can name.
    if old[..start].ends_with('\r') {
        start -= 1;
    }
    let after = old[start..].chars().rev().zip(new[start..].chars().rev());
    let mut kept: usize = after.take_while(same).map(|(c, _)| c.len_utf8()).sum();
    if old[..old.len() - kept].ends_with('\r') && old[old.len() - kept..].starts_with('\n') {
        kept -= 1;
    }
    json!({
        "range": { "start": position_of(old, start), "end": position_of(old, old.len() - kept) },
        "text": new[start..new.len() - kept],
    })
}

/// A text with edits applied, or `None` when there are none.
pub fn apply(text: &str, edits: &Value) -> Option<String> {
    let mut changes: Vec<(usize, usize, &str)> = edits
        .as_array()?
        .iter()
        .filter_map(|edit| {
            let range = &edit["range"];
            Some((offset_of(text, &range["start"])?, offset_of(text, &range["end"])?, edit["newText"].as_str()?))
        })
        .collect();
    if changes.is_empty() {
        return None;
    }
    changes.sort_by_key(|(start, end, _)| (*start, *end));
    let mut result = text.to_owned();
    for (start, end, new) in changes.into_iter().rev() {
        result.replace_range(start..end, new);
    }
    Some(result)
}

fn position_of(text: &str, offset: usize) -> Value {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    json!({ "line": before.matches('\n').count(), "character": before[line_start..].encode_utf16().count() })
}

fn offset_of(text: &str, position: &Value) -> Option<usize> {
    let (line, character) = (position["line"].as_u64()? as usize, position["character"].as_u64()? as usize);
    let start = if line == 0 { 0 } else { text.match_indices('\n').nth(line - 1).map_or(text.len(), |(at, _)| at + 1) };
    let mut units = 0;
    let rest = &text[start..];
    let within = rest.char_indices().take_while(|(_, c)| *c != '\n').find(|(_, c)| {
        let reached = units >= character;
        units += c.len_utf16();
        reached
    });
    Some(start + within.map_or_else(|| rest.find('\n').unwrap_or(rest.len()), |(at, _)| at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_apply_from_the_end_so_none_moves_another() {
        let edit = |line: u64, from: u64, to: u64, new: &str| json!({ "range": { "start": { "line": line, "character": from }, "end": { "line": line, "character": to } }, "newText": new });
        let edits = json!([edit(0, 0, 1, "xyz"), edit(1, 1, 2, ""), edit(9, 0, 0, "end\n")]);
        assert_eq!(apply("a b\ncde\n", &edits).unwrap(), "xyz b\nce\nend\n");
        assert_eq!(apply("a", &json!([])), None);
    }

    #[test]
    fn a_change_is_only_what_differs_and_makes_the_new_text() {
        let range = |change: &Value| {
            let at = |end: &str| (change["range"][end]["line"].as_u64(), change["range"][end]["character"].as_u64());
            (at("start"), at("end"))
        };
        let typed = change("fn main() {\n    😀;\n}\n", "fn main() {\n    😀.go();\n}\n");
        assert_eq!(typed["text"], ".go()");
        assert_eq!(range(&typed), ((Some(1), Some(6)), (Some(1), Some(6))));
        let texts = ["", "a", "aa", "a\r\nb\r\n", "a\nb\r\n", "a\r\n\r\nb\r\n", "a\r\nc\r\n", "é😀\n", "é\n", "\n\n"];
        for old in texts {
            for new in texts {
                let mut edit = change(old, new);
                edit["newText"] = edit["text"].take();
                assert_eq!(apply(old, &json!([edit])).unwrap(), new, "from {old:?}");
            }
        }
    }
}
