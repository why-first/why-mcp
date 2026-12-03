use crate::support::Fixture;
use why_mcp::config::Config;
use why_mcp::fresh::Served;

fn hits(served: &Served, query: &str) -> Vec<String> {
    served
        .graph
        .view("demo")
        .unwrap()
        .search(query, "", 10)
        .into_iter()
        .map(|h| h.s.id)
        .collect()
}

// @verifies REQ-0012
#[test]
fn the_graph_is_rebuilt_when_a_source_file_changed() {
    let f = Fixture::new();
    f.requirement(1, "Words", "Original wording.", "");
    let (config, mut served) = (
        Config::parse(&f.config_text()).unwrap(),
        Served::new().unwrap(),
    );
    assert!(served.ensure_fresh(&config.repos(), false).unwrap());
    assert_eq!(hits(&served, "original"), ["REQ-0001"]);
    assert!(!served.ensure_fresh(&config.repos(), false).unwrap());
    f.requirement(
        1,
        "Words",
        "Rewritten wording, now longer so that the size differs.",
        "",
    );
    assert!(served.ensure_fresh(&config.repos(), false).unwrap());
    assert_eq!(hits(&served, "rewritten"), ["REQ-0001"]);
    assert_eq!(hits(&served, "original"), [] as [std::string::String; 0]);
}

// @verifies REQ-0012
#[test]
fn a_new_repository_with_a_why_folder_is_served() {
    let f = Fixture::new();
    f.requirement(1, "Words", "Original wording.", "");
    let other = f.dir.path().join("other");
    std::fs::create_dir_all(other.join("why/requirements")).unwrap();
    let text = format!(
        "{}  other:\n    path: {}\n",
        f.config_text(),
        other.display()
    );
    let (config, mut served) = (Config::parse(&text).unwrap(), Served::new().unwrap());
    served.ensure_fresh(&config.repos(), false).unwrap();
    assert_eq!(served.graph.repos(), ["demo", "other"]);
}

// @verifies REQ-0012
#[test]
fn a_half_written_file_keeps_the_previous_graph() {
    let f = Fixture::new();
    f.requirement(1, "Words", "Original wording.", "");
    let (config, mut served) = (
        Config::parse(&f.config_text()).unwrap(),
        Served::new().unwrap(),
    );
    served.ensure_fresh(&config.repos(), false).unwrap();
    f.write("why/requirements/REQ-0001.yaml", "id: [\n");
    assert!(!served.ensure_fresh(&config.repos(), false).unwrap());
    assert_eq!(hits(&served, "original"), ["REQ-0001"]);
    f.requirement(1, "Words", "Fixed wording after the edit finished.", "");
    assert!(served.ensure_fresh(&config.repos(), false).unwrap());
    assert_eq!(hits(&served, "fixed"), ["REQ-0001"]);
}
