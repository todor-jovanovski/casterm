//! A debugged program as agents read it: where it is stopped and what is around that, what its variables hold, and what
//! it wrote since they asked last.

use std::path::Path;
use std::pin::Pin;

use anyhow::{Context, Result, anyhow};
use casterm_proto::debugger::{DebuggerState, Frame, Program, Variable};
use serde_json::{Value, json};

use super::{Connection, Debugger};
use crate::wire::lock;

/// How much of each an answer has room for.
const FRAMES: usize = 10;
const VARIABLES: usize = 60;
const MEMBERS: usize = 12;
const VALUE: usize = 200;
const WRITTEN: usize = 4_000;
/// How many lines are shown before and after the one it is stopped at.
const AROUND: usize = 3;
/// Folders with what others wrote.
const FOREIGN: [&str; 4] = ["node_modules", "site-packages", ".venv", "vendor"];

impl Debugger {
    /// Where the program of a project is, as an answer to whatever moved it.
    pub async fn told(&self, folder: &Path) -> Result<Value> {
        self.look(folder, None, false).await
    }

    /// Where the program of a project is, with the variables of a place in its stack, and every breakpoint or only
    /// those that are not set.
    pub async fn look(&self, folder: &Path, frame: Option<usize>, whole: bool) -> Result<Value> {
        let state = self.state();
        let Some(program) = state.program(folder) else {
            let text = format!("Nothing is debugged in this project.\n{}", breakpoints(&state, folder, true));
            return Ok(json!({ "text": text.trim() }));
        };
        let mut parts = vec![head(program)];
        if program.stopped.is_some() {
            let place = frame.unwrap_or_else(|| own_place(program));
            let at = program.frames.get(place).with_context(|| format!("the stack has no place {place}"))?;
            parts.extend(around(at));
            parts.push(stack(program, place));
            let (_, connection, _) = self.stopped(folder)?;
            let variables = if place == 0 { program.variables.clone() } else { connection.locals(at.id).await };
            let variables = connection.opened(&variables, 1).await;
            parts.extend((!variables.is_empty()).then(|| format!("Variables:\n{}", variables.join("\n"))));
        }
        parts.push(breakpoints(&state, &program.root, whole));
        parts.extend(self.unread(program));
        parts.retain(|part| !part.is_empty());
        Ok(json!({ "text": parts.join("\n\n"), "stopped": program.stopped, "runs": program.runs }))
    }

    /// The value of an expression at a place in the stack, with what it holds.
    pub async fn evaluate(&self, folder: &Path, expression: &str, frame: Option<usize>) -> Result<Value> {
        let (_, connection, _) = self.stopped(folder)?;
        let state = self.state();
        let program = state.program(folder).context("nothing is being debugged")?;
        let place = frame.unwrap_or_else(|| own_place(program));
        let frame = program.frames.get(place).with_context(|| format!("the stack has no place {place}"))?;
        let arguments = json!({ "expression": expression, "frameId": frame.id, "context": "repl" });
        let value = connection.ask("evaluate", arguments).await;
        // Where in the debugger's own code it went wrong is of no use.
        let value = value.map_err(|error| anyhow!("{}", first_line(&error.to_string())))?;
        let variable = Variable {
            name: expression.into(),
            value: value["result"].as_str().unwrap_or_default().into(),
            kind: value["type"].as_str().map(Into::into),
            reference: value["variablesReference"].as_i64().unwrap_or(0),
        };
        let mut answer = json!(variable);
        let text = connection.opened(&[variable], 2).await.join("\n");
        answer["text"] = json!(text.trim_start());
        Ok(answer)
    }

    /// What a program wrote that no agent has read.
    fn unread(&self, program: &Program) -> Option<String> {
        let mut outputs = lock(&self.0.outputs);
        let output = outputs.get_mut(&program.root)?;
        let unread = output.written - output.read;
        output.read = output.written;
        let from = program.output.len().saturating_sub(unread.min(WRITTEN));
        let words = program.output[program.output.ceil_char_boundary(from)..].trim_end();
        let which = if unread > WRITTEN { "The last of what it wrote" } else { "It wrote" };
        (!words.trim().is_empty()).then(|| format!("{which} since you last asked:\n{words}"))
    }
}

impl Connection {
    /// Variables as lines, each with what it holds under it, as deep as `depth` says.
    async fn opened(&self, variables: &[Variable], depth: usize) -> Vec<String> {
        let mut lines = Vec::new();
        self.open(variables, depth, "  ", &mut lines).await;
        if lines.len() > VARIABLES {
            let more = lines.split_off(VARIABLES).len();
            lines.push(format!("  and {more} more lines; `eval` shows one of them"));
        }
        lines
    }

    fn open<'a>(
        &'a self,
        variables: &'a [Variable],
        depth: usize,
        indent: &'a str,
        lines: &'a mut Vec<String>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            for variable in variables.iter().filter(|it| is_own(it)) {
                if lines.len() > VARIABLES {
                    break;
                }
                lines.push(format!("{indent}{}", said(variable)));
                if depth == 0 || variable.reference <= 0 || says_all(&variable.value) {
                    continue;
                }
                let mut members = self.variables(variable.reference).await.unwrap_or_default();
                let more = members.len().saturating_sub(MEMBERS);
                members.truncate(MEMBERS);
                let deeper = format!("{indent}  ");
                self.open(&members, depth - 1, &deeper, lines).await;
                if more > 0 {
                    lines.push(format!("{deeper}and {more} more"));
                }
            }
        })
    }
}

fn first_line(error: &str) -> &str {
    error.trim_start_matches("error: ").lines().next().unwrap_or_default()
}

/// Whether a variable holds something of the program's own: not its code, nor what the debugger puts beside the rest.
fn is_own(variable: &Variable) -> bool {
    const CODE: [&str; 6] = ["function", "class", "module", "type", "method", "global"];
    let kind = variable.kind.as_deref().unwrap_or_default().to_lowercase();
    // An exception is what it is stopped for already.
    if ["Static members", "$exception", "length"].contains(&variable.name.as_str()) {
        return false;
    }
    // What holds functions is a library.
    let is_code = CODE.contains(&kind.as_str()) || kind.contains("builtin_function") || variable.value.contains(": ƒ");
    !is_code && !variable.name.starts_with("[[") && !variable.name.ends_with(" variables")
}

fn said(variable: &Variable) -> String {
    let value = variable.value.split_whitespace().collect::<Vec<_>>().join(" ");
    let value = match value.char_indices().nth(VALUE) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value,
    };
    let kind = variable.kind.as_ref().filter(|_| value.is_empty()).map(|kind| format!("({kind})"));
    format!("{} = {}", variable.name, kind.unwrap_or(value))
}

/// Whether a value tells what it holds, which some debuggers do and others only tell the type or the size.
fn says_all(value: &str) -> bool {
    !value.contains('…') && !value.contains("...") && (value.contains(": ") || value.contains(", "))
}

fn head(program: &Program) -> String {
    let name = &program.name;
    match (&program.stopped, program.exit_code) {
        (Some(why), _) => match program.place() {
            Some((path, line)) => format!("{name} is stopped at {}: {why}", place(path, line, &program.root)),
            None => format!("{name} is stopped: {why}"),
        },
        (None, _) if program.runs => format!("{name} is running; `wait` waits for its next stop"),
        (None, Some(code)) => format!("{name} has ended with exit code {code}"),
        (None, None) => format!("{name} has ended"),
    }
}

/// A place in a file, by its path in the project where it is in it.
fn place(path: &Path, line: u32, root: &Path) -> String {
    format!("{}:{line}", path.strip_prefix(root).unwrap_or(path).display())
}

/// The lines around the one a frame is at.
fn around(frame: &Frame) -> Option<String> {
    let text = std::fs::read_to_string(frame.path.as_ref()?).ok()?;
    let at = (frame.line as usize).checked_sub(1)?;
    let first = at.saturating_sub(AROUND);
    let lines = text.lines().enumerate().skip(first).take(at + AROUND + 1 - first).map(|(index, line)| {
        let mark = if index == at { ">" } else { " " };
        format!("{mark} {:>4}  {line}", index + 1)
    });
    Some(lines.collect::<Vec<_>>().join("\n"))
}

/// Whether a place in the stack is in the project, rather than in what others wrote.
fn is_in_project(frame: &Frame, program: &Program) -> bool {
    let own = frame.path.as_ref().and_then(|path| path.strip_prefix(&program.root).ok());
    own.is_some_and(|path| !path.components().any(|part| FOREIGN.iter().any(|it| part.as_os_str() == *it)))
}

/// Where in the stack the project's own code is, which is what matters where a library threw something.
fn own_place(program: &Program) -> usize {
    program.frames.iter().position(|frame| is_in_project(frame, program)).unwrap_or_default()
}

/// The stack without what others wrote, unless there is nothing else, each place by its number.
fn stack(program: &Program, at: usize) -> String {
    let is_own = |frame: &Frame| is_in_project(frame, program);
    let has_own = program.frames.iter().any(is_own);
    let shown = program.frames.iter().enumerate();
    let shown = shown.filter(|(index, frame)| *index == 0 || *index == at || !has_own || is_own(frame)).take(FRAMES);
    let lines: Vec<String> = shown
        .map(|(index, frame)| {
            let path = frame.path.as_ref().map(|path| format!(", {}", place(path, frame.line, &program.root)));
            let mark = if index == at { ">" } else { " " };
            format!("{mark} {index} {}{}", frame.name, path.unwrap_or_default())
        })
        .collect();
    let more = program.frames.len() - lines.len();
    let more = (more > 0).then(|| format!("\n    and {more} more, of others"));
    format!("Stack:\n{}{}", lines.join("\n"), more.unwrap_or_default())
}

/// The breakpoints in a project, or those that the debugger could not set.
fn breakpoints(state: &DebuggerState, root: &Path, whole: bool) -> String {
    let runs = state.program(root).is_some_and(|program| program.runs);
    let own = state.breakpoints.iter().filter(|it| it.path.starts_with(root) && (whole || runs && !it.verified));
    let lines: Vec<String> = own
        .map(|it| {
            let condition = it.condition.as_ref().map(|condition| format!(" where {condition}"));
            let log = it.log.as_ref().map(|log| format!(" writes \"{log}\""));
            let unset = (runs && !it.verified).then(|| " (not reached by what has loaded so far)".to_owned());
            let more: String = [condition, log, unset].into_iter().flatten().collect();
            format!("{}{more}", place(&it.path, it.line, root))
        })
        .collect();
    if lines.is_empty() { String::new() } else { format!("Breakpoints: {}", lines.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(name: &str, path: &str, line: u32) -> Frame {
        Frame { id: 1, name: name.into(), path: Some(path.into()), line }
    }

    #[test]
    fn the_stack_has_the_project_and_counts_the_rest() {
        let frames = vec![
            frame("total", "/shop/src/cart.ts", 8),
            frame("emit", "<node_internals>/events", 514),
            frame("run", "/shop/node_modules/x/index.js", 2),
            frame("main", "/shop/src/main.ts", 3),
        ];
        let mut program = Program { root: "/shop".into(), frames, ..Program::default() };
        let shown = "Stack:\n> 0 total, src/cart.ts:8\n  3 main, src/main.ts:3\n    and 2 more, of others";
        assert_eq!(stack(&program, 0), shown);
        assert_eq!(own_place(&program), 0);
        program.frames.swap(0, 1);
        assert_eq!(own_place(&program), 1);
        program.root = "/elsewhere".into();
        assert_eq!(stack(&program, 0).lines().count(), 5);
    }

    #[test]
    fn a_value_is_opened_where_it_does_not_say_what_it_holds() {
        assert!(says_all("{id: 1, name: 'Shoes'}") && says_all("[1, 2]"));
        assert!(!says_all("(2) [{…}, {…}]") && !says_all("size=2") && !says_all("{Shop.Cart}"));
        let variable = |name: &str| Variable { name: name.into(), value: "a\n  b".into(), kind: None, reference: 0 };
        assert_eq!(said(&variable("x")), "x = a b");
        assert!(!is_own(&variable("[[Prototype]]")) && !is_own(&variable("special variables")));
        assert!(
            !is_own(&Variable { kind: Some("Function".into()), ..variable("total") }) && is_own(&variable("total"))
        );
    }
}
