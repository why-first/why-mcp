//! Repositories are found by what they declare, wherever they are checked out.

use std::fs;
use std::path::{Path, PathBuf};

use why_mcp::config::Config;
use why_mcp::json::Json;
use why_mcp::tools::Server;

/// A checkout with a Git directory (`primary`) or a Git file as a worktree has, and one decision named `title`.
fn checkout(
    base: &Path,
    folder: &str,
    alias: &str,
    source: &str,
    title: &str,
    primary: bool,
) -> PathBuf {
    let root = base.join(folder);
    fs::create_dir_all(root.join("why/decisions")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    if primary {
        fs::create_dir_all(root.join(".git")).unwrap();
    } else {
        fs::write(
            root.join(".git"),
            "gitdir: /elsewhere/.bare/worktrees/task\n",
        )
        .unwrap();
    }
    fs::write(
        root.join("why/repository.yaml"),
        format!("repository:\n  alias: {alias}\n  source: github:{source}\nlinked: []\n"),
    )
    .unwrap();
    fs::write(
        root.join("why/decisions/DEC-0001.yaml"),
        format!("id: DEC-0001\nname: {title}\ncontext: A context.\ndecision: A choice.\nrationale: A reason.\n"),
    )
    .unwrap();
    root
}

fn call(server: &mut Server, repo: &str, query: &str) -> String {
    let mut args = Json::obj();
    args.set("repo", Json::str(repo));
    args.set("query", Json::str(query));
    server
        .call("search", &args)
        .map_or_else(|e| format!("error: {e}"), |o| o.text())
}

fn server_for(text: &str) -> Server {
    let mut server = Server::new(Config::parse(text).unwrap()).unwrap();
    server.ensure_fresh().unwrap();
    server
}

// @verifies REQ-0020
#[test]
fn a_folder_inside_a_checkout_is_served_without_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let root = checkout(
        dir.path(),
        "anywhere",
        "demo",
        "example-org/demo",
        "Alpha rule",
        true,
    );
    let mut server = server_for("");
    let found = call(&mut server, root.join("src").to_str().unwrap(), "alpha");
    assert!(found.contains("DEC-0001"), "{found}");
    let none = call(&mut server, dir.path().to_str().unwrap(), "alpha");
    assert!(
        none.starts_with("no why/repository.yaml at or above"),
        "{none}"
    );
}

// @verifies REQ-0020
#[test]
fn another_checkout_of_a_served_repository_is_read_for_its_folder_only() {
    let dir = tempfile::tempdir().unwrap();
    let primary = checkout(
        dir.path(),
        "demo",
        "demo",
        "example-org/demo",
        "Primary rule",
        true,
    );
    let task = checkout(
        dir.path(),
        "task",
        "demo",
        "example-org/demo",
        "Worktree rule",
        false,
    );
    let mut server = server_for(&format!(
        "repos:\n  demo: {{path: {}}}\n",
        primary.display()
    ));
    assert!(call(&mut server, task.to_str().unwrap(), "worktree").contains("DEC-0001"));
    assert!(call(&mut server, "demo", "worktree").contains("no hits"));
    assert!(call(&mut server, "demo", "primary").contains("DEC-0001"));
}

// @verifies REQ-0021
#[test]
fn a_repository_is_found_by_name_alias_source_and_folder_ignoring_case() {
    let dir = tempfile::tempdir().unwrap();
    let root = checkout(
        dir.path(),
        "Demo-Folder",
        "demo",
        "Example-Org/Demo",
        "Alpha rule",
        true,
    );
    let mut server = server_for(&format!(
        "repos:\n  configured: {{path: {}}}\n",
        root.display()
    ));
    for given in [
        "configured",
        "CONFIGURED",
        "demo",
        "github:example-org/demo",
        "example-org/demo",
        "demo-folder",
    ] {
        assert!(
            call(&mut server, given, "alpha").contains("DEC-0001"),
            "{given}"
        );
    }
}

// @verifies REQ-0021
#[test]
fn an_ambiguous_name_matches_no_repository() {
    let dir = tempfile::tempdir().unwrap();
    let one = checkout(
        dir.path(),
        "one",
        "same",
        "example-org/one",
        "Alpha rule",
        true,
    );
    let two = checkout(
        dir.path(),
        "two",
        "same",
        "example-org/two",
        "Alpha rule",
        true,
    );
    let mut server = server_for(&format!(
        "repos:\n  a: {{path: {}}}\n  b: {{path: {}}}\n",
        one.display(),
        two.display()
    ));
    assert!(call(&mut server, "same", "alpha").starts_with("unknown repo 'same'"));
    assert!(call(&mut server, "example-org/one", "alpha").contains("DEC-0001"));
}

// @verifies REQ-0022
#[test]
fn repositories_below_a_root_are_served_once_per_source_and_found_when_they_appear() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    checkout(base, "one", "one", "example-org/one", "Alpha rule", true);
    checkout(base, "task", "one", "example-org/one", "Task rule", false);
    checkout(
        base,
        "node_modules/pkg",
        "pkg",
        "example-org/pkg",
        "Alpha rule",
        true,
    );
    let mut server = server_for(&format!("roots: [{}]\n", base.display()));
    assert!(call(&mut server, "one", "alpha").contains("DEC-0001"));
    assert!(call(&mut server, "one", "task").contains("no hits"));
    assert!(call(&mut server, "pkg", "alpha").starts_with("unknown repo 'pkg'"));
    checkout(
        base,
        "later",
        "later",
        "example-org/later",
        "Fresh rule",
        true,
    );
    assert!(call(&mut server, "later", "fresh").contains("DEC-0001"));
}

// @verifies REQ-0022
#[test]
fn a_configured_repository_wins_over_the_same_source_below_a_root() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("roots");
    checkout(&base, "copy", "demo", "example-org/demo", "Copy rule", true);
    let own = checkout(
        dir.path(),
        "own",
        "demo",
        "example-org/demo",
        "Own rule",
        true,
    );
    let mut server = server_for(&format!(
        "roots: [{}]\nrepos:\n  demo: {{path: {}}}\n",
        base.display(),
        own.display()
    ));
    assert!(call(&mut server, "demo", "own").contains("DEC-0001"));
    assert!(call(&mut server, "demo", "copy").contains("no hits"));
}

// @verifies REQ-0023
#[test]
fn a_session_started_in_a_worktree_reads_that_worktree_for_the_repository_name() {
    let dir = tempfile::tempdir().unwrap();
    let primary = checkout(
        dir.path(),
        "demo",
        "demo",
        "example-org/demo",
        "Primary rule",
        true,
    );
    let task = checkout(
        dir.path(),
        "task",
        "demo",
        "example-org/demo",
        "Worktree rule",
        false,
    );
    let config = Config::parse(&format!(
        "repos:\n  demo: {{path: {}}}\n",
        primary.display()
    ))
    .unwrap();
    let mut server = Server::started_in(config, &task.join("src")).unwrap();
    server.ensure_fresh().unwrap();
    assert!(call(&mut server, "demo", "worktree").contains("DEC-0001"));
    assert!(call(&mut server, "demo", "primary").contains("no hits"));
}

/// A server that records into `data` below `base`, and the recorded lines of `file`.
fn recording(text: &str, base: &Path) -> Server {
    let mut server = server_for(text);
    server.telemetry = why_mcp::telemetry::Telemetry::in_directory(true, base.join("data"));
    server
}

fn recorded_repos(base: &Path, file: &str) -> Vec<String> {
    fs::read_to_string(base.join("data").join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["repo"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

fn feedback(server: &mut Server, repo: &str) -> String {
    let mut args = Json::obj();
    for (key, value) in [
        ("repo", repo),
        ("issue", "#1"),
        ("helpful", "yes"),
        ("comment", "Found it."),
    ] {
        args.set(key, Json::str(value));
    }
    server
        .call("feedback", &args)
        .map_or_else(|e| format!("error: {e}"), |o| o.text())
}

// @verifies REQ-0023
#[test]
fn usage_and_feedback_count_every_checkout_for_the_alias() {
    let dir = tempfile::tempdir().unwrap();
    checkout(dir.path(), "demo", "demo", "example-org/demo", "Rule", true);
    let task = checkout(
        dir.path(),
        "task",
        "demo",
        "example-org/demo",
        "Rule",
        false,
    );
    let mut server = recording(&format!("roots:\n- {}\n", dir.path().display()), dir.path());
    call(&mut server, task.to_str().unwrap(), "rule");
    call(&mut server, "demo", "rule");
    assert!(feedback(&mut server, task.to_str().unwrap()).contains("recorded"));
    assert_eq!(recorded_repos(dir.path(), "usage.jsonl"), ["demo", "demo"]);
    assert_eq!(recorded_repos(dir.path(), "feedback.jsonl"), ["demo"]);
}

// @verifies REQ-0027
#[test]
fn feedback_records_the_alias_or_the_absolute_path_whatever_spelling_the_agent_passed() {
    let dir = tempfile::tempdir().unwrap();
    let named = checkout(
        dir.path(),
        "one/app",
        "demo",
        "example-org/demo",
        "Rule",
        true,
    );
    let unnamed = dir.path().join("two/app");
    fs::create_dir_all(unnamed.join("why")).unwrap();
    fs::write(unnamed.join("why/repository.yaml"), "linked: []\n").unwrap();
    let mut server = recording(
        &format!("roots:\n- {}\n", dir.path().join("one").display()),
        dir.path(),
    );
    let spellings = [
        named.join("src").display().to_string(),
        "demo".to_string(),
        "github:example-org/demo".to_string(),
        "app".to_string(),
        unnamed.join("why").display().to_string(),
        unnamed.display().to_string(),
        "unknown".to_string(),
    ];
    for spelling in &spellings {
        assert!(
            feedback(&mut server, spelling).contains("recorded"),
            "{spelling}"
        );
    }
    let unnamed = fs::canonicalize(&unnamed).unwrap().display().to_string();
    assert_eq!(
        recorded_repos(dir.path(), "feedback.jsonl"),
        ["demo", "demo", "demo", "demo", &unnamed, &unnamed, ""]
    );
}

fn find_text(server: &mut Server, repo: &str, text: &str) -> String {
    let mut args = Json::obj();
    args.set("repo", Json::str(repo));
    args.set("text", Json::str(text));
    server
        .call("find_text", &args)
        .map_or_else(|e| format!("error: {e}"), |o| o.text())
}

// @verifies REQ-0024
#[test]
fn an_empty_text_search_in_one_repository_points_to_all() {
    let dir = tempfile::tempdir().unwrap();
    let one = checkout(
        dir.path(),
        "one",
        "one",
        "example-org/one",
        "Alpha rule",
        true,
    );
    let two = checkout(
        dir.path(),
        "two",
        "two",
        "example-org/two",
        "Beta rule",
        true,
    );
    let mut server = server_for(&format!(
        "repos:\n  one: {{path: {}}}\n  two: {{path: {}}}\n",
        one.display(),
        two.display()
    ));
    let note = find_text(&mut server, "one", "Beta");
    assert!(
        note.contains("0 hits in one") && note.contains("repo=\"all\""),
        "{note}"
    );
    assert!(!find_text(&mut server, "all", "Gamma").contains("repo=\"all\""));
    assert!(find_text(&mut server, "all", "Beta").contains("two:DEC-0001"));
    assert!(!find_text(&mut server, "one", "Alpha").contains("repo=\"all\""));
}

// @verifies REQ-0024
#[test]
fn an_empty_text_search_in_the_only_repository_adds_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let one = checkout(
        dir.path(),
        "one",
        "one",
        "example-org/one",
        "Alpha rule",
        true,
    );
    let mut server = server_for(&format!("repos:\n  one: {{path: {}}}\n", one.display()));
    assert_eq!(find_text(&mut server, "one", "Beta"), "0 hits");
}
