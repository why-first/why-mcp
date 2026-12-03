//! Finds repositories by their why/repository.yaml: below the configured roots and from the folder an agent works in.
//!
//! A repository is identified by the source it declares, not by where it is checked out. Further checkouts of a
//! served repository, such as Git worktrees, are served under the name `alias@folder` and stay out of searches
//! across repositories.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{Config, Repo};

const MAX_DEPTH: usize = 3;
const RESCAN_AFTER: Duration = Duration::from_secs(30);
const MAX_OTHER_CHECKOUTS: usize = 16;
const SKIPPED: [&str; 6] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "venv",
    "__pycache__",
];

/// The nearest folder at or above `path` that has a why/repository.yaml.
#[must_use]
pub fn checkout_of(path: &Path) -> Option<PathBuf> {
    let start = fs::canonicalize(path).ok()?;
    start
        .ancestors()
        .find(|dir| dir.join("why/repository.yaml").is_file())
        .map(Path::to_path_buf)
}

/// Whether a `repo` argument names a folder instead of a repository.
#[must_use]
pub fn is_path(text: &str) -> bool {
    text == "~" || ["/", "~/", "./", "../"].iter().any(|p| text.starts_with(p))
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn find(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join("why/repository.yaml").is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth == MAX_DEPTH {
        return;
    }
    let mut folders: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            !name.starts_with('.') && !SKIPPED.contains(&name.as_str())
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    for folder in folders {
        find(&folder, depth + 1, out);
    }
}

/// The repositories found by folder: below the roots, plus other checkouts that were asked for.
pub struct Registry {
    below_roots: Vec<Repo>,
    scanned: Option<Instant>,
    other_checkouts: Vec<Repo>,
    session: Option<PathBuf>,
}

impl Registry {
    /// The folder the server was started in counts as the checkout of its session.
    #[must_use]
    pub fn new() -> Registry {
        Registry::started_in(&std::env::current_dir().unwrap_or_default())
    }

    #[must_use]
    pub fn started_in(folder: &Path) -> Registry {
        Registry {
            below_roots: Vec::new(),
            scanned: None,
            other_checkouts: Vec::new(),
            session: checkout_of(folder),
        }
    }

    /// Look below the roots again when the last look is old, or when `force` is set.
    pub fn refresh(&mut self, config: &Config, force: bool) {
        if !force && self.scanned.is_some_and(|t| t.elapsed() < RESCAN_AFTER) {
            return;
        }
        self.scanned = Some(Instant::now());
        let mut folders = Vec::new();
        for root in &config.roots {
            find(root, 0, &mut folders);
        }
        let mut found: Vec<Repo> = Vec::new();
        for folder in folders {
            let repo = config.repo_at("", &folder);
            let has_git_directory = folder.join(".git").is_dir();
            if repo.alias.is_empty() || !has_git_directory {
                continue; // no identity, or a worktree: those are served on request
            }
            if !found.iter().any(|r| r.source == repo.source) {
                found.push(repo);
            }
        }
        self.below_roots = found;
    }

    /// Every served repository: the configured ones, those below the roots and the other checkouts asked for.
    #[must_use]
    pub fn repos(&self, config: &Config) -> Vec<Repo> {
        let mut repos = config.repos();
        for mut repo in self.below_roots.iter().cloned() {
            let known = |r: &Repo| r.source == repo.source || same_folder(&r.root, &repo.root);
            if repos.iter().any(known) {
                continue;
            }
            repo.name = unique(&repos, &repo.alias, &repo.source);
            repos.push(repo);
        }
        for repo in &self.other_checkouts {
            if !repos.iter().any(|r| same_folder(&r.root, &repo.root)) {
                repos.push(repo.clone());
            }
        }
        repos
    }

    /// The name under which the checkout at `folder` is served; a checkout of an already served repository
    /// becomes `alias@folder`. None when the folder has no repository file with an alias.
    pub fn adopt(&mut self, config: &Config, folder: &Path) -> Option<String> {
        let served = self.repos(config);
        if let Some(repo) = served.iter().find(|r| same_folder(&r.root, folder)) {
            return Some(repo.name.clone());
        }
        let probe = config.repo_at("", folder);
        if probe.alias.is_empty() {
            return None;
        }
        let taken = |name: &str| served.iter().any(|r| r.name == name);
        let folder_name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut name = probe.alias.clone();
        if taken(&name) {
            name = format!("{}@{folder_name}", probe.alias);
        }
        let mut number = 1;
        while taken(&name) {
            number += 1;
            name = format!("{}@{folder_name}-{number}", probe.alias);
        }
        self.other_checkouts.push(config.repo_at(&name, folder));
        if self.other_checkouts.len() > MAX_OTHER_CHECKOUTS {
            self.other_checkouts.remove(0);
        }
        Some(name)
    }

    /// The checkout the server was started in, when it is another checkout of `repo`.
    #[must_use]
    pub fn session_checkout_of(&self, config: &Config, repo: &Repo) -> Option<PathBuf> {
        let session = self.session.as_ref()?;
        let own = config.repo_at("", session);
        (!repo.source.is_empty() && own.source == repo.source && !same_folder(&repo.root, session))
            .then(|| session.clone())
    }
}

impl Default for Registry {
    fn default() -> Self {
        Registry::new()
    }
}

/// Further checkouts are served as `alias@folder`; usage and feedback count them for the alias.
#[must_use]
pub fn alias_of(name: &str) -> &str {
    name.split('@').next().unwrap_or(name)
}

/// A free name for a repository found below a root: its alias, or its source when another repository has the alias.
fn unique(repos: &[Repo], alias: &str, source: &str) -> String {
    if !repos.iter().any(|r| r.name == alias) {
        return alias.to_string();
    }
    source
        .split_once(':')
        .map_or(source, |(_, rest)| rest)
        .to_string()
}

/// How a `repo` argument that is not a folder finds a served repository: the name, the alias, the source with
/// or without its ecosystem prefix and the name of the repository folder, ignoring case. Exactly one match.
#[must_use]
pub fn find_by_name<'a>(repos: &'a [Repo], given: &str) -> Option<&'a Repo> {
    if let Some(exact) = repos.iter().find(|r| r.name == given) {
        return Some(exact);
    }
    let wanted = given.to_lowercase();
    let wanted = wanted.strip_prefix("github:").unwrap_or(&wanted);
    let matches = |r: &Repo| {
        let source = r.source.to_lowercase();
        let source = source
            .strip_prefix("github:")
            .unwrap_or(&source)
            .to_string();
        let folder = r
            .root
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        [
            r.name.to_lowercase(),
            r.alias.to_lowercase(),
            source,
            folder,
        ]
        .iter()
        .any(|candidate| !candidate.is_empty() && candidate == wanted)
    };
    let mut found = repos.iter().filter(|r| matches(r));
    match (found.next(), found.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}
