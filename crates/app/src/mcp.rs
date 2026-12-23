//! Casterm as an MCP server: the requests in [`Request::TOOLS`] as tools, over standard input and output.

use std::io::{BufRead, Write};

use anyhow::{Context, Result};
use casterm_proto::client::Connection;
use casterm_proto::{Request, paths};
use serde_json::{Map, Value, json};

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
            "tools/call" => call(&message["params"]),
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
    let schema = serde_json::to_value(schemars::schema_for!(Request)).unwrap_or_default();
    let definitions = schema.get("$defs").cloned();
    let variants = schema["oneOf"].as_array().cloned().unwrap_or_default();
    variants
        .iter()
        .filter_map(|variant| {
            let name = variant["properties"]["method"]["const"].as_str()?;
            Request::TOOLS.contains(&name).then(|| {
                let params = variant["properties"].get("params").cloned();
                let mut input = params.unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                if let (Some(input), Some(definitions)) = (input.as_object_mut(), &definitions) {
                    input.insert("$defs".into(), definitions.clone());
                }
                json!({ "name": name.replace('-', "_"), "description": variant["description"], "inputSchema": input })
            })
        })
        .collect()
}

fn call(params: &Value) -> Value {
    let (text, failed) = match ask(params) {
        Ok(Value::Null) => ("Done".into(), false),
        Ok(Value::String(text)) => (text, false),
        Ok(value) => (value.to_string(), false),
        Err(error) => (format!("{error:#}"), true),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
}

fn ask(params: &Value) -> Result<Value> {
    let method = params["name"].as_str().context("which tool?")?.replace('_', "-");
    let mut arguments = params["arguments"].as_object().cloned().unwrap_or_else(Map::new);
    // "Beside you" is beside the pane the agent runs in, unless it names another.
    let own = std::env::var(paths::PANE_VAR).ok().and_then(|pane| pane.parse::<u64>().ok());
    if let Some(own) = own.filter(|_| matches!(method.as_str(), "split" | "new-tab" | "open" | "notify" | "close")) {
        arguments.entry("pane").or_insert(json!(own));
    }
    let request: Request = serde_json::from_value(json!({ "method": method, "params": arguments }))?;
    Connection::open_or_start(&paths::socket())?.ask(crate::cli::in_this_folder(request)?)
}
