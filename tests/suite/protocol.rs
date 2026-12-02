use crate::support::{DECISION, Fixture};
use serde_json::{Value, json};
use why_mcp::mcp::{handle, serve};

fn ask(server: &mut why_mcp::tools::Server, method: &str, params: Value) -> Value {
    let mut request = json!({"jsonrpc": "2.0", "id": 7, "method": method});
    request["params"] = params;
    handle(server, &request).expect("a request is answered")
}

#[test]
fn the_handshake_negotiates_a_supported_version_and_announces_the_tools() {
    let f = Fixture::new();
    let mut server = f.server();
    let answer = ask(
        &mut server,
        "initialize",
        json!({"protocolVersion": "2025-03-26"}),
    );
    assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(answer["result"]["serverInfo"]["name"], "why");
    let answer = ask(
        &mut server,
        "initialize",
        json!({"protocolVersion": "1999-01-01"}),
    );
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    let tools = ask(&mut server, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "search",
            "find_text",
            "get",
            "neighbors",
            "related",
            "for_files",
            "read_file",
            "reindex"
        ]
    );
}

#[test]
fn notifications_get_no_answer_and_unknown_methods_an_error() {
    let f = Fixture::new();
    let mut server = f.server();
    assert!(
        handle(
            &mut server,
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .is_none()
    );
    assert_eq!(ask(&mut server, "nope", json!({}))["error"]["code"], -32601);
    assert_eq!(ask(&mut server, "ping", json!({}))["result"], json!({}));
}

#[test]
fn a_tool_call_returns_text_and_an_unknown_tool_an_error_result() {
    let f = Fixture::new();
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    let mut server = f.server();
    let ok = ask(
        &mut server,
        "tools/call",
        json!({"name": "search", "arguments": {"query": "stems", "repo": "demo"}}),
    );
    assert_eq!(ok["result"]["isError"], false);
    assert!(
        ok["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("DEC-0001 | Decision | Use Stems")
    );
    let bad = ask(
        &mut server,
        "tools/call",
        json!({"name": "unknown", "arguments": {}}),
    );
    assert_eq!(bad["result"]["isError"], true);
}

#[test]
fn the_server_answers_line_by_line_and_reports_garbage_as_a_parse_error() {
    let f = Fixture::new();
    let mut server = f.server();
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\nnot json\n\n";
    let mut output = Vec::new();
    serve(&mut server, &input[..], &mut output).unwrap();
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[1]["error"]["code"], -32700);
}
