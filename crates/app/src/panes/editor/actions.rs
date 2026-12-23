//! What the editor's commands do with the text at the cursor, most of them by asking its language servers.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use casterm_lang::{Language, path_of};
use casterm_proto::Request;
use gpui_kit::component::highlighter::DiagnosticSeverity;
use gpui_kit::component::input::RopeExt;
use gpui_kit::*;
use lsp_types::{DocumentSymbol, DocumentSymbolResponse, GotoDefinitionResponse, Location, WorkspaceEdit};
use serde_json::json;

use super::edits;
use super::{EditorPane, file::TextFile};
use crate::search::Place;
use crate::window::commands::*;
use crate::window::hub::{ask, ask_for_text, choose, fail, tell_agent_near};

impl EditorPane {
    pub fn go_to_definition(&mut self, _: &GoToDefinition, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let params = text.at_cursor(cx);
        let asked = text.intelligence.ask::<GotoDefinitionResponse>("textDocument/definition", params, cx);
        let (own, here) = (text.intelligence.path.clone(), text.place(cx).0);
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await.ok().flatten();
            let places = cx.background_spawn(async move { places(answer.map(locations).unwrap_or_default()) }).await;
            let _ = this.update_in(cx, |this, window, cx| match places.as_slice() {
                [] => {}
                // On the definition itself, what the user wants is where it is used.
                [one] if one.path == own && one.line == here => this.find_usages(&FindUsages, window, cx),
                [one] => this.go_to(&one.path, one.line, window, cx),
                _ => choose("Definitions", places, cx),
            });
        })
        .detach();
    }

    pub fn find_usages(&mut self, _: &FindUsages, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let mut params = text.at_cursor(cx);
        params["context"] = json!({ "includeDeclaration": false });
        let asked = text.intelligence.ask::<Vec<Location>>("textDocument/references", params, cx);
        cx.spawn(async move |_, cx| {
            let locations = asked.await.ok().flatten().unwrap_or_default();
            let places = cx.background_spawn(async move { places(locations) }).await;
            cx.update(|cx| choose("Usages", places, cx));
        })
        .detach();
    }

    pub fn go_to_symbol(&mut self, _: &GoToSymbol, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let path = text.intelligence.path.clone();
        let asked = text.intelligence.ask::<DocumentSymbolResponse>("textDocument/documentSymbol", json!({}), cx);
        cx.spawn(async move |_, cx| {
            let mut places = Vec::new();
            match asked.await.ok().flatten() {
                Some(DocumentSymbolResponse::Nested(symbols)) => collect(&symbols, &path, "", &mut places),
                Some(DocumentSymbolResponse::Flat(symbols)) => places.extend(symbols.into_iter().map(|symbol| Place {
                    path: path.clone(),
                    line: symbol.location.range.start.line + 1,
                    text: symbol.name,
                })),
                None => {}
            }
            cx.update(|cx| choose("Symbols", places, cx));
        })
        .detach();
    }

    pub fn rename_symbol(&mut self, _: &RenameSymbol, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let word = text.word_at_cursor(cx);
        if word.is_empty() {
            return;
        }
        let (intelligence, params) = (text.intelligence.clone(), text.at_cursor(cx));
        let title = format!("Rename {word} on line {} to", text.place(cx).0);
        ask_for_text(title, word, cx, move |name, window, cx| {
            let mut params = params.clone();
            params["newName"] = json!(name);
            let asked = intelligence.ask::<WorkspaceEdit>("textDocument/rename", params, cx);
            let renaming = window.spawn(cx, async move |cx| {
                let Some(edit) = asked.await? else { anyhow::bail!("the language server has no name for it") };
                cx.update(|window, cx| edits::apply(&edit, window, cx))?
            });
            cx.spawn(async move |cx| {
                if let Err(error) = renaming.await {
                    cx.update(|cx| fail(format!("It is not renamed: {error:#}"), cx));
                }
            })
            .detach();
        });
    }

    pub fn format(&mut self, _: &Format, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let path = text.intelligence.path.clone();
        text.intelligence.tell(&text.rope(cx), false, cx);
        let asked = ask(Request::Format { path: path.clone() }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(answer) => {
                    if let Some(formatted) = answer["text"].as_str() {
                        this.with_text(&path, cx, |text, cx| text.replace(formatted, window, cx));
                    }
                }
                Err(error) => fail(format!("It is not formatted: {error}"), cx),
            });
        })
        .detach();
    }

    pub fn toggle_comment(&mut self, _: &ToggleComment, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let comment = Language::of(&text.intelligence.path).map_or("#", |(_, language)| &language.comment);
        text.editor.update(cx, |editor, cx| {
            let (rope, selected) = (editor.text().clone(), editor.selected_range());
            let row = |offset| rope.offset_to_position(offset).line as usize;
            let rows = row(selected.start)..=row(selected.end);
            let lines: Vec<_> =
                rows.map(|row| (rope.line_start_offset(row), rope.slice_line(row).to_string())).collect();
            edits::change(editor, comment_toggled(&lines, comment), window, cx);
        });
    }

    pub fn next_problem(&mut self, _: &NextProblem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        text.editor.update(cx, |editor, cx| {
            let cursor = editor.cursor();
            let problems = editor.diagnostics().into_iter().flat_map(|all| all.iter());
            let mut starts: Vec<usize> = problems.map(|problem| problem.range.start).collect();
            starts.sort_unstable();
            if let Some(start) = starts.iter().find(|start| **start > cursor).or(starts.first()).copied() {
                let position = editor.text().offset_to_position(start);
                editor.set_cursor_position(position, window, cx);
            }
        });
    }

    pub fn go_to_line(&mut self, _: &GoToLine, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.text().map(|text| text.intelligence.path.clone()) else { return };
        let this = cx.entity();
        ask_for_text("Go to line", "", cx, move |line, window, cx| {
            if let Ok(line) = line.parse() {
                this.update(cx, |this, cx| this.go_to(&path, line, window, cx));
            }
        });
    }

    /// Puts what is selected, or else what is wrong with the line, or else its place into the nearest agent's prompt, and
    /// goes there.
    pub fn send_to_agent(&mut self, _: &SendToAgent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let (last, selected) = text.place(cx);
        let path = &text.intelligence.path;
        let root = casterm_git::checkout(path).unwrap_or_default();
        let path = path.strip_prefix(root).unwrap_or(path).display().to_string();
        let problems = text.problems_at(last, &path, cx);
        let (words, code) = if !selected.trim().is_empty() {
            let first = last.saturating_sub(selected.trim_end().lines().count() as u32 - 1).max(1);
            (format!("{path}:{first}-{last}"), selected.trim_end().to_owned())
        } else if !problems.is_empty() {
            (problems.join("\n"), text.rope(cx).slice_line(last as usize - 1).to_string())
        } else {
            return tell_agent_near(self.pane, format!("{path}:{last} "), cx);
        };
        tell_agent_near(self.pane, format!("{words}\n```\n{code}\n```\n"), cx);
    }
}

impl TextFile {
    /// What a language server is asked about: the cursor's place.
    fn at_cursor(&self, cx: &App) -> serde_json::Value {
        self.intelligence.at(&self.rope(cx), self.editor.read(cx).cursor())
    }

    /// The errors and warnings on a line, as compilers write them.
    fn problems_at(&self, line: u32, path: &str, cx: &App) -> Vec<String> {
        let editor = self.editor.read(cx);
        let problems = editor.diagnostics().into_iter().flat_map(|all| all.iter()).filter_map(|problem| {
            let severity = match problem.severity {
                DiagnosticSeverity::Error => "error",
                DiagnosticSeverity::Warning => "warning",
                _ => return None,
            };
            let Range { start, end } = problem.diagnostic.range;
            let code = problem.code.as_ref().map(|code| format!(" ({code})")).unwrap_or_default();
            let said =
                format!("{path}:{}:{}: {severity}: {}{code}", start.line + 1, start.character + 1, problem.message);
            (start.line + 1..=end.line + 1).contains(&line).then_some(said)
        });
        problems.collect()
    }

    pub fn word_at_cursor(&self, cx: &App) -> String {
        let (text, cursor) = (self.rope(cx), self.editor.read(cx).cursor());
        let row = text.offset_to_position(cursor).line as usize;
        let line = text.slice_line(row).to_string();
        let (before, after) = line.split_at((cursor - text.line_start_offset(row)).min(line.len()));
        let part = |c: &char| c.is_alphanumeric() || *c == '_';
        let start: usize = before.chars().rev().take_while(part).map(char::len_utf8).sum();
        let end: usize = after.chars().take_while(part).map(char::len_utf8).sum();
        format!("{}{}", &before[before.len() - start..], &after[..end])
    }
}

/// The changes that comment lines out, or back in when all of them are. Each line comes with where it starts, and the
/// comment as a mark before it, or two around it with a space between them.
fn comment_toggled(lines: &[(usize, String)], comment: &str) -> Vec<(Range<usize>, String)> {
    let (open, close) = comment.split_once(' ').unwrap_or((comment, ""));
    let indent = |line: &str| line.len() - line.trim_start().len();
    let lines: Vec<_> = lines.iter().filter(|(_, line)| !line.trim().is_empty()).collect();
    let is_comment = |line: &str| line.trim().starts_with(open) && line.trim().ends_with(close);
    let all = lines.iter().all(|(_, line)| is_comment(line));
    let shallowest = lines.iter().map(|(_, line)| indent(line)).min().unwrap_or(0);
    let mut changes = Vec::new();
    for (start, line) in lines {
        let end = start + line.trim_end().len();
        if all {
            let from = start + indent(line);
            let spaced = line.trim()[open.len()..].starts_with(' ');
            changes.push((from..from + open.len() + usize::from(spaced), String::new()));
            if !close.is_empty() {
                let spaced = line.trim_end().strip_suffix(close).is_some_and(|rest| rest.ends_with(' '));
                changes.push((end - close.len() - usize::from(spaced)..end, String::new()));
            }
        } else {
            let from = start + shallowest;
            changes.push((from..from, format!("{open} ")));
            if !close.is_empty() {
                changes.push((end..end, format!(" {close}")));
            }
        }
    }
    changes
}

/// Places in files with their lines, reading each file once.
fn places(locations: Vec<Location>) -> Vec<Place> {
    let mut texts: HashMap<PathBuf, String> = HashMap::new();
    let place = |location: Location| {
        let (path, line) = (path_of(location.uri.as_str())?, location.range.start.line);
        let read = || std::fs::read_to_string(&path).unwrap_or_default();
        let text = texts.entry(path.clone()).or_insert_with(read).lines().nth(line as usize);
        Some(Place { text: text.unwrap_or_default().trim().to_owned(), path, line: line + 1 })
    };
    locations.into_iter().filter_map(place).collect()
}

fn locations(answer: GotoDefinitionResponse) -> Vec<Location> {
    match answer {
        GotoDefinitionResponse::Scalar(location) => vec![location],
        GotoDefinitionResponse::Array(locations) => locations,
        GotoDefinitionResponse::Link(links) => links
            .into_iter()
            .map(|link| Location { uri: link.target_uri, range: link.target_selection_range })
            .collect(),
    }
}

fn collect(symbols: &[DocumentSymbol], path: &Path, within: &str, found: &mut Vec<Place>) {
    for symbol in symbols {
        let name = if within.is_empty() { symbol.name.clone() } else { format!("{within} › {}", symbol.name) };
        found.push(Place { path: path.to_owned(), line: symbol.selection_range.start.line + 1, text: name.clone() });
        collect(symbol.children.as_deref().unwrap_or_default(), path, &name, found);
    }
}

#[cfg(test)]
mod tests {
    use super::comment_toggled;

    fn toggled(text: &str, comment: &str) -> String {
        let mut start = 0;
        let lines: Vec<(usize, String)> = text
            .lines()
            .map(|line| {
                start += line.len() + 1;
                (start - line.len() - 1, line.to_owned())
            })
            .collect();
        let mut text = text.to_owned();
        for (range, new) in comment_toggled(&lines, comment).into_iter().rev() {
            text.replace_range(range, &new);
        }
        text
    }

    #[test]
    fn comments_go_in_at_the_shallowest_line_and_come_out_again() {
        let code = "  if a {\n\n      b();\n  }";
        let commented = "  // if a {\n\n  //     b();\n  // }";
        assert_eq!(toggled(code, "//"), commented);
        assert_eq!(toggled(commented, "//"), code);
        assert_eq!(toggled("a\n// b", "//"), "// a\n// // b");
        assert_eq!(toggled("<p>\n  <b/>", "<!-- -->"), "<!-- <p> -->\n<!--   <b/> -->");
        assert_eq!(toggled("<!-- <p> -->\n<!--   <b/> -->", "<!-- -->"), "<p>\n  <b/>");
    }
}
