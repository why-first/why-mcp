use crate::support::{COMPONENT, DECISION, Fixture, MARK, edge};

fn kinds(f: &Fixture) -> Vec<(String, String)> {
    f.loaded()
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.kind.clone()))
        .collect()
}

// @verifies REQ-0003
#[test]
fn artifacts_become_typed_nodes_with_their_relations() {
    let f = Fixture::new();
    f.requirement(
        1,
        "Search words",
        "Queries match word stems.",
        "decisions:\n- DEC-0001\n",
    );
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    f.write("why/components/COMP-0001.yaml", COMPONENT);
    let loaded = f.loaded();
    let found = kinds(&f);
    for (id, kind) in [
        ("REQ-0001", "Requirement"),
        ("DEC-0001", "Decision"),
        ("COMP-0001", "Component"),
    ] {
        assert!(found.contains(&(id.into(), kind.into())), "{id}");
    }
    assert!(edge(&loaded, "REQ-0001", "DEC-0001", "DECIDED_BY"));
    assert!(edge(&loaded, "COMP-0001", "REQ-0001", "REALIZES"));
}

// @verifies REQ-0004
#[test]
fn qualified_references_leave_the_repository() {
    let f = Fixture::new();
    f.requirement(
        1,
        "Search words",
        "Follows shared:DEC-0004 for versions.",
        "",
    );
    let loaded = f.loaded();
    assert_eq!(loaded.xedges.items.len(), 1);
    assert_eq!(
        loaded.xedges.items[0].0,
        (
            "REQ-0001".into(),
            "shared".into(),
            "DEC-0004".into(),
            "MENTIONS".into()
        )
    );
    assert_eq!(
        loaded.edges.items,
        [] as [(
            (
                std::string::String,
                std::string::String,
                std::string::String
            ),
            std::collections::BTreeSet<std::string::String>
        ); 0]
    );
}

// @verifies REQ-0004
#[test]
fn a_qualifier_naming_the_repository_itself_is_local() {
    let f = Fixture::new();
    f.requirement(1, "Search words", "Queries match word stems.", "");
    f.requirement(2, "Other", "Related to demo:REQ-0001.", "");
    let loaded = f.loaded();
    assert!(edge(&loaded, "REQ-0002", "REQ-0001", "MENTIONS"));
    assert_eq!(
        loaded.xedges.items,
        [] as [(
            (
                std::string::String,
                std::string::String,
                std::string::String,
                std::string::String
            ),
            std::collections::BTreeSet<std::string::String>
        ); 0]
    );
}

// @verifies REQ-0004
#[test]
fn ids_in_paths_and_urls_are_no_references() {
    let f = Fixture::new();
    f.requirement(
        1,
        "Search words",
        "See https://example.org/why/decisions/DEC-0009.yaml.",
        "",
    );
    let loaded = f.loaded();
    assert!(loaded.xedges.items.is_empty() && loaded.edges.items.is_empty());
}

// @verifies REQ-0003
#[test]
fn markdown_inside_why_becomes_a_document_with_links() {
    let f = Fixture::new();
    f.write(
        "why/README.md",
        "# Overview\n\nSee [the rules](rules.md).\n",
    );
    f.write("why/rules.md", "# Rules\n");
    let loaded = f.loaded();
    assert_eq!(loaded.nodes.get("why/README.md").unwrap().kind, "Document");
    assert!(edge(&loaded, "why/README.md", "why/rules.md", "LINKS_TO"));
}

// @verifies REQ-0005
#[test]
fn only_the_marker_cites_a_requirement() {
    let f = Fixture::new();
    f.requirement(1, "Search words", "Queries match word stems.", "");
    f.requirement(2, "Other", "Another condition.", "");
    f.write(
        "tests/test_a.py",
        &format!("# {MARK} REQ-0001\n# REQ-0002 is only mentioned here\n"),
    );
    let loaded = f.loaded();
    assert_eq!(loaded.nodes.get("tests/test_a.py").unwrap().kind, "Test");
    assert!(edge(&loaded, "tests/test_a.py", "REQ-0001", "VERIFIES"));
    assert!(!edge(&loaded, "tests/test_a.py", "REQ-0002", "VERIFIES"));
}

// @verifies REQ-0005
#[test]
fn the_marker_works_in_any_comment_syntax_and_lists_several_ids() {
    let f = Fixture::new();
    f.requirement(1, "Search words", "Queries match word stems.", "");
    f.requirement(2, "Other", "Another condition.", "");
    f.declare(&[("tests", &["tests/**"])]);
    f.write(
        "tests/a_test.go",
        &format!("// {MARK} REQ-0001, REQ-0002\n"),
    );
    f.write("tests/b_test.sql", &format!("-- {MARK} REQ-0002\n"));
    let loaded = f.loaded();
    assert!(edge(&loaded, "tests/a_test.go", "REQ-0002", "VERIFIES"));
    assert!(edge(&loaded, "tests/b_test.sql", "REQ-0002", "VERIFIES"));
}

// @verifies REQ-0005
#[test]
fn a_file_without_a_citation_is_not_a_node_and_an_unknown_citation_is_dropped() {
    let f = Fixture::new();
    f.requirement(1, "Search words", "Queries match word stems.", "");
    f.write("tests/test_a.py", "x = 1\n");
    f.write("tests/test_b.py", &format!("# {MARK} REQ-0001, REQ-0099\n"));
    let loaded = f.loaded();
    assert!(loaded.nodes.get("tests/test_a.py").is_none());
    let cited: Vec<_> = loaded
        .edges
        .items
        .iter()
        .filter(|(k, _)| k.2 == "VERIFIES")
        .map(|(k, _)| k.1.clone())
        .collect();
    assert_eq!(cited, ["REQ-0001"]);
}

// @verifies REQ-0005, REQ-0007
#[test]
fn declared_patterns_replace_the_conventions() {
    let f = Fixture::new();
    f.requirement(1, "Search words", "Queries match word stems.", "");
    f.declare(&[("tests", &["examples/**"])]);
    f.write("tests/test_a.py", &format!("# {MARK} REQ-0001\n"));
    f.write("examples/case.yaml", &format!("# {MARK} REQ-0001\n"));
    let loaded = f.loaded();
    assert!(loaded.nodes.get("examples/case.yaml").is_some());
    assert!(loaded.nodes.get("tests/test_a.py").is_none());
}

// @verifies REQ-0005
#[test]
fn conventions_find_test_directories_and_test_file_names() {
    let f = Fixture::new();
    f.requirement(1, "Search words", "Queries match word stems.", "");
    for name in [
        "src/test/kotlin/AppTest.kt",
        "src/tests/test_x.py",
        "web/app.spec.ts",
        "src/main.py",
    ] {
        f.write(name, &format!("// {MARK} REQ-0001\n"));
    }
    let loaded = f.loaded();
    let mut tests: Vec<_> = loaded
        .nodes
        .iter()
        .filter(|n| n.kind == "Test")
        .map(|n| n.id.clone())
        .collect();
    tests.sort();
    assert_eq!(
        tests,
        [
            "src/test/kotlin/AppTest.kt",
            "src/tests/test_x.py",
            "web/app.spec.ts"
        ]
    );
}

// @verifies REQ-0006
#[test]
fn only_listed_markdown_is_indexed_and_the_agent_files_never() {
    let f = Fixture::new();
    f.write("README.md", "# Readme\n");
    f.write("docs/guide.md", "# Guide\n");
    f.write("notes/private.md", "# Private\n");
    f.write("AGENTS.md", "# Agents\n");
    f.declare(&[("docs", &["*.md", "docs/**"])]);
    let repo = f.repo();
    let mut found: Vec<_> = why_mcp::ingest::load_texts(&repo)
        .into_iter()
        .map(|t| t.0)
        .collect();
    found.sort();
    assert_eq!(found, ["README.md", "docs/guide.md"]);
}

// @verifies REQ-0006
#[test]
fn a_repository_without_docs_indexes_none() {
    let f = Fixture::new();
    f.write("README.md", "# Readme\n");
    assert_eq!(
        why_mcp::ingest::load_texts(&f.repo()),
        [] as [(
            std::string::String,
            std::string::String,
            std::string::String
        ); 0]
    );
}

// @verifies REQ-0012
#[test]
fn a_broken_yaml_file_makes_the_load_fail_instead_of_losing_artifacts_silently() {
    let f = Fixture::new();
    f.write("why/requirements/REQ-0001.yaml", "id: [\n");
    assert!(why_mcp::ingest::load(&f.repo()).is_err());
}
