//! Which repositories are served and how their tests and documentation are found.
//!
//! The local configuration (`~/.why-mcp/why.yaml`) names the repositories and holds machine-specific settings.
//! Where tests and documentation live comes from each repository's own `why/repository.yaml`; the local
//! settings only fill in what that file leaves out.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::json::Json;
use crate::yaml;

#[derive(Debug, Clone, Default)]
pub struct Repo {
    pub name: String,
    pub root: PathBuf,
    /// The alias declared in why/repository.yaml; empty when the file does not say.
    pub alias: String,
    /// The source declared in why/repository.yaml, for example `github:owner/name`; empty when it does not say.
    pub source: String,
    /// The aliases in the `linked` list of why/repository.yaml.
    pub linked: Vec<String>,
    /// Glob patterns for product code; absent when why/repository.yaml does not declare them.
    pub code: Option<Vec<String>>,
    /// Glob patterns for test files; empty means: detect by convention.
    pub tests: Vec<String>,
    /// Glob patterns for documentation; empty means: none.
    pub docs: Vec<String>,
    /// Dot directories that are read too.
    pub hidden_dirs: Vec<String>,
    /// The number of relations beyond which an artifact is a hub, as declared in why/repository.yaml.
    pub hub_degree: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    pub telemetry: bool,
    /// Every configured repository (name, path) in name order, served or not.
    pub repos: Vec<(String, PathBuf)>,
    /// Directories below which repositories with a why/repository.yaml are found without being listed.
    pub roots: Vec<PathBuf>,
    defaults: Settings,
    overrides: Vec<(String, Settings)>,
}

#[derive(Debug, Clone, Default)]
struct Settings {
    tests: Option<Vec<String>>,
    docs: Option<Vec<String>>,
    hidden_dirs: Option<Vec<String>>,
}

pub fn home() -> PathBuf {
    match std::env::var_os("WHY_MCP_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".why-mcp"),
    }
}

#[must_use]
pub fn config_path() -> PathBuf {
    match std::env::var_os("WHY_CONFIG") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => home().join("why.yaml"),
    }
}

/// A path with a leading `~` resolved to the home directory.
#[must_use]
pub fn expand(path: &str) -> PathBuf {
    match path
        .strip_prefix("~/")
        .or_else(|| (path == "~").then_some(""))
    {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(rest),
        None => PathBuf::from(path),
    }
}

fn strings(value: Option<&Json>) -> Option<Vec<String>> {
    value?.as_list().map(|items| {
        items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_string))
            .collect()
    })
}

fn settings(table: &Json) -> Settings {
    Settings {
        tests: strings(table.get("tests")),
        docs: strings(table.get("docs")),
        hidden_dirs: strings(table.get("hidden_dirs")),
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config> {
        let doc = yaml::parse(text)?.unwrap_or_else(Json::obj);
        let mut config = Config {
            telemetry: doc.get("telemetry") == Some(&Json::Bool(true)),
            defaults: doc.get("defaults").map(settings).unwrap_or_default(),
            ..Config::default()
        };
        config.roots = strings(doc.get("roots"))
            .unwrap_or_default()
            .iter()
            .map(|r| expand(r))
            .collect();
        let mut repos: Vec<(String, PathBuf, Settings)> = Vec::new();
        if let Some(pairs) = doc.get("repos").and_then(Json::as_pairs) {
            for (name, table) in pairs {
                let Some(path) = table.get("path").and_then(Json::as_str) else {
                    continue;
                };
                repos.push((name.clone(), expand(path), settings(table)));
            }
        }
        repos.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, path, own) in repos {
            config.repos.push((name.clone(), path));
            config.overrides.push((name, own));
        }
        Ok(config)
    }

    /// The configuration file, or an empty configuration when there is none.
    pub fn load(path: &Path) -> Result<Config> {
        if !path.is_file() {
            return Ok(Config::default());
        }
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        Config::parse(&text).with_context(|| format!("invalid configuration {}", path.display()))
    }

    pub fn load_default() -> Result<Config> {
        Config::load(&config_path())
    }

    /// The repositories that have a why/ folder, with their locations resolved.
    #[must_use]
    pub fn repos(&self) -> Vec<Repo> {
        self.repos
            .iter()
            .zip(&self.overrides)
            .filter(|((_, root), _)| root.join("why").is_dir())
            .map(|((name, root), (_, own))| self.repo_with(name, root, own))
            .collect()
    }

    /// A repository found by its folder, with the default settings.
    #[must_use]
    pub fn repo_at(&self, name: &str, root: &Path) -> Repo {
        self.repo_with(name, root, &Settings::default())
    }

    fn repo_with(&self, name: &str, root: &Path, own: &Settings) -> Repo {
        declared(Repo {
            name: name.to_string(),
            root: root.to_path_buf(),
            tests: own
                .tests
                .clone()
                .or(self.defaults.tests.clone())
                .unwrap_or_default(),
            docs: own
                .docs
                .clone()
                .or(self.defaults.docs.clone())
                .unwrap_or_default(),
            hidden_dirs: own
                .hidden_dirs
                .clone()
                .or(self.defaults.hidden_dirs.clone())
                .unwrap_or_default(),
            ..Repo::default()
        })
    }

    #[must_use]
    pub fn is_configured(&self, name: &str) -> bool {
        self.repos.iter().any(|(n, _)| n == name)
    }
}

/// The repository's own why/repository.yaml declares its code, tests and documentation.
fn declared(mut repo: Repo) -> Repo {
    let file = fs::read_to_string(repo.root.join("why/repository.yaml"))
        .ok()
        .and_then(|t| yaml::parse(&t).ok().flatten());
    if let Some(file) = file {
        if let Some(own) = file.get("repository") {
            let text = |key| own.get(key).and_then(Json::as_str).unwrap_or_default();
            repo.alias = text("alias").to_string();
            repo.source = text("source").to_string();
        }
        repo.linked = file
            .get("linked")
            .and_then(Json::as_list)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("alias").and_then(Json::as_str))
            .map(str::to_string)
            .collect();
        repo.code = strings(file.get("code"));
        if let Some(tests) = strings(file.get("tests")).filter(|t| !t.is_empty()) {
            repo.tests = tests;
        }
        if let Some(docs) = strings(file.get("docs")) {
            repo.docs = docs;
        }
        repo.hub_degree = match file.get("hub_degree") {
            Some(Json::Int(n)) if *n >= 1 => usize::try_from(*n).ok(),
            _ => None,
        };
    }
    let mut hidden: Vec<String> = repo.hidden_dirs.clone();
    for pattern in repo.tests.iter().chain(&repo.docs) {
        if pattern.starts_with('.') {
            let first = pattern.split('/').next().unwrap_or_default().to_string();
            if !hidden.contains(&first) {
                hidden.push(first);
            }
        }
    }
    hidden.sort();
    repo.hidden_dirs = hidden;
    repo
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repository(dir: &Path, file: &str) -> Repo {
        fs::create_dir_all(dir.join("why")).unwrap();
        fs::write(dir.join("why/repository.yaml"), file).unwrap();
        let config = Config::parse(&format!(
            "repos:\n  demo:\n    path: {}\ndefaults:\n  tests: [local/**]\n  docs: [local/**]\n",
            dir.display()
        ))
        .unwrap();
        config.repos().remove(0)
    }

    #[test]
    fn the_repository_file_overrides_the_local_settings() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path(), "tests: [spec/**]\ndocs: [guide/**]\n");
        assert_eq!(
            (repo.tests, repo.docs),
            (vec!["spec/**".to_string()], vec!["guide/**".to_string()])
        );
    }

    #[test]
    fn local_settings_fill_in_what_the_file_leaves_out() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path(), "tests: [spec/**]\n");
        assert_eq!(
            (repo.tests, repo.docs),
            (vec!["spec/**".to_string()], vec!["local/**".to_string()])
        );
    }

    #[test]
    fn hidden_directories_named_by_a_pattern_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path(), "tests: ['.checks/**/test_*.py']\n");
        assert!(repo.hidden_dirs.contains(&".checks".to_string()));
    }

    #[test]
    fn only_a_positive_integer_sets_the_hub_degree() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            repository(dir.path(), "hub_degree: 12\n").hub_degree,
            Some(12)
        );
        assert_eq!(repository(dir.path(), "hub_degree: 0\n").hub_degree, None);
        assert_eq!(
            repository(dir.path(), "hub_degree: many\n").hub_degree,
            None
        );
        assert_eq!(repository(dir.path(), "tests: [a/**]\n").hub_degree, None);
    }

    #[test]
    fn a_broken_repository_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository(dir.path(), "tests: [\n");
        assert_eq!(repo.tests, vec!["local/**".to_string()]);
    }

    #[test]
    fn only_repositories_with_a_why_folder_are_served() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/why")).unwrap();
        fs::create_dir_all(dir.path().join("b")).unwrap();
        let text = format!(
            "telemetry: true\nrepos:\n  a: {{path: {0}/a}}\n  b: {{path: {0}/b}}\n",
            dir.path().display()
        );
        let config = Config::parse(&text).unwrap();
        assert_eq!(
            config
                .repos()
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["a"]
        );
        assert!(config.telemetry);
        assert!(config.is_configured("b"));
    }

    #[test]
    fn telemetry_is_off_unless_the_configuration_says_true() {
        for text in [
            "repos: {}\n",
            "telemetry: false\n",
            "telemetry: yes please\n",
            "",
        ] {
            assert!(!Config::parse(text).unwrap().telemetry, "{text}");
        }
    }
}
