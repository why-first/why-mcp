use why_mcp::json::Json;
use why_mcp::tools::{Output, Server};

use crate::support::{COMPONENT, DECISION, Fixture, MARK};

fn call(server: &mut Server, tool: &str, arguments: &[(&str, Json)]) -> String {
    let mut args = Json::obj();
    args.set("repo", Json::str("demo"));
    for (key, value) in arguments {
        args.set(key, value.clone());
    }
    server.call(tool, &args).unwrap().text()
}

fn list(items: &[&str]) -> Json {
    Json::Arr(items.iter().map(|i| Json::str(*i)).collect())
}

fn row<'a>(answer: &'a str, start: &str) -> &'a str {
    answer
        .lines()
        .find(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no row {start} in {answer}"))
}

/// REQ-0001 is obsolete and DEC-0001 superseded, and both would rank first by name and id.
fn history() -> Fixture {
    let f = Fixture::new();
    f.requirement(
        1,
        "Stem matching",
        "Stems match.",
        "obsolete: true\ndecisions:\n- DEC-0001\n",
    );
    f.requirement(
        2,
        "Current rule",
        "Stems match now.",
        "obsolete: false\ndecisions:\n- DEC-0001\n",
    );
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    f.write(
        "why/decisions/DEC-0002.yaml",
        &format!(
            "{}supersedes:\n- DEC-0001\n",
            DECISION
                .replace("DEC-0001", "DEC-0002")
                .replace("Use Stems", "Newer choice")
        ),
    );
    f.write(
        "why/components/COMP-0001.yaml",
        &format!("{COMPONENT}- REQ-0002\n"),
    );
    f.write(
        "tests/search.rs",
        &format!("// {MARK} REQ-0001, REQ-0002\n"),
    );
    f.declare(&[("tests", &["tests/**"])]);
    f
}

// @verifies REQ-0028
#[test]
fn searches_list_historical_artifacts_after_active_ones_and_mark_them() {
    let f = history();
    let mut server = f.server();
    for (tool, key) in [("search", "query"), ("find_text", "text")] {
        let answer = call(&mut server, tool, &[(key, Json::str("stems"))]);
        let at = |id: &str| answer.find(&format!("{id} |")).unwrap();
        for active in ["REQ-0002", "DEC-0002"] {
            assert!(at(active) < at("REQ-0001"), "{answer}");
            assert!(at(active) < at("DEC-0001"), "{answer}");
            assert!(!row(&answer, active).contains("obsolete"), "{answer}");
            assert!(!row(&answer, active).contains("superseded"), "{answer}");
        }
        assert!(row(&answer, "REQ-0001").ends_with("| obsolete"), "{answer}");
        assert!(
            row(&answer, "DEC-0001").ends_with("| superseded"),
            "{answer}"
        );
    }
    let cut = call(
        &mut server,
        "find_text",
        &[("text", Json::str("stems")), ("limit", Json::count(2))],
    );
    assert!(cut.starts_with("4 hits (showing 2)"), "{cut}");
    assert!(!cut.contains("REQ-0001 |"), "{cut}");
}

// @verifies REQ-0028
#[test]
fn neighbors_and_get_mark_historical_artifacts() {
    let f = history();
    let mut server = f.server();
    let answer = call(&mut server, "neighbors", &[("ids", list(&["DEC-0001"]))]);
    assert!(
        row(&answer, "Start artifact DEC-0001").ends_with("| superseded"),
        "{answer}"
    );
    assert!(
        row(&answer, "REQ-0001 |").ends_with("| obsolete"),
        "{answer}"
    );
    assert!(!row(&answer, "REQ-0002 |").contains("obsolete"), "{answer}");

    let named = call(
        &mut server,
        "neighbors",
        &[
            ("ids", list(&["REQ-0002"])),
            ("depth", Json::count(2)),
            ("types", list(&["Component", "Requirement"])),
        ],
    );
    assert!(
        named.contains("also named above: DEC-0001 (superseded)"),
        "{named}"
    );

    let record = call(&mut server, "get", &[("id", Json::str("REQ-0001"))]);
    assert!(record.contains("\"status\": \"obsolete\""), "{record}");
    assert!(record.contains("Use Stems | superseded"), "{record}");

    let mut args = Json::obj();
    args.set("repo", Json::str("demo"));
    args.set("ids", list(&["REQ-0001"]));
    args.set("verbose", Json::Bool(true));
    let Output::Data(data) = server.call("neighbors", &args).unwrap() else {
        panic!("expected verbose JSON");
    };
    let text = data.pretty();
    assert!(text.contains("\"status\": \"superseded\""), "{text}");
    assert!(text.contains("\"status\": \"obsolete\""), "{text}");
}

// @verifies REQ-0028
#[test]
fn related_and_for_files_mark_historical_artifacts() {
    let f = history();
    let mut server = f.server();
    let answer = call(&mut server, "related", &[("id", Json::str("REQ-0002"))]);
    let found = row(&answer, "REQ-0001 |");
    assert!(found.ends_with("| obsolete"), "{answer}");
    assert!(found.contains("DEC-0001 (superseded)"), "{answer}");

    let answer = call(
        &mut server,
        "for_files",
        &[(
            "paths",
            list(&[
                "src/search.rs",
                "tests/search.rs",
                "why/decisions/DEC-0001.yaml",
            ]),
        )],
    );
    assert!(
        answer.contains("requirements (2): REQ-0001 (obsolete) REQ-0002\n"),
        "{answer}"
    );
    assert!(
        answer.contains("cites 2: REQ-0001 (obsolete) REQ-0002"),
        "{answer}"
    );
    assert!(
        row(&answer, "why/decisions/DEC-0001.yaml").ends_with("| superseded"),
        "{answer}"
    );
}

// @verifies REQ-0028
#[test]
fn a_decision_superseded_from_another_repository_is_marked() {
    let f = Fixture::new();
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    let other = Fixture::new();
    other.write(
        "why/decisions/DEC-0002.yaml",
        &format!(
            "{}supersedes:\n- demo:DEC-0001\n",
            DECISION.replace("DEC-0001", "DEC-0002")
        ),
    );
    let config = format!(
        "{}  other:\n    path: {}\n",
        f.config_text(),
        other.root.display()
    );
    let mut server = Server::new(why_mcp::config::Config::parse(&config).unwrap()).unwrap();
    server.ensure_fresh().unwrap();
    let answer = call(&mut server, "search", &[("query", Json::str("stems"))]);
    assert!(
        row(&answer, "DEC-0001").ends_with("| superseded"),
        "{answer}"
    );
}
