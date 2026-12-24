//! The order in which the graphs are built after the start, and which repositories an answer depends on.

use std::collections::{BTreeSet, VecDeque};

use crate::config::Repo;
use crate::ingest::superseded_repos;

/// The repositories that are still to be built, one at a time, in the order they are needed.
#[derive(Default)]
pub struct Queue {
    waiting: VecDeque<Repo>,
    building: Option<String>,
    planned: BTreeSet<String>,
}

impl Queue {
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.building.is_some() || !self.waiting.is_empty()
    }

    /// Whether a repository was added and is not built yet.
    #[must_use]
    pub fn is_pending(&self, name: &str) -> bool {
        self.building.as_deref() == Some(name) || self.waiting.iter().any(|r| r.name == name)
    }

    /// Queue a repository; one that was added before stays as it is, also when its build failed.
    pub fn add(&mut self, repo: Repo) {
        if self.planned.insert(repo.name.clone()) {
            self.waiting.push_back(repo);
        }
    }

    /// Move the named repositories before all others; both parts keep their order.
    pub fn prioritize(&mut self, names: &BTreeSet<String>) {
        let (mut first, rest): (VecDeque<Repo>, VecDeque<Repo>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|r| names.contains(&r.name));
        first.extend(rest);
        self.waiting = first;
    }

    /// The repository to build now; none while one is being built.
    pub fn start_next(&mut self) -> Option<Repo> {
        if self.building.is_some() {
            return None;
        }
        let next = self.waiting.pop_front()?;
        self.building = Some(next.name.clone());
        Some(next)
    }

    pub fn finish(&mut self, name: &str) {
        if self.building.as_deref() == Some(name) {
            self.building = None;
        }
    }
}

/// The repositories that answers about `name` depend on: itself, the repositories it links, those that link it
/// and those that supersede a decision of one of these, which changes how that decision is marked.
#[must_use]
pub fn group(repos: &[Repo], name: &str) -> BTreeSet<String> {
    let mut members = BTreeSet::from([name.to_string()]);
    let Some(own) = repos.iter().find(|r| r.name == name) else {
        return members;
    };
    let names = |linked: &[String], repo: &Repo| {
        linked
            .iter()
            .any(|alias| *alias == repo.name || *alias == repo.alias)
    };
    members.extend(
        repos
            .iter()
            .filter(|r| names(&own.linked, r) || names(&r.linked, own))
            .map(|r| r.name.clone()),
    );
    let superseding: Vec<String> = repos
        .iter()
        .filter(|r| !members.contains(&r.name))
        .filter(|r| {
            let linked: Vec<&Repo> = repos
                .iter()
                .filter(|m| members.contains(&m.name) && names(&r.linked, m))
                .collect();
            if linked.is_empty() {
                return false;
            }
            let superseded = superseded_repos(r);
            linked.iter().any(|m| superseded.contains(&m.name))
        })
        .map(|r| r.name.clone())
        .collect();
    members.extend(superseding);
    members
}
