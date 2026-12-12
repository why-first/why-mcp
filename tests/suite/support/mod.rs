//! Small repositories on disk for the tests.

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use why_mcp::config::{Config, Repo};
use why_mcp::graph::{Graph, State};
use why_mcp::ingest;
use why_mcp::tools::Server;

/// The citation marker, assembled so that these tests do not cite requirements through their fixtures.
pub const MARK: &str = concat!("@", "verifies");

pub const DECISION: &str = "id: DEC-0001\nname: Use Stems\ncontext: A context.\ndecision: Match word stems.\nrationale: Fewer misses.\n";
pub const COMPONENT: &str = "id: COMP-0001\nname: Search\npurpose: Answers queries.\nscope:\n- Parses queries.\nout_of_scope:\n- description: Indexing.\nmust_not:\n- Write files.\nfiles:\n- src/search.rs\ndepends_on: []\nrequirements:\n- REQ-0001\n";

pub struct Fixture {
    pub dir: TempDir,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        fs::create_dir_all(root.join("why")).unwrap();
        Fixture { dir, root }
    }

    pub fn write(&self, name: &str, content: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn requirement(&self, number: u32, name: &str, text: &str, extra: &str) {
        self.write(
            &format!("why/requirements/REQ-{number:04}.yaml"),
            &format!("id: REQ-{number:04}\nname: {name}\narea: core\ndescription: {text}\nrationale: A reason.\n{extra}"),
        );
    }

    pub fn declare(&self, lists: &[(&str, &[&str])]) {
        let mut body = String::from(
            "repository:\n  alias: demo\n  source: github:example-org/demo\nlinked: []\n",
        );
        for (key, patterns) in lists {
            let _ = writeln!(body, "{key}:");
            for p in *patterns {
                let _ = writeln!(body, "- '{p}'");
            }
        }
        self.write("why/repository.yaml", &body);
    }

    pub fn config_text(&self) -> String {
        format!("repos:\n  demo:\n    path: {}\n", self.root.display())
    }

    pub fn repo(&self) -> Repo {
        Config::parse(&self.config_text())
            .unwrap()
            .repos()
            .remove(0)
    }

    pub fn loaded(&self) -> ingest::Loaded {
        ingest::load(&self.repo()).unwrap()
    }

    pub fn graph(&self) -> Graph {
        let repo = self.repo();
        let state = State::build(ingest::load(&repo).unwrap(), ingest::load_texts(&repo))
            .unwrap()
            .with_hub_degree(repo.hub_degree);
        Graph::new([("demo".to_string(), state)].into_iter().collect()).unwrap()
    }

    pub fn server(&self) -> Server {
        let mut server = Server::new(Config::parse(&self.config_text()).unwrap()).unwrap();
        server.ensure_fresh().unwrap();
        server
    }
}

pub fn edge(loaded: &ingest::Loaded, source: &str, target: &str, rel: &str) -> bool {
    loaded
        .edges
        .items
        .iter()
        .any(|((s, t, r), _)| s == source && t == target && r == rel)
}
