use crate::support::{COMPONENT, DECISION, Fixture, MARK};

fn ids(hits: &[why_mcp::graph::Hit]) -> Vec<String> {
    hits.iter().map(|h| h.s.id.clone()).collect()
}

// @verifies REQ-0008
#[test]
fn word_stems_match_and_names_rank_first() {
    let f = Fixture::new();
    f.requirement(1, "Query matching", "Searching finds artifacts.", "");
    f.requirement(
        2,
        "Other",
        "Queries are matched by word stem in the rationale text.",
        "",
    );
    let graph = f.graph();
    let hits = graph.view("demo").unwrap().search("queries", "", 10);
    assert_eq!(ids(&hits)[0], "REQ-0001");
    assert_eq!(ids(&hits).len(), 2);
}

// @verifies REQ-0008
#[test]
fn all_terms_must_match_before_a_partial_result_is_offered() {
    let f = Fixture::new();
    f.requirement(1, "First", "Alpha beta gamma.", "");
    f.requirement(2, "Second", "Alpha only.", "");
    let graph = f.graph();
    let view = graph.view("demo").unwrap();
    let (hits, partial) = view.search_ex("alpha beta", "", 10);
    assert_eq!((ids(&hits), partial), (vec!["REQ-0001".to_string()], false));
    let (hits, partial) = view.search_ex("alpha unknownword", "", 10);
    assert!(partial);
    assert_eq!(hits.len(), 2);
}

// @verifies REQ-0006, REQ-0008
#[test]
fn listed_markdown_is_searchable_as_doc_next_to_the_artifacts() {
    let f = Fixture::new();
    f.requirement(1, "Garden", "The words rabbit and carrot.", "");
    f.write("README.md", "# Garden\n\nThe words rabbit and carrot.\n");
    f.declare(&[("docs", &["README.md"])]);
    let graph = f.graph();
    let mut found: Vec<_> = graph
        .view("demo")
        .unwrap()
        .search("rabbit carrot", "", 10)
        .into_iter()
        .map(|h| (h.s.id, h.s.kind))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("README.md".to_string(), "Doc".to_string()),
            ("REQ-0001".to_string(), "Requirement".to_string())
        ]
    );
}

// @verifies REQ-0008
#[test]
fn the_type_filter_narrows_the_result() {
    let f = Fixture::new();
    f.requirement(1, "Containers", "Docker is used.", "");
    f.write(
        "why/decisions/DEC-0001.yaml",
        &DECISION.replace("Match word stems.", "Docker is used."),
    );
    let graph = f.graph();
    assert_eq!(
        ids(&graph.view("demo").unwrap().search("docker", "Decision", 10)),
        ["DEC-0001"]
    );
}

fn connected() -> Fixture {
    let f = Fixture::new();
    f.requirement(
        1,
        "Search words",
        "Queries match word stems.",
        "decisions:\n- DEC-0001\n",
    );
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    f.write("why/components/COMP-0001.yaml", COMPONENT);
    f.write("src/search.rs", "fn main() {}\n");
    f.write("tests/search.rs", &format!("// {MARK} REQ-0001\n"));
    f.declare(&[("tests", &["tests/**"])]);
    f
}

// @verifies REQ-0009
#[test]
fn relations_are_followed_in_both_directions() {
    let graph = connected().graph();
    let view = graph.view("demo").unwrap();
    let (seen, _) = view.bfs(&["REQ-0001".to_string()], 1, true);
    let mut near: Vec<_> = seen.items.iter().map(|(id, _)| id.clone()).collect();
    near.sort();
    assert_eq!(
        near,
        ["COMP-0001", "DEC-0001", "REQ-0001", "tests/search.rs"]
    );
    let (seen, _) = view.bfs(&["DEC-0001".to_string()], 2, true);
    assert_eq!(seen.get("COMP-0001").unwrap().distance, 2);
}

// @verifies REQ-0010
#[test]
fn files_are_attributed_to_their_component_and_tests_to_their_requirements() {
    let graph = connected().graph();
    let own = graph.view("demo").unwrap().for_files(&[
        "src/search.rs".into(),
        "tests/search.rs".into(),
        "src/unknown.rs".into(),
    ]);
    assert_eq!(
        own.comps.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["COMP-0001"]
    );
    assert_eq!(
        own.tests,
        [("tests/search.rs".to_string(), vec!["REQ-0001".to_string()])]
    );
    assert_eq!(own.unowned, ["src/unknown.rs"]);
}

// @verifies REQ-0008
#[test]
fn a_name_holding_all_terms_ranks_above_a_denser_body_match() {
    let f = Fixture::new();
    f.requirement(
        1,
        "Other",
        "Repository list repository list repository list.",
        "",
    );
    f.requirement(2, "Repository list page", "A page.", "");
    let graph = f.graph();
    let hits = graph
        .view("demo")
        .unwrap()
        .search("repository list", "", 10);
    assert_eq!(ids(&hits), ["REQ-0002", "REQ-0001"]);
}

// @verifies REQ-0008
#[test]
fn related_prefers_shared_structure_over_the_same_area() {
    let f = Fixture::new();
    f.requirement(1, "Base", "Base.", "decisions:\n- DEC-0001\n");
    f.requirement(2, "Same area", "Area only.", "");
    f.requirement(3, "Same decision", "Decision.", "decisions:\n- DEC-0001\n");
    f.write("why/decisions/DEC-0001.yaml", DECISION);
    let graph = f.graph();
    let rows = graph.view("demo").unwrap().related("REQ-0001", 10).unwrap();
    assert_eq!(rows[0].s.id, "REQ-0003");
}

// @verifies REQ-0009
#[test]
fn a_truncated_neighbor_list_says_how_many_were_left_out() {
    use why_mcp::json::Json;
    let f = connected();
    let mut server = f.server();
    let mut args = Json::obj();
    args.set("repo", Json::str("demo"));
    args.set("ids", Json::Arr(vec![Json::str("REQ-0001")]));
    args.set("max_results", Json::count(1));
    let text = server.call("neighbors", &args).unwrap().text();
    assert!(text.contains("truncated: showing 1, 2 left out"), "{text}");
}

// @verifies REQ-0010
#[test]
fn unowned_paths_name_the_components_owning_files_in_their_folder() {
    let f = connected();
    f.write(
        "why/components/COMP-0002.yaml",
        &COMPONENT
            .replace("COMP-0001", "COMP-0002")
            .replace("src/search.rs", "src/other.rs"),
    );
    let graph = f.graph();
    let own = graph
        .view("demo")
        .unwrap()
        .for_files(&["src/new.rs".into(), "docs/new.md".into()]);
    assert_eq!(own.unowned, ["src/new.rs", "docs/new.md"]);
    assert_eq!(own.folder_owners["src/new.rs"], ["COMP-0001", "COMP-0002"]);
    assert!(!own.folder_owners.contains_key("docs/new.md"));
}

// @verifies REQ-0010
#[test]
fn for_files_explains_unowned_paths_using_declared_code_patterns() {
    use why_mcp::json::Json;

    let f = connected();
    f.write(
        "why/components/COMP-0002.yaml",
        &COMPONENT
            .replace("COMP-0001", "COMP-0002")
            .replace("src/search.rs", "src/other.rs\n- src/nested/existing.rs"),
    );
    let mut args = Json::obj();
    args.set("repo", Json::str("demo"));
    args.set(
        "paths",
        Json::Arr(
            [
                "src/new.rs",
                "src/notes.md",
                "src/nested/new.rs",
                "src/new_dir/new.rs",
            ]
            .into_iter()
            .map(Json::str)
            .collect(),
        ),
    );
    let mut server = f.server();
    assert_eq!(
        server.call("for_files", &args).unwrap().text(),
        concat!(
            "no component owns: src/new.rs (neighbors in same folder: COMP-0001, COMP-0002), ",
            "src/notes.md (neighbors in same folder: COMP-0001, COMP-0002), ",
            "src/nested/new.rs (neighbors in same folder: COMP-0002), src/new_dir/new.rs",
        ),
    );

    f.declare(&[("tests", &["tests/**"]), ("code", &["src/**/*.rs"])]);
    assert_eq!(
        server.call("for_files", &args).unwrap().text(),
        concat!(
            "no component owns: src/new.rs (add to the files of one of these neighbors in the same folder: COMP-0001, COMP-0002), ",
            "src/notes.md (outside the code patterns), ",
            "src/nested/new.rs (add to the files of COMP-0002, a neighbor in the same folder), ",
            "src/new_dir/new.rs (add to a component's files)",
        ),
    );
}

// @verifies REQ-0025
#[test]
fn neighbors_reports_the_relation_count_and_hub_status_of_a_start_artifact() {
    use why_mcp::{json::Json, tools::Output};

    let f = Fixture::new();
    for (id, peer) in [("COMP-0001", "COMP-0002"), ("COMP-0002", "COMP-0001")] {
        f.write(
            &format!("why/components/{id}.yaml"),
            &COMPONENT
                .replace("COMP-0001", id)
                .replace(
                    "description: Indexing.",
                    &format!("description: Indexing.\n  owner: {peer}"),
                )
                .replace("depends_on: []", &format!("depends_on:\n- {peer}")),
        );
    }
    for (threshold, hub, marker) in [(3, true, " (hub)"), (4, false, ""), (5, false, "")] {
        f.write(
            "why/repository.yaml",
            &format!("repository:\n  alias: demo\n  source: github:example-org/demo\nlinked: []\nhub_degree: {threshold}\n"),
        );
        let mut server = f.server();
        let mut args = Json::obj();
        args.set("repo", Json::str("demo"));
        args.set("ids", Json::Arr(vec![Json::str("COMP-0001")]));
        let text = server.call("neighbors", &args).unwrap().text();
        assert!(text.contains("1 artifacts within depth 1"), "{text}");
        assert!(text.contains("; +1 more"), "{text}");
        assert!(
            text.lines()
                .any(|line| line == format!("Start artifact COMP-0001 | relations: 4{marker}")),
            "{text}"
        );

        args.set("verbose", Json::Bool(true));
        args.set("max_results", Json::count(0));
        let Output::Data(data) = server.call("neighbors", &args).unwrap() else {
            panic!("expected verbose JSON");
        };
        let details = data.get("start_details").unwrap().as_list().unwrap();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].get("id"), Some(&Json::str("COMP-0001")));
        assert_eq!(details[0].get("relation_count"), Some(&Json::count(4)));
        assert_eq!(details[0].get("hub"), Some(&Json::Bool(hub)));
    }
}

// @verifies REQ-0025
#[test]
fn neighbors_and_for_files_show_relation_counts_near_the_hub_limit() {
    use why_mcp::{json::Json, tools::Output};

    let f = Fixture::new();
    f.requirement(1, "Querying", "Reads input in `src/search.rs`.", "");
    f.requirement(2, "Sorting", "Sorts results.", "");
    f.write(
        "why/components/COMP-0001.yaml",
        &COMPONENT.replace("- REQ-0001\n", "- REQ-0001\n- REQ-0002\n"),
    );
    let mut neighbors = Json::obj();
    neighbors.set("repo", Json::str("demo"));
    neighbors.set("ids", Json::Arr(vec![Json::str("REQ-0001")]));
    let mut files = Json::obj();
    files.set("repo", Json::str("demo"));
    files.set("paths", Json::Arr(vec![Json::str("src/search.rs")]));

    for (limit, suffix) in [
        (1, " | 2 relations, a hub (limit 1)"),
        (2, " | 2 relations (limit 2)"),
        (3, " | 2 relations (limit 3)"),
        (7, " | 2 relations (limit 7)"),
        (8, ""),
    ] {
        f.write(
            "why/repository.yaml",
            &format!("repository:\n  alias: demo\n  source: github:example-org/demo\nlinked: []\nhub_degree: {limit}\n"),
        );
        let mut server = f.server();
        neighbors.set("verbose", Json::Bool(false));
        let text = server.call("neighbors", &neighbors).unwrap().text();
        let row = text
            .lines()
            .find(|line| line.starts_with("COMP-0001 |"))
            .unwrap();
        assert!(
            row.ends_with(&format!("COMP-0001 -REALIZES-> REQ-0001{suffix}")),
            "{row}"
        );

        let text = server.call("for_files", &files).unwrap().text();
        assert_eq!(
            text.lines().next().unwrap(),
            format!("COMP-0001 | Search | files: src/search.rs{suffix}")
        );

        neighbors.set("verbose", Json::Bool(true));
        let Output::Data(data) = server.call("neighbors", &neighbors).unwrap() else {
            panic!("expected verbose JSON");
        };
        let row = &data.get("results").unwrap().as_list().unwrap()[0];
        let shown = !suffix.is_empty();
        assert_eq!(
            row.get("relation_count").cloned(),
            shown.then(|| Json::count(2))
        );
        assert_eq!(
            row.get("hub").cloned(),
            shown.then_some(Json::Bool(limit < 2))
        );
        assert_eq!(
            row.get("hub_limit").cloned(),
            shown.then(|| Json::count(limit))
        );
    }
}

// @verifies REQ-0025
#[test]
fn a_hub_names_only_the_requirements_that_concern_the_asked_files() {
    let f = Fixture::new();
    f.requirement(1, "Parsing", "Reads input in `src/parse.rs`.", "");
    f.requirement(2, "Other", "Unrelated behavior.", "");
    f.requirement(3, "Another", "More unrelated behavior.", "");
    f.write(
        "why/components/COMP-0001.yaml",
        &COMPONENT
            .replace("src/search.rs", "src/parse.rs")
            .replace("- REQ-0001\n", "- REQ-0001\n- REQ-0002\n- REQ-0003\n"),
    );
    f.write(
        "why/repository.yaml",
        "repository:\n  alias: demo\n  source: github:example-org/demo\nlinked: []\nhub_degree: 2\n",
    );
    let graph = f.graph();
    let own = graph
        .view("demo")
        .unwrap()
        .for_files(&["src/parse.rs".into()]);
    assert_eq!(own.comps[0].reqs.len(), 3);
    assert_eq!(own.comps[0].relevant, Some(vec!["REQ-0001".to_string()]));
}

// @verifies REQ-0025
#[test]
fn without_a_declared_hub_degree_a_component_lists_all_its_requirements() {
    let f = Fixture::new();
    f.requirement(1, "Parsing", "Reads input in `src/parse.rs`.", "");
    f.requirement(2, "Other", "Unrelated behavior.", "");
    f.write(
        "why/components/COMP-0001.yaml",
        &COMPONENT
            .replace("src/search.rs", "src/parse.rs")
            .replace("- REQ-0001\n", "- REQ-0001\n- REQ-0002\n"),
    );
    let graph = f.graph();
    let own = graph
        .view("demo")
        .unwrap()
        .for_files(&["src/parse.rs".into()]);
    assert_eq!(own.comps[0].relevant, None);
}
