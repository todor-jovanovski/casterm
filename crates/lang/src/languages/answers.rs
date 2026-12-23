//! Servers' answers as an agent reads them, and edits as text.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use casterm_proto::request::Symbol;
use serde_json::{Value, json};

use super::server::path_of;

/// Where a symbol named on a line is, as LSP counts: from 0, in UTF-16.
pub fn position(text: &str, symbol: &Symbol) -> Result<Value> {
    let line = text.lines().nth(symbol.line.saturating_sub(1) as usize);
    let line = line.with_context(|| format!("{} has no line {}", symbol.path.display(), symbol.line))?;
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let whole = line.match_indices(&symbol.name).find(|(at, name)| {
        !is_word(line[..*at].chars().next_back()) && !is_word(line[at + name.len()..].chars().next())
    });
    let (at, _) = whole
        .or_else(|| line.match_indices(&symbol.name).next())
        .with_context(|| format!("line {} does not hold \"{}\": {}", symbol.line, symbol.name, line.trim()))?;
    Ok(json!({ "line": symbol.line - 1, "character": line[..at].encode_utf16().count() }))
}

/// Places as `path:line: the line's text`.
pub fn places(answer: &Value, text: impl Fn(&Path) -> Result<String>) -> String {
    let one = std::slice::from_ref(answer);
    let places = answer.as_array().map_or(one, Vec::as_slice);
    let mut lines: Vec<(PathBuf, u64, String)> = places
        .iter()
        .filter_map(|place| {
            let uri = place["targetUri"].as_str().or(place["uri"].as_str())?;
            let range = if place["targetSelectionRange"].is_object() {
                &place["targetSelectionRange"]
            } else {
                &place["range"]
            };
            let (path, line) = (path_of(uri)?, range["start"]["line"].as_u64()?);
            let shown =
                text(&path).ok().and_then(|text| text.lines().nth(line as usize).map(|line| line.trim().to_owned()));
            Some((path, line + 1, shown.unwrap_or_default()))
        })
        .collect();
    lines.sort();
    lines.dedup();
    if lines.is_empty() {
        return "Nothing found".into();
    }
    lines.iter().map(|(path, line, text)| format!("{}:{line}: {text}", path.display())).collect::<Vec<_>>().join("\n")
}

pub fn hover(answer: &Value) -> String {
    fn words(contents: &Value) -> String {
        match contents {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts.iter().map(words).collect::<Vec<_>>().join("\n\n"),
            contents => contents["value"].as_str().unwrap_or_default().to_owned(),
        }
    }
    let text = words(&answer["contents"]);
    if text.trim().is_empty() { "Nothing is known about it".into() } else { text }
}

/// Problems as `path:line:column: severity: message (code)`, without hints.
pub fn problems(path: &Path, diagnostics: &Value) -> Vec<String> {
    let problems = diagnostics.as_array().into_iter().flatten();
    problems
        .filter_map(|problem| {
            let severity = match problem["severity"].as_u64() {
                Some(1) | None => "error",
                Some(2) => "warning",
                _ => return None,
            };
            let start = &problem["range"]["start"];
            let (line, column) = (start["line"].as_u64()? + 1, start["character"].as_u64()? + 1);
            let code = match &problem["code"] {
                Value::String(code) => format!(" ({code})"),
                Value::Number(code) => format!(" ({code})"),
                _ => String::new(),
            };
            let message = problem["message"].as_str().unwrap_or_default();
            Some(format!("{}:{line}:{column}: {severity}: {message}{code}", path.display()))
        })
        .collect()
}

/// A text with LSP edits applied, or `None` when there are none.
pub fn apply_edits(text: &str, edits: &Value) -> Option<String> {
    let mut changes: Vec<(usize, usize, &str)> = edits
        .as_array()?
        .iter()
        .filter_map(|edit| {
            let range = &edit["range"];
            Some((offset(text, &range["start"])?, offset(text, &range["end"])?, edit["newText"].as_str()?))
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

fn offset(text: &str, position: &Value) -> Option<usize> {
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
    fn a_name_is_found_as_a_word_and_counted_in_utf16() {
        let symbol = Symbol { path: "a.rs".into(), line: 2, name: "go".into() };
        let found = position("one\nlet 😀good = go();\n", &symbol).unwrap();
        assert_eq!(found, json!({ "line": 1, "character": 13 }));
        assert!(position("one\n", &symbol).is_err());
    }

    #[test]
    fn edits_apply_from_the_end_so_none_moves_another() {
        let edit = |line: u64, from: u64, to: u64, new: &str| json!({ "range": { "start": { "line": line, "character": from }, "end": { "line": line, "character": to } }, "newText": new });
        let edits = json!([edit(0, 0, 1, "xyz"), edit(1, 1, 2, ""), edit(9, 0, 0, "end\n")]);
        assert_eq!(apply_edits("a b\ncde\n", &edits).unwrap(), "xyz b\nce\nend\n");
        assert_eq!(apply_edits("a", &json!([])), None);
    }
}
