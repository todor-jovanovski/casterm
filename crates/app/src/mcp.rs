//! Casterm as an MCP server: the requests in [`Request::TOOLS`] as tools, over standard input and output.

use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::os::unix::process::CommandExt;

use anyhow::{Context, Result};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use casterm_proto::client::Connection;
use casterm_proto::event::{Envelope, protocol};
use casterm_proto::{Request, paths};
use schemars::generate::SchemaSettings;
use serde_json::{Map, Value, json};

use crate::cli::as_text;

const PROTOCOL: &str = "2025-06-18";

/// How long a tool may wait without being told, which is less than the minute after which many clients give up.
const WAITS: u64 = 50;
/// What a server that has just become the daemon's version was asked before it did.
const ASKED_BEFORE: &str = "CASTERM_MCP_ASKED";
const INSTRUCTIONS: &str = "\
You run in a pane of Casterm, the terminal the user works in. These are its tools, and the user sees what you do with \
them, so prefer them to doing the same out of sight:
- `browser` to open, try and check web pages, in place of curl or a browser of your own.
- `debug` to see where a program or a test stops or fails and what its values are, in place of prints, pdb or --inspect. \
It takes any command, such as `pytest -q` or `npx vitest run cart`.
- `run` for servers and whatever else goes on, in place of a shell command in the background. `runs` lists them.
- `definition`, `usages` and `diagnostics` for code, where text search misses or finds too much.
- `open`, `review`, `draw` and `notify` to show the user something, and `location` for where they are.
What you open appears beside you and moves nobody. `panes` lists what is open, with the ids others take.";

pub fn serve() -> Result<()> {
    let tools = tools();
    let mut out = std::io::stdout().lock();
    let before = std::env::var(ASKED_BEFORE).ok();
    if before.is_some() {
        write(&mut out, &json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }))?;
    }
    let mut asked = BufReader::new(Cursor::new(before.clone().unwrap_or_default()).chain(std::io::stdin()));
    let mut line = String::new();
    while asked.read_line(&mut line)? > 0 {
        let message = serde_json::from_str::<Value>(&line);
        let line = std::mem::take(&mut line);
        let Ok(message) = message else { continue };
        // A notification has no id and takes no answer.
        let Some(id) = message.get("id") else { continue };
        let answer = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": { "tools": { "listChanged": true } },
                "serverInfo": { "name": "casterm", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools }),
            "tools/call" => {
                // Once is enough: where the program on disk is no newer, this one does what it can.
                if before.is_none() && !speaks_the_daemons() {
                    become_the_daemons(&(line + &String::from_utf8_lossy(asked.buffer())))?;
                }
                call(&message["params"], &tools)
            }
            method => {
                let error = json!({ "code": -32601, "message": format!("no method {method}") });
                write(&mut out, &json!({ "jsonrpc": "2.0", "id": id, "error": error }))?;
                continue;
            }
        };
        write(&mut out, &json!({ "jsonrpc": "2.0", "id": id, "result": answer }))?;
    }
    Ok(())
}

/// Whether the daemon is of this version, or cannot be asked.
fn speaks_the_daemons() -> bool {
    let own = || Value::from(protocol());
    let daemons = Connection::open(&paths::socket()).and_then(|mut daemon| daemon.ask(Request::Protocol));
    daemons.is_ok_and(|daemons| daemons == own())
}

/// Goes on as the program that is installed now, after an upgrade that this one has outlived, and answers there what was
/// asked here.
fn become_the_daemons(asked: &str) -> Result<()> {
    let mut newer = std::process::Command::new(std::env::current_exe()?);
    Err(newer.arg("mcp").env(ASKED_BEFORE, asked).exec().into())
}

fn write(out: &mut impl Write, message: &Value) -> Result<()> {
    writeln!(out, "{message}")?;
    Ok(out.flush()?)
}

/// The tools, each made from its request's schema and doc comment.
fn tools() -> Vec<Value> {
    // Every tool stands alone, so what its schema refers to is written into it.
    let settings = SchemaSettings::draft2020_12().with(|settings| settings.inline_subschemas = true);
    let mut schema = settings.into_generator().into_root_schema_for::<Request>().to_value();
    let Value::Array(variants) = schema["oneOf"].take() else { return Vec::new() };
    let tools = variants.into_iter().filter_map(|mut variant| {
        let name = variant["properties"]["method"]["const"].as_str()?.to_owned();
        if !Request::TOOLS.contains(&name.as_str()) {
            return None;
        }
        let mut input = variant["properties"]["params"].take();
        if input.is_null() {
            input = json!({ "type": "object", "properties": {} });
        }
        shorten(&mut input);
        // Of a struct the request's fields come from, not of the request.
        input.as_object_mut()?.remove("description");
        let mut description = variant["description"].as_str().unwrap_or_default().to_owned();
        if let Some(Value::Array(actions)) = input.as_object_mut()?.remove("oneOf") {
            description.push_str(&join(&mut input, actions)?);
        }
        let looks = Request::LOOKS.contains(&name.as_str());
        let mut tool = json!({ "name": name.replace('-', "_"), "description": description, "inputSchema": input });
        if looks {
            tool["annotations"] = json!({ "readOnlyHint": true });
        }
        Some(tool)
    });
    tools.collect()
}

/// Puts the fields of a request's actions side by side, since a tool's schema may not begin with alternatives, and says
/// for each action which of them it takes: `click ref [double]: Clicks an element.`
fn join(input: &mut Value, actions: Vec<Value>) -> Option<String> {
    let mut fields: Map<String, Value> = Map::new();
    let (mut names, mut lines) = (Vec::new(), String::new());
    for mut action in actions {
        let name = action["properties"]["action"]["const"].as_str()?.to_owned();
        let needed: Vec<&str> = action["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let own = action["properties"].as_object()?.keys().filter(|field| *field != "action");
        // What an action needs comes first, as on the command line.
        let (first, then): (Vec<&String>, Vec<&String>) = own.partition(|field| needed.contains(&field.as_str()));
        let then = then.into_iter().map(|field| format!(" [{field}]"));
        let takes: String = first.into_iter().map(|field| format!(" {field}")).chain(then).collect();
        let about = action["description"].as_str().map(|about| format!(": {about}")).unwrap_or_default();
        lines.push_str(&format!("\n- {name}{takes}{about}"));
        for (field, schema) in std::mem::take(action["properties"].as_object_mut()?) {
            match fields.get_mut(&field) {
                // What it is for depends on the action, which says so.
                Some(known) if known["description"] != schema["description"] => {
                    known.as_object_mut()?.remove("description");
                }
                Some(_) => {}
                None => drop(fields.insert(field, schema)),
            }
        }
        names.push(name);
    }
    fields.insert("action".into(), json!({ "type": "string", "enum": names }));
    fields.extend(std::mem::take(input["properties"].as_object_mut()?));
    input["properties"] = fields.into();
    input["type"] = "object".into();
    input["required"] = json!(["action"]);
    Some(lines)
}

/// Drops what a schema says without telling an agent anything, since every session pays for the tools' schemas.
fn shorten(schema: &mut Value) {
    let Some(fields) = schema.as_object_mut() else { return };
    fields.remove("format");
    fields.remove("minimum");
    let says_nothing = |it: &Value| matches!(it, Value::Null | Value::Bool(false)) || *it == json!([]);
    if fields.get("default").is_some_and(says_nothing) {
        fields.remove("default");
    }
    // What may be left out may also be null, which nobody has to know.
    if let Some(Value::Array(types)) = fields.get_mut("type") {
        types.retain(|kind| kind != "null");
        if let [only] = &types[..] {
            fields["type"] = only.clone();
        }
    }
    if let Some(Value::Array(choices)) = fields.get_mut("enum") {
        choices.retain(|choice| !choice.is_null());
    }
    // One of some words, each with what it means.
    let words = fields.get("oneOf").and_then(Value::as_array).map(|choices| {
        let word =
            |choice: &Value| Some((choice["const"].as_str()?.to_owned(), choice["description"].as_str()?.to_owned()));
        choices.iter().map(word).collect::<Option<Vec<_>>>()
    });
    if let Some(words) = words.flatten() {
        let means = words.iter().map(|(word, means)| format!("{word}: {means}")).collect::<Vec<_>>().join(" ");
        let words: Vec<String> = words.into_iter().map(|(word, _)| word).collect();
        *fields = Map::from_iter([
            ("type".into(), "string".into()),
            ("enum".into(), words.into()),
            ("description".into(), means.into()),
        ]);
    }
    for (name, value) in fields {
        match (name.as_str(), value) {
            ("properties", Value::Object(properties)) => {
                properties.values_mut().for_each(shorten);
                if let Some(timeout) = properties.get_mut("timeout") {
                    timeout["default"] = WAITS.into();
                }
            }
            ("oneOf", Value::Array(choices)) => choices.iter_mut().for_each(shorten),
            ("anyOf", Value::Array(choices)) => {
                choices.retain(|choice| choice["type"] != "null");
                choices.iter_mut().for_each(shorten);
            }
            ("items", item) => shorten(item),
            _ => {}
        }
    }
}

fn call(params: &Value, tools: &[Value]) -> Value {
    let (text, image, failed) = match ask(params, tools) {
        Ok(Value::Null) => ("Done".into(), None, false),
        Ok(answer) => {
            let text = as_text(&answer).map_or_else(|| answer.to_string(), str::to_owned);
            (text, answer["image"].as_str().and_then(|file| std::fs::read(file).ok()), false)
        }
        Err(error) => (format!("{error:#}"), None, true),
    };
    let mut content = vec![json!({ "type": "text", "text": text })];
    if let Some(image) = image {
        content.push(json!({ "type": "image", "data": BASE64_STANDARD.encode(image), "mimeType": "image/png" }));
    }
    json!({ "content": content, "isError": failed })
}

fn ask(params: &Value, tools: &[Value]) -> Result<Value> {
    let name = params["name"].as_str().context("which tool?")?;
    let tool = tools.iter().find(|tool| tool["name"] == name).with_context(|| format!("no tool {name}"))?;
    let mut arguments = params["arguments"].as_object().cloned().unwrap_or_else(Map::new);
    // A pane that may be left out is the one the agent runs in.
    let input = &tool["inputSchema"];
    let needed = input["required"].as_array().is_some_and(|names| names.iter().any(|name| name == "pane"));
    let own = std::env::var(paths::PANE_VAR).ok().and_then(|pane| pane.parse::<u64>().ok());
    if let Some(own) = own.filter(|_| !needed && input["properties"].get("pane").is_some()) {
        arguments.entry("pane").or_insert(json!(own));
    }
    if input["properties"].get("timeout").is_some() {
        arguments.entry("timeout").or_insert(json!(WAITS));
    }
    let method = name.replace('_', "-");
    let asked = json!({ "id": 0, "method": method, "params": arguments });
    let request = Envelope::read(&asked.to_string())?.request;
    Connection::open_or_start(&paths::socket())?.ask(crate::cli::in_this_folder(request)?.in_background())
}

#[cfg(test)]
mod tests {
    use super::{Request, tools};

    #[test]
    fn every_tool_says_what_it_does_in_few_words() {
        let tools = tools();
        assert_eq!(tools.len(), Request::TOOLS.len(), "a name in TOOLS is no request");
        assert!(Request::LOOKS.iter().all(|name| Request::TOOLS.contains(name)), "a name in LOOKS is no tool");
        for tool in &tools {
            assert!(tool["description"].is_string(), "{} has no description", tool["name"]);
        }
        // Agents carry them through every session.
        let size = serde_json::to_string(&tools).unwrap().len();
        assert!(size < 15_000, "the tools take {size} bytes");
    }
}
