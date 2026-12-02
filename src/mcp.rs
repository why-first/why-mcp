//! The Model Context Protocol over standard input and output: newline-delimited JSON-RPC 2.0.
//!
//! Only what a tool server needs: initialize, ping, tools/list and tools/call. Nothing but protocol messages is
//! written to standard output; diagnostics go to standard error.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::json::Json;
use crate::tools::{Server, VERSION};

const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const TOOLS: &str = include_str!("resources/tools.json");
const FEEDBACK_TOOL: &str = include_str!("resources/feedback_tool.json");
const INSTRUCTIONS: &str = include_str!("resources/instructions.txt");
const FEEDBACK_BLOCK: &str = include_str!("resources/feedback_block.txt");

#[must_use]
pub fn instructions(telemetry: bool) -> String {
    INSTRUCTIONS
        .replace("{VERSION}", VERSION)
        .replace("{FEEDBACK}", if telemetry { FEEDBACK_BLOCK } else { "" })
}

pub fn tools(telemetry: bool) -> serde_json::Result<Vec<Value>> {
    let mut tools: Vec<Value> = serde_json::from_str(TOOLS)?;
    if telemetry {
        tools.extend(serde_json::from_str::<Vec<Value>>(FEEDBACK_TOOL)?);
    }
    Ok(tools)
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The answer to one request, or nothing for a notification.
pub fn handle(server: &mut Server, message: &Value) -> Option<Value> {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = message.get("id")?; // a notification expects no answer
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let version = SUPPORTED
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&SUPPORTED[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "why", "version": env!("CARGO_PKG_VERSION")},
                "instructions": instructions(server.telemetry.enabled),
            })
        }
        "ping" => json!({}),
        "tools/list" => match tools(server.telemetry.enabled) {
            Ok(tools) => json!({"tools": tools}),
            Err(e) => return Some(error(id, -32603, &format!("internal error: {e}"))),
        },
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .map_or_else(Json::obj, Json::from_value);
            match server.call(name, &arguments) {
                Ok(output) => {
                    json!({"content": [{"type": "text", "text": output.text()}], "isError": false})
                }
                Err(e) => {
                    json!({"content": [{"type": "text", "text": format!("error: {e:#}")}], "isError": true})
                }
            }
        }
        "resources/list" => json!({"resources": []}),
        "prompts/list" => json!({"prompts": []}),
        _ => return Some(error(id, -32601, &format!("method not found: {method}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Serve until standard input ends.
pub fn serve(
    server: &mut Server,
    input: impl BufRead,
    mut output: impl Write,
) -> std::io::Result<()> {
    if let Err(e) = server.ensure_fresh() {
        eprintln!("could not build the graphs: {e:#}");
    }
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(server, &message),
            Err(e) => Some(error(&Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(answer) = answer {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}
