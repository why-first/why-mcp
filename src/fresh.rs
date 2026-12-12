//! Keeps one graph per repository and rebuilds it when its source files changed.

use std::collections::{BTreeMap, HashMap};
use std::time::SystemTime;

use anyhow::Result;

use crate::config::Repo;
use crate::graph::{Graph, State};
use crate::ingest::{load, load_texts, log, source_files};

type Fingerprint = Vec<(String, Option<SystemTime>, u64)>;

#[must_use]
pub fn fingerprint(repo: &Repo) -> Fingerprint {
    let mut entries: Fingerprint = source_files(repo)
        .into_iter()
        .filter_map(|p| {
            let meta = std::fs::metadata(&p).ok()?; // a file may vanish while an editor rewrites it
            Some((
                p.to_string_lossy().into_owned(),
                meta.modified().ok(),
                meta.len(),
            ))
        })
        .collect();
    entries.sort();
    entries
}

/// The served graphs with the fingerprints they were built from.
pub struct Served {
    pub graph: Graph,
    fingerprints: HashMap<String, Fingerprint>,
}

impl Served {
    pub fn new() -> Result<Served> {
        Ok(Served {
            graph: Graph::empty()?,
            fingerprints: HashMap::new(),
        })
    }

    /// Rebuild the graphs of changed repositories; returns true if anything was rebuilt. A half-written file
    /// keeps that repository's previous graph; the next call retries.
    pub fn ensure_fresh(&mut self, repos: &[Repo], force: bool) -> Result<bool> {
        let current: HashMap<String, Fingerprint> = repos
            .iter()
            .map(|r| (r.name.clone(), fingerprint(r)))
            .collect();
        let names: Vec<&String> = repos.iter().map(|r| &r.name).collect();
        let same_names = names.len() == self.graph.states.len()
            && names.iter().all(|n| self.graph.states.contains_key(*n));
        if !force && same_names && current == self.fingerprints {
            return Ok(false);
        }
        let mut old = std::mem::take(&mut self.graph.states);
        let mut states: BTreeMap<String, State> = BTreeMap::new();
        let mut rebuilt = false;
        for repo in repos {
            let fp = current[&repo.name].clone();
            if !force && self.fingerprints.get(&repo.name) == Some(&fp) {
                if let Some(state) = old.remove(&repo.name) {
                    states.insert(repo.name.clone(), state);
                    continue;
                }
            }
            match load(repo)
                .and_then(|loaded| State::build(loaded, load_texts(repo)))
                .map(|state| state.with_hub_degree(repo.hub_degree))
            {
                Ok(mut state) => {
                    state.code.clone_from(&repo.code);
                    log(&format!(
                        "{}: graph built, {} nodes, {} relationships",
                        repo.name,
                        state.nodes.len(),
                        state.adj.values().map(Vec::len).sum::<usize>() / 2
                    ));
                    states.insert(repo.name.clone(), state);
                    self.fingerprints.insert(repo.name.clone(), fp);
                    rebuilt = true;
                }
                Err(error) => {
                    log(&format!("{}: rebuild postponed: {error}", repo.name));
                    if let Some(state) = old.remove(&repo.name) {
                        states.insert(repo.name.clone(), state);
                    }
                }
            }
        }
        self.fingerprints
            .retain(|name, _| states.contains_key(name));
        self.graph = Graph::new(states)?;
        Ok(rebuilt)
    }
}
