use std::fs;

use crate::support::{COMPONENT, DECISION, Fixture};
use why_mcp::json::Json;
use why_mcp::tools::Server;

fn call(server: &mut Server, tool: &str, arguments: &[(&str, Json)]) -> String {
    let mut args = Json::obj();
    for (k, v) in arguments {
        args.set(k, v.clone());
    }
    server
        .call(tool, &args)
        .map_or_else(|e| format!("error: {e}"), |o| o.text())
}

fn served() -> (Fixture, Server) {
    let f = Fixture::new();
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    f.write("README.md", "# Demo\n");
    f.write("docs/guide.md", "# Guide\n");
    f.write("notes/secret.md", "# Secret\n");
    f.declare(&[("docs", &["README.md", "docs/**"])]);
    let server = f.server();
    (f, server)
}

fn read(server: &mut Server, path: &str) -> String {
    call(
        server,
        "read_file",
        &[("path", Json::str(path)), ("repo", Json::str("demo"))],
    )
}

// @verifies REQ-0011
#[test]
fn files_inside_why_and_listed_documentation_can_be_read() {
    let (_f, mut server) = served();
    assert!(read(&mut server, "why/decisions/DEC-0001.yaml").contains("Use Stems"));
    assert_eq!(read(&mut server, "docs/guide.md"), "# Guide\n");
    assert_eq!(read(&mut server, "README.md"), "# Demo\n");
}

// @verifies REQ-0011
#[test]
fn other_files_and_paths_outside_the_repository_cannot_be_read() {
    let (_f, mut server) = served();
    for path in [
        "notes/secret.md",
        "../outside.txt",
        "why/../notes/secret.md",
        "/etc/passwd",
    ] {
        assert!(read(&mut server, path).starts_with("error:"), "{path}");
    }
}

// @verifies REQ-0011
#[test]
fn a_directory_lists_its_entries_only_when_it_holds_readable_files() {
    let (_f, mut server) = served();
    assert_eq!(read(&mut server, "docs"), "guide.md");
    assert!(read(&mut server, "notes").starts_with("error:"));
}

// @verifies REQ-0004
// @verifies REQ-0011
#[test]
fn get_with_a_qualified_document_path_names_read_file() {
    let (_f, mut server) = served();
    let answer = call(
        &mut server,
        "get",
        &[
            ("id", Json::str("demo:docs/guide.md")),
            ("repo", Json::str("demo")),
        ],
    );
    assert!(
        answer.contains("read_file(path='docs/guide.md', repo='demo')"),
        "{answer}"
    );
}

// @verifies REQ-0029
#[test]
fn get_states_each_list_of_a_component_once() {
    let f = Fixture::new();
    f.requirement(1, "Answer Queries", "Answer queries.", "");
    f.write(
        "why/components/COMP-0001.yaml",
        &COMPONENT.replace("- REQ-0001\n", "- REQ-0001\n- gone:REQ-0009\n"),
    );
    f.write("src/search.rs", "");
    f.declare(&[]);
    let mut server = f.server();
    let text = call(
        &mut server,
        "get",
        &[("repo", Json::str("demo")), ("id", Json::str("COMP-0001"))],
    );
    for stated in ["src/search.rs", "REQ-0001", "gone:REQ-0009"] {
        assert_eq!(text.matches(stated).count(), 1, "{stated}: {text}");
    }
    assert!(text.contains("COMP-0001 -REALIZES-> REQ-0001"), "{text}");
    assert!(!text.contains("\"requirements\""), "{text}");
    for kept in [
        "Parses queries.",
        "Indexing.",
        "Write files.",
        "\"depends_on\": []",
    ] {
        assert!(text.contains(kept), "{kept}: {text}");
    }
}

// @verifies REQ-0019
#[test]
fn a_contract_names_its_api_version_and_outlines_a_large_schema() {
    let f = Fixture::new();
    f.write(
        "why/contracts/demo/api.yaml",
        "id: API-0001\nname: Demo\nversion: 1\ncontracts:\n- id: CON-0001\n  name: Document\n  document: document.md\n  schema: document.schema.json\n  requirements: []\n",
    );
    f.write("why/contracts/demo/document.md", "# Document\n");
    let properties: String = (0..80)
        .map(|n| format!("\"field_{n}\": {{\"type\": \"string\", \"description\": \"A long description of the field\"}}"))
        .collect::<Vec<_>>()
        .join(",");
    f.write(
        "why/contracts/demo/document.schema.json",
        &format!("{{\"title\": \"Demo\", \"type\": \"object\", \"required\": [\"field_1\"], \"properties\": {{{properties}}}}}"),
    );
    f.declare(&[]);
    let mut server = f.server();
    let text = call(
        &mut server,
        "get",
        &[("repo", Json::str("demo")), ("id", Json::str("CON-0001"))],
    );
    assert!(text.contains("\"api\": \"API-0001\""), "{text}");
    assert!(text.contains("\"api_version\": 1"), "{text}");
    assert!(text.contains("schema_summary"), "{text}");
    assert!(text.contains("field_79"), "{text}");
    assert!(!text.contains("A long description"), "{text}");
}

// @verifies REQ-0019
#[test]
fn a_contract_reaches_its_resources_through_the_graph() {
    let f = Fixture::new();
    f.write(
        "why/contracts/demo/api.yaml",
        "id: API-0001\nname: Demo\nversion: 1\ncontracts:\n- id: CON-0001\n  name: Document\n  document: document.md\n  resources:\n  - vectors.json\n  requirements: []\n",
    );
    f.write("why/contracts/demo/document.md", "# Document\n");
    f.write("why/contracts/demo/vectors.json", "[]");
    f.declare(&[]);
    let mut server = f.server();
    let text = call(
        &mut server,
        "neighbors",
        &[
            ("repo", Json::str("demo")),
            ("ids", Json::Arr(vec![Json::str("CON-0001")])),
        ],
    );
    assert!(text.contains("why/contracts/demo/vectors.json"), "{text}");
}

// @verifies REQ-0001
#[test]
fn a_session_never_changes_the_served_repository() {
    let (f, mut server) = served();
    let before = tree(&f.root);
    for tool in [
        "search",
        "find_text",
        "get",
        "neighbors",
        "related",
        "for_files",
        "read_file",
        "reindex",
    ] {
        call(
            &mut server,
            tool,
            &[
                ("repo", Json::str("demo")),
                ("query", Json::str("stems")),
                ("text", Json::str("Docker")),
                ("id", Json::str("DEC-0001")),
                ("path", Json::str("README.md")),
            ],
        );
    }
    assert_eq!(tree(&f.root), before);
}

fn visit(base: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::path);
    for e in entries {
        let path = e.path();
        if path.is_dir() {
            visit(base, &path, out);
        } else {
            out.push((
                path.strip_prefix(base).unwrap().display().to_string(),
                fs::read(&path).unwrap(),
            ));
        }
    }
}

fn tree(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    visit(root, root, &mut out);
    out
}

// @verifies REQ-0013
#[test]
fn the_feedback_tool_exists_only_when_telemetry_is_on() {
    let (_f, mut server) = served();
    assert!(!server.telemetry.enabled);
    assert!(
        call(
            &mut server,
            "feedback",
            &[("issue", Json::str("#1")), ("helpful", Json::str("yes"))]
        )
        .contains("unknown tool")
    );
    let names: Vec<String> = why_mcp::mcp::tools(false)
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    assert!(!names.contains(&"feedback".to_string()));
    let on: Vec<String> = why_mcp::mcp::tools(true)
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    assert!(on.contains(&"feedback".to_string()));
    assert!(
        !why_mcp::mcp::instructions(false).contains("FEEDBACK")
            && why_mcp::mcp::instructions(true).contains("FEEDBACK")
    );
}

fn recording() -> (tempfile::TempDir, Server) {
    let (_f, mut server) = served();
    let dir = tempfile::tempdir().unwrap();
    server.telemetry = why_mcp::telemetry::Telemetry::in_directory(true, dir.path().join("data"));
    (dir, server)
}

fn feedback(server: &mut Server, fields: &[(&str, &str)]) -> String {
    let args: Vec<(&str, Json)> = fields.iter().map(|(k, v)| (*k, Json::str(*v))).collect();
    call(server, "feedback", &args)
}

// @verifies REQ-0013
#[test]
fn feedback_without_any_text_is_refused_with_what_to_add_and_not_recorded() {
    let (dir, mut server) = recording();
    for fields in [
        vec![("issue", "#1"), ("helpful", "no")],
        vec![("issue", "#1"), ("helpful", "yes"), ("comment", "  \n")],
    ] {
        let answer = feedback(&mut server, &fields);
        assert!(
            answer.starts_with("error:")
                && answer.contains("comment")
                && answer.contains("found_via_mcp")
                && answer.contains("missed"),
            "{answer}"
        );
    }
    assert!(!dir.path().join("data/feedback.jsonl").exists());
}

// @verifies REQ-0013
#[test]
fn feedback_with_text_in_any_of_the_three_fields_is_recorded() {
    let (dir, mut server) = recording();
    for field in ["comment", "found_via_mcp", "missed"] {
        let answer = feedback(
            &mut server,
            &[("issue", "#2"), ("helpful", "partly"), (field, "REQ-0001")],
        );
        assert!(answer.contains("recorded"), "{answer}");
    }
    let answer = feedback(
        &mut server,
        &[
            ("issue", "#3"),
            ("helpful", "no"),
            ("comment", "Not used: hook work."),
        ],
    );
    assert!(answer.contains("recorded"), "{answer}");
    let text = fs::read_to_string(dir.path().join("data/feedback.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 4);
}

// @verifies REQ-0030
#[test]
fn feedback_with_an_unknown_helpful_value_is_refused_and_not_recorded() {
    let (dir, mut server) = recording();
    for helpful in ["", "maybe", "Yes", "yes "] {
        let answer = feedback(
            &mut server,
            &[("issue", "#1"), ("helpful", helpful), ("comment", "text")],
        );
        assert!(
            answer.starts_with("error:") && answer.contains("yes, partly or no"),
            "{helpful:?}: {answer}"
        );
    }
    assert!(!dir.path().join("data/feedback.jsonl").exists());
}

// @verifies REQ-0030
#[test]
fn feedback_with_each_known_helpful_value_is_recorded() {
    let (dir, mut server) = recording();
    for helpful in ["yes", "partly", "no"] {
        let answer = feedback(
            &mut server,
            &[("issue", "#1"), ("helpful", helpful), ("comment", "text")],
        );
        assert!(answer.contains("recorded"), "{helpful}: {answer}");
    }
    let text = fs::read_to_string(dir.path().join("data/feedback.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 3);
}

// @verifies REQ-0015
#[test]
fn an_unknown_repository_lists_the_served_ones_and_a_configured_one_without_why_says_so() {
    let (f, mut server) = served();
    assert!(
        call(
            &mut server,
            "search",
            &[("query", Json::str("x")), ("repo", Json::str("nope"))]
        )
        .contains("served: demo")
    );
    fs::create_dir_all(f.dir.path().join("bare")).unwrap();
    let text = format!(
        "{}  bare:\n    path: {}\n",
        f.config_text(),
        f.dir.path().join("bare").display()
    );
    let mut other = Server::new(why_mcp::config::Config::parse(&text).unwrap()).unwrap();
    other.ensure_fresh().unwrap();
    assert!(
        call(
            &mut other,
            "search",
            &[("query", Json::str("x")), ("repo", Json::str("bare"))]
        )
        .contains("has no why/ yet")
    );
}
