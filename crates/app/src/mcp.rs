//! Casterm as an MCP server: the requests in [`Request::TOOLS`] as tools, over standard input and output.

use std::io::{BufRead, Write};

use anyhow::{Context, Result};
use casterm_proto::client::Connection;
use casterm_proto::event::Envelope;
use casterm_proto::{Request, paths};
use schemars::generate::SchemaSettings;
use serde_json::{Map, Value, json};

use crate::cli::as_text;

const PROTOCOL: &str = "2025-06-18";

pub fn serve() -> Result<()> {
    let tools = tools();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(message) = serde_json::from_str::<Value>(&line?) else { continue };
        // A notification has no id and takes no answer.
        let Some(id) = message.get("id") else { continue };
        let answer = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "casterm", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Casterm is the terminal the user works in. These tools open panes beside you, run \
                    and debug the project, ask its language servers, and use the board, notes, canvas and browser \
                    the user sees.",
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools }),
            "tools/call" => call(&message["params"], &tools),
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
        Some(json!({
            "name": name.replace('-', "_"),
            "description": variant["description"].take(),
            "inputSchema": input,
        }))
    });
    tools.collect()
}

/// Drops what a schema says without telling an agent anything, since every session pays for the tools' schemas.
fn shorten(schema: &mut Value) {
    let Some(fields) = schema.as_object_mut() else { return };
    fields.remove("format");
    fields.remove("minimum");
    if matches!(fields.get("default"), Some(Value::Null | Value::Bool(false))) {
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
    for (name, value) in fields {
        match (name.as_str(), value) {
            ("properties", Value::Object(properties)) => properties.values_mut().for_each(shorten),
            ("anyOf" | "oneOf", Value::Array(choices)) => {
                choices.retain(|choice| choice["type"] != "null");
                choices.iter_mut().for_each(shorten);
            }
            ("items", item) => shorten(item),
            _ => {}
        }
    }
}

fn call(params: &Value, tools: &[Value]) -> Value {
    let (text, failed) = match ask(params, tools) {
        Ok(Value::Null) => ("Done".into(), false),
        Ok(answer) => (as_text(&answer).map_or_else(|| answer.to_string(), str::to_owned), false),
        Err(error) => (format!("{error:#}"), true),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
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
    let method = name.replace('_', "-");
    let asked = json!({ "id": 0, "method": method, "params": arguments });
    let request = Envelope::read(&asked.to_string())?.request;
    Connection::open_or_start(&paths::socket())?.ask(crate::cli::in_this_folder(request)?)
}

#[cfg(test)]
mod tests {
    use super::{Request, tools};

    #[test]
    fn every_tool_says_what_it_does_in_few_words() {
        let tools = tools();
        assert_eq!(tools.len(), Request::TOOLS.len(), "a name in TOOLS is no request");
        for tool in &tools {
            assert!(tool["description"].is_string(), "{} has no description", tool["name"]);
        }
        // Agents carry them through every session.
        let size = serde_json::to_string(&tools).unwrap().len();
        assert!(size < 15_000, "the tools take {size} bytes");
    }
}
