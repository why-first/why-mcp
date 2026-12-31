//! The Model Context Protocol over standard input and output: newline-delimited JSON-RPC 2.0.
//!
//! Only what a tool server needs: initialize, ping, tools/list and tools/call. Nothing but protocol messages is
//! written to standard output; diagnostics go to standard error.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{Sender, channel};
use std::thread;

use serde_json::{Value, json};

use crate::config::Repo;
use crate::fresh::{Built, build, fingerprint};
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

enum Event {
    Line(std::io::Result<String>),
    End,
    Built(String, Option<Box<Built>>),
}

fn read_lines(input: impl Read, events: &Sender<Event>) {
    for line in BufReader::new(input).lines() {
        if events.send(Event::Line(line)).is_err() {
            return;
        }
    }
    let _ = events.send(Event::End); // the server may have stopped already
}

fn build_in_background(repo: Repo, events: Sender<Event>) {
    thread::spawn(move || {
        let graph = build(&repo, fingerprint(&repo)).map(Box::new);
        let _ = events.send(Event::Built(repo.name, graph)); // the server may have stopped already
    });
}

/// The repositories that a message has to wait for; only tool calls wait.
fn missing_for(server: &mut Server, message: &Value) -> BTreeSet<String> {
    if message.get("method").and_then(Value::as_str) != Some("tools/call")
        || message.get("id").is_none()
    {
        return BTreeSet::new();
    }
    let name = message["params"]["name"].as_str().unwrap_or_default();
    let arguments = message["params"]
        .get("arguments")
        .map_or_else(Json::obj, Json::from_value);
    server.missing(name, &arguments)
}

fn send(output: &mut impl Write, answer: Option<Value>) -> std::io::Result<()> {
    if let Some(answer) = answer {
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(())
}

/// Serve until standard input ends and every call is answered. The graphs are built in the background: only a
/// tool call waits, and only for the repositories it depends on.
pub fn serve(
    server: &mut Server,
    input: impl Read + Send + 'static,
    mut output: impl Write,
) -> std::io::Result<()> {
    server.plan_builds();
    let (events, received) = channel();
    let lines = events.clone();
    thread::spawn(move || read_lines(input, &lines));
    let mut waiting: Vec<Value> = Vec::new();
    let mut open = true;
    while open || !waiting.is_empty() {
        if let Some(repo) = server.next_build() {
            build_in_background(repo, events.clone());
        }
        let Ok(event) = received.recv() else { break };
        match event {
            Event::Line(line) => {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(&line) {
                    Ok(message) => {
                        let missing = missing_for(server, &message);
                        if missing.is_empty() {
                            send(&mut output, handle(server, &message))?;
                        } else {
                            server.prioritize(&missing);
                            waiting.push(message);
                        }
                    }
                    Err(e) => {
                        let answer = error(&Value::Null, -32700, &format!("parse error: {e}"));
                        send(&mut output, Some(answer))?;
                    }
                }
            }
            Event::End => open = false,
            Event::Built(name, graph) => {
                server.built(&name, graph.map(|graph| *graph));
                for message in std::mem::take(&mut waiting) {
                    if missing_for(server, &message).is_empty() {
                        send(&mut output, handle(server, &message))?;
                    } else {
                        waiting.push(message);
                    }
                }
            }
        }
    }
    Ok(())
}
