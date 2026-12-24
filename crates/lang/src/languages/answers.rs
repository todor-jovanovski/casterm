//! Servers' answers as programs and agents read them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use casterm_proto::request::Symbol;
use serde::Serialize;
use serde_json::{Value, json};

use super::server::path_of;

/// Where a symbol is defined or used.
#[derive(Serialize)]
pub struct Places {
    /// As an agent reads it.
    text: String,
    places: Vec<Place>,
    /// What is in no file, such as an assembly's metadata, by its address.
    elsewhere: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Place {
    path: PathBuf,
    line: u32,
    column: u32,
    /// The line's.
    text: String,
}

/// What is wrong with some files.
#[derive(Serialize)]
pub struct Checked {
    /// As an agent reads it.
    text: String,
    files: Vec<CheckedFile>,
}

#[derive(Serialize)]
pub struct CheckedFile {
    pub path: PathBuf,
    pub problems: Vec<Problem>,
    /// Why there may be more to know.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why it was not checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Problem {
    line: u32,
    column: u32,
    severity: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    /// The line's.
    text: String,
}

impl Problem {
    /// Whether two describe one problem, perhaps in other words.
    pub fn is_same(&self, other: &Self) -> bool {
        let what = |it: &Self| it.code.clone().unwrap_or_else(|| it.message.clone());
        (self.line, self.column, what(self)) == (other.line, other.column, what(other))
    }
}

/// More places than this are counted rather than listed for an agent, who asks about something narrower then.
const LISTED: usize = 200;

/// Where a symbol named on a line is, as LSP counts: from 0, in UTF-16.
pub fn position(text: &str, symbol: &Symbol) -> Result<Value> {
    let line = text.lines().nth(symbol.line.saturating_sub(1) as usize);
    let line = line.with_context(|| format!("{} has no line {}", symbol.path.display(), symbol.line))?;
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let whole = |(at, name): &(usize, &str)| {
        !is_word(line[..*at].chars().next_back()) && !is_word(line[at + name.len()..].chars().next())
    };
    let skipped = symbol.occurrence.unwrap_or(1).saturating_sub(1) as usize;
    let found = line.match_indices(&symbol.name).filter(whole).nth(skipped);
    let (at, _) = found.or_else(|| line.match_indices(&symbol.name).nth(skipped)).with_context(|| {
        let which = if skipped > 0 { format!("occurrence {} of ", skipped + 1) } else { String::new() };
        format!("line {} does not hold {which}\"{}\": {}", symbol.line, symbol.name, line.trim())
    })?;
    Ok(json!({ "line": symbol.line - 1, "character": line[..at].encode_utf16().count() }))
}

/// A line of a text and a column in it, both from 1 and the column in characters, of a position as LSP counts.
fn place_in(text: &str, position: &Value) -> Option<(u32, u32, String)> {
    let (line, character) = (position["line"].as_u64()?, position["character"].as_u64()?);
    let text = text.lines().nth(line as usize).unwrap_or_default();
    let mut units = 0;
    let before = text.chars().take_while(|c| {
        units += c.len_utf16() as u64;
        units <= character
    });
    Some((line as u32 + 1, before.count() as u32 + 1, text.trim_end().to_owned()))
}

pub fn places(answer: &Value, read: impl Fn(&Path) -> Result<String>) -> Places {
    let one = std::slice::from_ref(answer);
    let (mut places, mut elsewhere, mut texts) = (Vec::new(), Vec::new(), HashMap::new());
    for place in answer.as_array().map_or(one, Vec::as_slice) {
        let Some(uri) = place["targetUri"].as_str().or(place["uri"].as_str()) else { continue };
        let Some(path) = path_of(uri) else {
            elsewhere.push(uri.to_owned());
            continue;
        };
        let range = if place["targetSelectionRange"].is_object() { "targetSelectionRange" } else { "range" };
        let text: &String = texts.entry(path.clone()).or_insert_with(|| read(&path).unwrap_or_default());
        if let Some((line, column, text)) = place_in(text, &place[range]["start"]) {
            places.push(Place { path, line, column, text });
        }
    }
    places.sort();
    places.dedup();
    elsewhere.sort();
    elsewhere.dedup();
    let lines = places.iter().map(|it| format!("{}:{}: {}", it.path.display(), it.line, it.text.trim()));
    let mut lines: Vec<String> = lines.chain(elsewhere.iter().cloned()).collect();
    if lines.len() > LISTED {
        let more = lines.split_off(LISTED).len();
        lines.push(format!("and {more} more"));
    }
    let text = if lines.is_empty() { "Nothing found".into() } else { lines.join("\n") };
    Places { text, places, elsewhere }
}

/// The edits of a rename for each file, in either of the ways servers give them.
pub fn edits_by_file(edit: &Value) -> Vec<(PathBuf, Vec<Value>)> {
    let list = |edits: &Value| edits.as_array().cloned().unwrap_or_default();
    let documents = edit["documentChanges"].as_array().into_iter().flatten();
    let documents =
        documents.filter_map(|it| Some((path_of(it["textDocument"]["uri"].as_str()?)?, list(&it["edits"]))));
    let files: Vec<_> = documents.collect();
    if !files.is_empty() {
        return files;
    }
    let changes = edit["changes"].as_object().into_iter().flatten();
    changes.filter_map(|(uri, edits)| Some((path_of(uri)?, list(edits)))).collect()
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

/// The errors and warnings among a server's diagnostics of a file with this text.
pub fn problems(text: &str, diagnostics: &[Value]) -> Vec<Problem> {
    let problem = |diagnostic: &Value| {
        let severity = match diagnostic["severity"].as_u64() {
            Some(1) | None => "error",
            Some(2) => "warning",
            _ => return None,
        };
        let (line, column, text) = place_in(text, &diagnostic["range"]["start"])?;
        let code = match &diagnostic["code"] {
            Value::String(code) => Some(code.clone()),
            Value::Number(code) => Some(code.to_string()),
            _ => None,
        };
        let message = diagnostic["message"].as_str().unwrap_or_default().to_owned();
        let source = diagnostic["source"].as_str().map(str::to_owned);
        Some(Problem { line, column, severity, message, code, source, text })
    };
    diagnostics.iter().filter_map(problem).collect()
}

/// Files that were checked, with their problems as `path:line:column: severity: message (code)` for an agent.
pub fn checked(files: Vec<CheckedFile>) -> Checked {
    let mut lines = Vec::new();
    for file in &files {
        let path = file.path.display();
        lines.extend(file.problems.iter().map(|problem| {
            let Problem { line, column, severity, message, code, .. } = problem;
            let code = code.as_ref().map(|code| format!(" ({code})")).unwrap_or_default();
            format!("{path}:{line}:{column}: {severity}: {message}{code}")
        }));
        lines.extend(file.note.as_ref().map(|note| format!("{path}: {note}")));
        lines.extend(file.error.as_ref().map(|error| format!("{path}: not checked: {error}")));
    }
    Checked { text: if lines.is_empty() { "No problems".into() } else { lines.join("\n") }, files }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_as_a_word_and_counted_in_utf16() {
        let go = |occurrence| Symbol { path: "a.rs".into(), line: 2, name: "go".into(), occurrence };
        let text = "one\nlet 😀good = go() + go();\n";
        assert_eq!(position(text, &go(None)).unwrap(), json!({ "line": 1, "character": 13 }));
        assert_eq!(position(text, &go(Some(2))).unwrap(), json!({ "line": 1, "character": 20 }));
        assert!(position(text, &go(Some(4))).is_err());
        assert!(position("one\n", &go(None)).is_err());
    }

    #[test]
    fn a_renames_edits_are_by_file_however_they_come() {
        let edit = json!({ "newText": "b" });
        let old = json!({ "changes": { "file:///a.rs": [edit, edit], "csharp:/metadata/x": [edit] } });
        assert_eq!(edits_by_file(&old), [("/a.rs".into(), vec![edit.clone(), edit.clone()])]);
        let new = json!({ "documentChanges": [{ "textDocument": { "uri": "file:///a.rs" }, "edits": [edit] }] });
        assert_eq!(edits_by_file(&new), [("/a.rs".into(), vec![edit])]);
        assert!(edits_by_file(&Value::Null).is_empty());
    }

    #[test]
    fn places_come_with_their_lines_and_columns_in_characters() {
        let range = |line: u64, at: u64| json!({ "start": { "line": line, "character": at } });
        let answer = json!([
            { "uri": "file:///b.rs", "range": range(0, 4) },
            { "targetUri": "file:///a.rs", "targetRange": range(0, 0), "targetSelectionRange": range(1, 6) },
            { "uri": "file:///b.rs", "range": range(0, 4) },
            { "uri": "csharp:/metadata/Console.cs", "range": range(0, 0) },
        ]);
        let read = |path: &Path| Ok(if path.ends_with("a.rs") { "\n  😀  go\n" } else { "use go;" }.to_owned());
        let found = places(&answer, read);
        assert_eq!(found.text, "/a.rs:2: 😀  go\n/b.rs:1: use go;\ncsharp:/metadata/Console.cs");
        assert_eq!(found.places.iter().map(|it| it.column).collect::<Vec<_>>(), [6, 5]);
        assert_eq!(places(&Value::Null, read).text, "Nothing found");
    }
}
