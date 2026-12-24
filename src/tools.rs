//! The tools of the server: what an agent can ask, and how the answers read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use anyhow::Result;

use crate::config::{Config, Repo, expand};
use crate::discovery::{Registry, checkout_of, find_by_name, is_path};
use crate::fresh::{Built, Served};
use crate::glob::any_match;
use crate::graph::{Graph, Hit, RelationCount, Seen, Summary, View};
use crate::ingest::is_qref;
use crate::json::{Json, float_text, round};
use crate::startup::{Queue, group};
use crate::telemetry::Telemetry;

pub const VERSION: &str = "why-1";
const SMALL_SCHEMA: usize = 1500; // characters; larger schemas come with include_schema=true or read_file

pub enum Output {
    Text(String),
    Data(Json),
}

impl Output {
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Output::Text(t) => t.clone(),
            Output::Data(d) => d.pretty(),
        }
    }
}

pub struct Server {
    pub config: Config,
    pub served: Served,
    pub telemetry: Telemetry,
    registry: Registry,
    queue: Queue,
}

// ---- arguments -----------------------------------------------------------------------------------------------

struct Args<'a>(&'a Json);

impl Args<'_> {
    fn string(&self, key: &str, default: &str) -> String {
        self.0
            .get(key)
            .and_then(Json::as_str)
            .unwrap_or(default)
            .to_string()
    }

    fn int(&self, key: &str, default: i64) -> i64 {
        match self.0.get(key) {
            Some(Json::Int(i)) => *i,
            Some(Json::Float(f)) => f.trunc().to_string().parse().unwrap_or(default),
            Some(Json::Str(s)) => s.trim().parse().unwrap_or(default),
            _ => default,
        }
    }

    /// A non-negative count; negative values read as zero.
    fn count(&self, key: &str, default: usize) -> usize {
        let fallback = i64::try_from(default).unwrap_or(i64::MAX);
        usize::try_from(self.int(key, fallback).max(0)).unwrap_or(usize::MAX)
    }

    fn flag(&self, key: &str, default: bool) -> bool {
        match self.0.get(key) {
            Some(Json::Bool(b)) => *b,
            _ => default,
        }
    }

    fn list(&self, key: &str) -> Option<Vec<String>> {
        self.0.get(key)?.as_list().map(|items| {
            items
                .iter()
                .filter_map(|i| i.as_str().map(str::to_string))
                .collect()
        })
    }
}

fn line(s: &Summary) -> String {
    format!("{} | {} | {}", s.id, s.kind, s.name)
}

fn mark_suffix(mark: Option<&str>) -> String {
    mark.map_or_else(String::new, |m| format!(" | {m}"))
}

/// An id inside a list of ids, with its mark in parentheses.
fn marked_id(view: &View, id: &str) -> String {
    view.mark(id)
        .map_or_else(|| id.to_string(), |m| format!("{id} ({m})"))
}

fn marked_ids(view: &View, ids: &[String]) -> String {
    ids.iter()
        .map(|id| marked_id(view, id))
        .collect::<Vec<_>>()
        .join(" ")
}

fn edge(row_id: &str, outgoing: bool, rel: &str, self_id: &str) -> String {
    let (a, b) = if outgoing {
        (self_id, row_id)
    } else {
        (row_id, self_id)
    };
    format!("{a} -{rel}-> {b}")
}

/// `repo:ID` with a lowercase repository name, as get and neighbors accept it for cross-repository references.
fn split_qualified(text: &str) -> Option<(&str, &str)> {
    let (repo, rest) = text.split_once(':')?;
    let mut chars = repo.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    valid.then_some((repo, rest))
}

fn is_plain_id(text: &str) -> bool {
    let Some((prefix, number)) = text.rsplit_once('-') else {
        return false;
    };
    !prefix.is_empty()
        && prefix.chars().all(|c| c.is_ascii_uppercase())
        && number.len() == 4
        && number.chars().all(|c| c.is_ascii_digit())
}

impl Server {
    pub fn new(config: Config) -> Result<Server> {
        Server::with_registry(config, Registry::new())
    }

    /// A server whose session counts as started in `folder`.
    pub fn started_in(config: Config, folder: &std::path::Path) -> Result<Server> {
        Server::with_registry(config, Registry::started_in(folder))
    }

    fn with_registry(config: Config, registry: Registry) -> Result<Server> {
        let telemetry = Telemetry::new(config.telemetry);
        Ok(Server {
            config,
            served: Served::new()?,
            telemetry,
            registry,
            queue: Queue::default(),
        })
    }

    /// Every served repository, by name.
    #[must_use]
    pub fn repos(&self) -> Vec<Repo> {
        self.registry.repos(&self.config)
    }

    /// Bring the graphs up to date, without those that are still being built.
    pub fn ensure_fresh(&mut self) -> Result<bool> {
        self.registry.refresh(&self.config, false);
        let mut repos = self.repos();
        repos.retain(|r| !self.queue.is_pending(&r.name));
        self.served.ensure_fresh(&repos, false)
    }

    /// Queue every graph to be built one by one, those of the session's group first. Until `built` received
    /// them, `missing` names what a call has to wait for.
    pub fn plan_builds(&mut self) {
        self.registry.refresh(&self.config, false);
        let session = self.registry.session().map(std::path::Path::to_path_buf);
        let session = session.and_then(|folder| self.registry.adopt(&self.config, &folder));
        let repos = self.repos();
        for repo in &repos {
            self.queue.add(repo.clone());
        }
        if let Some(name) = session {
            self.queue.prioritize(&group(&repos, &name));
            self.queue.prioritize(&BTreeSet::from([name]));
        }
    }

    /// The repository to build next; none while one is being built or when all are.
    pub fn next_build(&mut self) -> Option<Repo> {
        self.queue.start_next()
    }

    /// Take over the graph of a repository that `next_build` named, or none when it could not be built.
    pub fn built(&mut self, name: &str, graph: Option<Built>) {
        self.queue.finish(name);
        if let Some(graph) = graph {
            self.served.add(name, graph);
        }
    }

    /// Build these repositories before all others.
    pub fn prioritize(&mut self, names: &BTreeSet<String>) {
        self.queue.prioritize(names);
    }

    /// The repositories that a tool call still has to wait for, so that it never answers from a part of what
    /// it depends on.
    pub fn missing(&mut self, tool: &str, arguments: &Json) -> BTreeSet<String> {
        if !self.queue.is_active() {
            return BTreeSet::new();
        }
        let mut needed = self.needed(tool, arguments);
        needed.retain(|name| self.queue.is_pending(name));
        needed
    }

    fn needed(&mut self, tool: &str, arguments: &Json) -> BTreeSet<String> {
        match tool {
            "search" | "find_text" | "get" | "neighbors" | "related" | "for_files"
            | "read_file" | "reindex" => {}
            "feedback" if self.telemetry.enabled => {}
            _ => return BTreeSet::new(),
        }
        let mut args = match arguments {
            Json::Obj(_) => arguments.clone(),
            _ => Json::obj(),
        };
        let everywhere = args.get("repo").and_then(Json::as_str) == Some("all")
            && matches!(tool, "search" | "find_text");
        if !everywhere {
            args = qualified(args);
        }
        let given = args.get("repo").and_then(Json::as_str).unwrap_or("");
        let located = if everywhere || tool == "reindex" {
            None
        } else {
            match self.locate(given) {
                Ok(name) => Some(name),
                Err(_) => return BTreeSet::new(),
            }
        };
        let repos = self.repos();
        for repo in &repos {
            self.queue.add(repo.clone());
        }
        let all = || repos.iter().map(|r| r.name.clone()).collect();
        let Some(mut name) = located else {
            return all();
        };
        if name.is_empty() {
            let mut searchable = repos.iter().filter(|r| !r.name.contains('@'));
            if let (Some(only), None) = (searchable.next(), searchable.next()) {
                name.clone_from(&only.name);
            }
        }
        if !repos.iter().any(|r| r.name == name) {
            return all();
        }
        let ids = id_list(&args);
        let mut needed = group(&repos, &name);
        for (repo, _) in ids.iter().filter_map(|i| split_qualified(i)) {
            if repos.iter().any(|r| r.name == repo) {
                needed.extend(group(&repos, repo));
            }
        }
        if needed.iter().any(|n| self.queue.is_pending(n)) {
            return needed;
        }
        let Some(state) = self.graph().states.get(&name) else {
            return all(); // the error lists the served repositories
        };
        let looked_up_everywhere = matches!(tool, "get" | "neighbors")
            && ids.iter().any(|id| {
                let elsewhere = split_qualified(id)
                    .is_some_and(|(repo, _)| self.graph().states.contains_key(repo));
                !elsewhere && !state.nodes.contains(id)
            });
        if looked_up_everywhere {
            return all();
        }
        needed
    }

    /// Look for repositories again and rebuild every graph.
    pub fn reindex(&mut self) -> Result<bool> {
        self.registry.refresh(&self.config, true);
        self.served.ensure_fresh(&self.repos(), true)
    }

    /// `locate`, with the graph of a checkout that was not served before already built.
    fn locate_fresh(&mut self, given: &str) -> std::result::Result<String, String> {
        let name = self.locate(given)?;
        if !self.graph().states.contains_key(&name) && self.repos().iter().any(|r| r.name == name) {
            self.ensure_fresh().map_err(|e| e.to_string())?;
        }
        Ok(name)
    }

    /// The served repository that a `repo` argument means: a name, alias or source, or the folder the agent
    /// works in. A checkout that is not served yet is added; an argument that matches nothing is passed on.
    fn locate(&mut self, given: &str) -> std::result::Result<String, String> {
        if is_path(given) {
            let Some(folder) = checkout_of(&expand(given)) else {
                return Err(format!("no why/repository.yaml at or above {given}"));
            };
            let Some(name) = self.registry.adopt(&self.config, &folder) else {
                return Err(format!(
                    "{} declares no repository alias in why/repository.yaml",
                    folder.display()
                ));
            };
            return Ok(name);
        }
        let mut found = find_by_name(&self.repos(), given).cloned();
        if found.is_none() && !given.is_empty() {
            self.registry.refresh(&self.config, true);
            found = find_by_name(&self.repos(), given).cloned();
        }
        let Some(repo) = found else {
            return Ok(given.to_string());
        };
        if let Some(session) = self.registry.session_checkout_of(&self.config, &repo) {
            if let Some(name) = self.registry.adopt(&self.config, &session) {
                return Ok(name);
            }
        }
        Ok(repo.name)
    }

    fn graph(&self) -> &Graph {
        &self.served.graph
    }

    /// The repository to query: the given one, or the only one served.
    fn resolve(&self, repo: &str) -> std::result::Result<String, String> {
        let names = self.graph().repos();
        if self.graph().states.contains_key(repo) {
            return Ok(repo.to_string());
        }
        if repo.is_empty() && names.len() == 1 {
            return Ok(names[0].clone());
        }
        let served = if names.is_empty() {
            "none (no repository has a why/ folder)".to_string()
        } else {
            names.join(", ")
        };
        let hint = " Pass the absolute path of the folder you work in as repo, or use search or find_text with repo=\"all\" to look across the served repositories.";
        if !repo.is_empty() && !repo.starts_with('.') && self.config.is_configured(repo) {
            return Err(format!(
                "{repo} has no why/ yet, so it is not served; served: {served}.{hint} get and neighbors accept qualified ids such as shared:CON-0002."
            ));
        }
        Err(if repo.is_empty() {
            format!("repo required; served: {served}.{hint}")
        } else {
            format!("unknown repo '{repo}'; served: {served}.{hint}")
        })
    }

    /// Run a tool: make sure the graphs match the files, query the requested repository and record the call.
    pub fn call(&mut self, name: &str, arguments: &Json) -> Result<Output> {
        self.ensure_fresh()?;
        let mut args = arguments.clone();
        if !matches!(args, Json::Obj(_)) {
            args = Json::obj();
        }
        match name {
            "reindex" => {
                self.reindex()?;
                return Ok(Output::Text("reindexed".into()));
            }
            "feedback" if self.telemetry.enabled => {
                let given = args
                    .get("repo")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_string();
                let recorded = self.feedback_repo(&given);
                args.set("repo", Json::str(recorded));
                return Ok(Output::Text(self.feedback(&Args(&args))));
            }
            "feedback" => anyhow::bail!("unknown tool: feedback"),
            "search" | "find_text" | "get" | "neighbors" | "related" | "for_files"
            | "read_file" => {}
            other => anyhow::bail!("unknown tool: {other}"),
        }
        let all = args.get("repo").and_then(Json::as_str) == Some("all")
            && matches!(name, "search" | "find_text");
        let repo_name = if all {
            "all".to_string()
        } else {
            args = qualified(args);
            let given = args
                .get("repo")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            let given = match self.locate_fresh(&given) {
                Ok(name) => name,
                Err(message) => return Ok(Output::Text(message)),
            };
            args.set("repo", Json::str(&given));
            let mut resolved = self.resolve(&given);
            if resolved.is_err() && matches!(name, "get" | "neighbors") {
                // bootstrap: the repository has no why/ yet, the ids point elsewhere
                let ids = id_list(&args);
                let host = ids.iter().find_map(|i| {
                    split_qualified(i)
                        .map(|(r, _)| r.to_string())
                        .filter(|r| self.graph().states.contains_key(r))
                });
                if let Some(host) = host {
                    args.set("repo", Json::str(&host));
                    resolved = self.resolve(&host);
                }
            }
            match resolved {
                Ok(repo) => repo,
                Err(message) => return Ok(Output::Text(message)),
            }
        };
        let result = self.dispatch(name, &Args(&args), &repo_name);
        let chars = result.text().chars().count();
        self.telemetry.record(
            "usage.jsonl",
            vec![
                ("v", Json::str(VERSION)),
                ("repo", Json::str(self.recorded_repo(&repo_name))),
                ("tool", Json::str(name)),
                ("args", args.clone()),
                ("chars", Json::count(chars)),
            ],
        );
        Ok(result)
    }

    fn dispatch(&self, name: &str, args: &Args, repo: &str) -> Output {
        let graph = self.graph();
        if repo == "all" {
            return Output::Text(if name == "search" {
                self.search_all(args)
            } else {
                self.find_text_all(args)
            });
        }
        let Some(view) = graph.view(repo) else {
            return Output::Text(format!("unknown repo '{repo}'"));
        };
        match name {
            "search" => Output::Text(search(&view, args)),
            "find_text" => {
                let mut text = find_text(&view, args);
                if text.starts_with("0 hits") && (graph.repos().len() > 1 || self.queue.is_active())
                {
                    text = format!(
                        "0 hits in {repo}; other repositories are served, try repo=\"all\""
                    );
                }
                Output::Text(text)
            }
            "get" => Output::Data(get(&view, args)),
            "neighbors" => neighbors(&view, args),
            "related" => Output::Text(related(&view, args)),
            "for_files" => Output::Text(for_files(&view, args)),
            "read_file" => Output::Text(self.read_file(args, repo)),
            _ => unreachable!("tools are checked before"),
        }
    }

    fn search_all(&self, args: &Args) -> String {
        let (hits, partial) = self.graph().search_all(
            &args.string("query", ""),
            &args.string("type", ""),
            args.count("limit", 10),
        );
        search_lines(&hits, partial)
    }

    fn find_text_all(&self, args: &Args) -> String {
        let (text, limit) = (args.string("text", ""), args.count("limit", 20));
        let (mut total, mut hits) = (0, Vec::new());
        for name in self.graph().repos() {
            let Some(view) = self.graph().view(&name) else {
                continue;
            };
            let (n, found) = view.find_text(&text, limit, 60);
            total += n;
            hits.extend(found.into_iter().map(|mut h| {
                h.id = format!("{name}:{}", h.id);
                h
            }));
        }
        hits.sort_by_key(|h| h.mark.is_some());
        hits.truncate(limit);
        find_text_lines(total, &hits, limit)
    }

    fn read_file(&self, args: &Args, repo: &str) -> String {
        let path = args.string("path", "");
        let Some(entry) = self.repos().into_iter().find(|r| r.name == repo) else {
            return format!("error: unknown repository '{repo}'");
        };
        let Ok(root) = fs::canonicalize(&entry.root) else {
            return format!("error: {path} is outside the repository");
        };
        let Ok(target) = fs::canonicalize(root.join(path.trim_matches('/'))) else {
            return format!(
                "error: {path} is not inside why/ or listed under docs or tests in why/repository.yaml"
            );
        };
        let Ok(relative) = target.strip_prefix(&root) else {
            return format!("error: {path} is outside the repository");
        };
        let relative = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let readable = |rel: &str| {
            rel.split('/').next() == Some("why")
                || any_match(&entry.docs, rel)
                || any_match(&entry.tests, rel)
        };
        if target.is_dir() {
            let inside = relative.is_empty()
                || relative == "why"
                || walk_files(&target)
                    .iter()
                    .any(|f| readable(format!("{relative}/{f}").trim_start_matches('/')));
            if !inside {
                return format!("error: {path} holds no readable files");
            }
            let mut names: Vec<String> = fs::read_dir(&target)
                .map(|d| {
                    d.flatten()
                        .map(|e| {
                            e.file_name().to_string_lossy().into_owned()
                                + if e.path().is_dir() { "/" } else { "" }
                        })
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            return names.join("\n");
        }
        if !target.is_file() || !readable(&relative) {
            return format!(
                "error: {path} is not inside why/ or listed under docs or tests in why/repository.yaml"
            );
        }
        fs::read_to_string(&target).unwrap_or_else(|e| format!("error: {e}"))
    }

    /// How the usage log and the feedback name a served repository: the alias its why/repository.yaml declares,
    /// else the absolute path of its checkout, so that unrelated repositories with the same folder name stay apart.
    fn recorded_repo(&self, name: &str) -> String {
        if name == "all" {
            return name.to_string();
        }
        let Some(repo) = self.repos().into_iter().find(|r| r.name == name) else {
            return String::new();
        };
        if !repo.alias.is_empty() {
            return repo.alias;
        }
        absolute(&repo.root)
    }

    /// The repository a feedback entry is recorded for, whatever spelling the agent passed: a served repository
    /// as `recorded_repo` names it, else the absolute path of the checkout or folder that a path argument names,
    /// else nothing.
    fn feedback_repo(&mut self, given: &str) -> String {
        let served = self
            .locate_fresh(given)
            .ok()
            .and_then(|n| self.resolve(&n).ok());
        if let Some(name) = served {
            return self.recorded_repo(&name);
        }
        if !is_path(given) {
            return String::new();
        }
        let folder = expand(given);
        absolute(&checkout_of(&folder).unwrap_or(folder))
    }

    fn feedback(&self, args: &Args) -> String {
        if !["yes", "partly", "no"].contains(&args.string("helpful", "").as_str()) {
            return "error: feedback not recorded; helpful must be yes, partly or no".into();
        }
        let has_text = ["comment", "found_via_mcp", "missed"]
            .iter()
            .any(|key| !args.string(key, "").trim().is_empty());
        if !has_text {
            return "error: feedback not recorded; add text in comment (for helpful=no, say why the graph was not used), found_via_mcp or missed".into();
        }
        let issue = args.string("issue", "");
        let number: String = issue
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(char::is_ascii_digit)
            .collect();
        let mut entry = vec![
            ("v", Json::str(VERSION)),
            ("repo", Json::str(args.string("repo", ""))),
            ("issue", Json::str(&issue)),
        ];
        entry.push((
            "issue_no",
            number.parse::<i64>().map_or(Json::Null, Json::Int),
        ));
        for key in ["helpful", "found_via_mcp", "missed", "comment"] {
            entry.push((key, Json::str(args.string(key, ""))));
        }
        self.telemetry.record("feedback.jsonl", entry);
        "feedback recorded, thank you".into()
    }
}

/// A folder as an absolute path with links resolved; as given when it does not exist.
fn absolute(folder: &std::path::Path) -> String {
    fs::canonicalize(folder)
        .unwrap_or_else(|_| folder.to_path_buf())
        .display()
        .to_string()
}

fn walk_files(dir: &std::path::Path) -> Vec<String> {
    fn visit(base: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(base, &path, out);
            } else if let Ok(rel) = path.strip_prefix(base) {
                out.push(
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    visit(dir, dir, &mut out);
    out
}

fn id_list(args: &Json) -> Vec<String> {
    match args.get("ids").and_then(Json::as_list) {
        Some(items) if !items.is_empty() => items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_string))
            .collect(),
        _ => args
            .get("id")
            .and_then(Json::as_str)
            .map(|s| vec![s.to_string()])
            .unwrap_or_default(),
    }
}

/// get/neighbors accept an id like why:DEC-0002 for a cross-repository reference: switch to that repository.
fn qualified(mut args: Json) -> Json {
    let ids = id_list(&args);
    let first = ids
        .iter()
        .find_map(|i| split_qualified(i).filter(|(_, id)| is_plain_id(id)));
    if let (Some((repo, bare)), 1) = (first, ids.len()) {
        let (repo, bare) = (repo.to_string(), bare.to_string());
        args.set("repo", Json::str(repo));
        if args.get("ids").is_some() {
            args.set("ids", Json::Arr(vec![Json::str(bare)]));
        } else {
            args.set("id", Json::str(bare));
        }
    }
    args
}

// ---- search --------------------------------------------------------------------------------------------------

fn search_lines(hits: &[Hit], partial: bool) -> String {
    let rows: Vec<String> = hits
        .iter()
        .map(|h| {
            format!(
                "{} | {}{}{}",
                line(&h.s),
                float_text(h.score),
                if partial { " | partial" } else { "" },
                mark_suffix(h.mark)
            )
        })
        .collect();
    if rows.is_empty() {
        "no hits".into()
    } else {
        rows.join("\n")
    }
}

fn search(view: &View, args: &Args) -> String {
    let (hits, partial) = view.search_ex(
        &args.string("query", ""),
        &args.string("type", ""),
        args.count("limit", 10),
    );
    search_lines(&hits, partial)
}

fn find_text_lines(total: usize, hits: &[crate::graph::FoundText], limit: usize) -> String {
    let mut out = vec![format!(
        "{total} hits{}",
        if total > limit {
            format!(" (showing {limit})")
        } else {
            String::new()
        }
    )];
    for h in hits {
        out.push(format!(
            "{} | {} | {}{}",
            h.id,
            h.kind,
            h.name,
            mark_suffix(h.mark)
        ));
        out.extend(h.snippets.iter().map(|s| format!("    {s}")));
    }
    out.join("\n")
}

fn find_text(view: &View, args: &Args) -> String {
    let limit = args.count("limit", 20);
    let (total, hits) = view.find_text(&args.string("text", ""), limit, 60);
    find_text_lines(total, &hits, limit)
}

/// The outline of a JSON Schema: what a reader needs to decide whether to fetch all of it.
fn schema_summary(content: &str) -> Option<Json> {
    let schema = Json::from_value(&serde_json::from_str(content).ok()?);
    let mut out = Json::obj();
    for key in ["title", "type"] {
        if let Some(value) = schema.get(key) {
            out.set(key, value.clone());
        }
    }
    if let Some(required) = schema.get("required") {
        out.set("required", required.clone());
    }
    for key in ["properties", "$defs", "definitions"] {
        if let Some(pairs) = schema.get(key).and_then(Json::as_pairs) {
            out.set(
                key,
                Json::Arr(pairs.iter().map(|(name, _)| Json::str(name)).collect()),
            );
        }
    }
    Some(out)
}

// ---- get -----------------------------------------------------------------------------------------------------

fn get_record(view: &View, id: &str, include_files: bool, include_schema: bool) -> Json {
    let Some(mut n) = view.node(id) else {
        let mut e = Json::obj();
        let hint = match split_qualified(id) {
            Some((repo, path)) if !is_plain_id(path) => {
                format!("; to read a file use read_file(path='{path}', repo='{repo}')")
            }
            None if id.contains('/') => {
                format!("; to read a file use read_file(path='{id}', repo=...)")
            }
            _ => String::new(),
        };
        e.set("error", Json::str(format!("unknown id {id}{hint}")));
        return e;
    };
    if let Some(mark) = view.mark(id) {
        n.set("status", Json::str(mark));
    }
    let unresolved = view.unresolved(id);
    if !unresolved.is_empty() {
        n.set(
            "unresolved_refs",
            Json::Arr(unresolved.into_iter().map(Json::Str).collect()),
        );
    }
    let relations = view
        .hop(&[id.to_string()])
        .into_iter()
        .map(|r| {
            Json::Str(format!(
                "{} | {} | {}{}",
                edge(&r.s.id, r.outgoing, &r.rel, id),
                r.s.kind,
                r.s.name,
                mark_suffix(view.mark(&r.s.id))
            ))
        })
        .collect();
    n.set("relations", Json::Arr(relations));
    omit_stated_lists(&mut n, view, id);
    let kind = n
        .get("type")
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string();
    if kind == "Requirement" {
        let files = view
            .code_files(id)
            .into_iter()
            .map(|c| Json::Str(format!("{} {}: {}", c.id, c.name, c.files.join(", "))))
            .collect();
        n.set("code_files", Json::Arr(files));
    }
    if kind == "Contract" {
        let api = view
            .hop(&[id.to_string()])
            .into_iter()
            .find(|r| !r.outgoing && r.rel == "CONTAINS")
            .map(|r| r.s.id);
        if let Some(api) = api {
            let version = view
                .node(&api)
                .and_then(|a| a.get("document").and_then(|d| d.get("version")).cloned());
            n.set("api", Json::Str(api));
            if let Some(version) = version {
                n.set("api_version", version);
            }
        }
    }
    if include_files && kind == "Contract" {
        let mut files = Json::obj();
        let document = n
            .get("document_path")
            .and_then(Json::as_str)
            .map(str::to_string);
        let schema = n
            .get("schema_path")
            .and_then(Json::as_str)
            .map(str::to_string);
        if let Some(path) = &document {
            if let Some(content) = view.content(path) {
                files.set(path, Json::str(content));
            }
        }
        let mut note = None;
        if let Some(path) = &schema {
            if let Some(content) = view.content(path) {
                let length = content.chars().count();
                if include_schema || length <= SMALL_SCHEMA {
                    files.set(path, Json::str(content));
                } else {
                    note = Some(format!(
                        "schema not included ({length} chars); get(..., include_schema=true) or read_file(path='{path}', repo='{}')",
                        view.repo
                    ));
                    if let Some(summary) = schema_summary(content) {
                        n.set("schema_summary", summary);
                    }
                }
            }
        }
        n.set("files", files);
        if let Some(note) = note {
            n.set("schema_note", Json::Str(note));
        }
    }
    n
}

/// Drops each list of the document whose entries the record states elsewhere.
fn omit_stated_lists(record: &mut Json, view: &View, id: &str) {
    let Some(Json::Obj(fields)) = record.get("document") else {
        return;
    };
    let mut stated: BTreeSet<String> = view
        .hop(&[id.to_string()])
        .into_iter()
        .map(|r| r.s.id)
        .collect();
    stated.extend(view.unresolved(id));
    let files = record.get("files").and_then(Json::as_list);
    stated.extend(
        files
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .map(str::to_string),
    );
    let is_stated = |entry: &Json| entry.as_str().is_some_and(|e| stated.contains(e));
    let kept = fields
        .iter()
        .filter(|(_, value)| {
            value
                .as_list()
                .is_none_or(|list| list.is_empty() || !list.iter().all(is_stated))
        })
        .cloned()
        .collect();
    record.set("document", Json::Obj(kept));
}

fn get(view: &View, args: &Args) -> Json {
    let id = args.string("id", "");
    let (include_files, include_schema) = (
        args.flag("include_files", true),
        args.flag("include_schema", false),
    );
    if view.summary(&id).is_none() {
        let owners = view.find_id(&id);
        if owners.len() == 1 {
            let mut n = match view.g.view(&owners[0]) {
                Some(other) => get_record(&other, &id, include_files, include_schema),
                None => Json::obj(),
            };
            n.set(
                "resolved_in",
                Json::Str(format!(
                    "{id} is not in {}; showing {}:{id}",
                    view.repo, owners[0]
                )),
            );
            return n;
        }
        if !owners.is_empty() {
            let mut e = Json::obj();
            e.set(
                "error",
                Json::Str(format!("unknown id {id} in {}", view.repo)),
            );
            e.set(
                "exists_in",
                Json::Arr(
                    owners
                        .iter()
                        .map(|o| Json::Str(marked_id(view, &format!("{o}:{id}"))))
                        .collect(),
                ),
            );
            return e;
        }
    }
    get_record(view, &id, include_files, include_schema)
}

// ---- neighbors -----------------------------------------------------------------------------------------------

struct Item {
    seen: Seen,
    id: String,
    xref: bool,
}

const HUB_DISPLAY_MARGIN: usize = 5;

fn visible_relation_count(view: &View, id: &str, kind: &str) -> Option<RelationCount> {
    if !matches!(kind, "Component" | "ApiContract" | "Contract") {
        return None;
    }
    let (owner, bare) = match id.split_once(':') {
        Some((repo, bare)) => (view.g.view(repo)?, bare),
        None => (*view, id),
    };
    let relations = owner.relation_count(bare);
    (relations.count >= relations.limit.saturating_sub(HUB_DISPLAY_MARGIN)).then_some(relations)
}

fn relation_count_suffix(relations: Option<RelationCount>) -> String {
    let Some(relations) = relations else {
        return String::new();
    };
    let hub = if relations.is_hub() { ", a hub" } else { "" };
    format!(
        " | {} relations{hub} (limit {})",
        relations.count, relations.limit
    )
}

type Groups = Vec<(String, Vec<String>)>;

/// The requested ids grouped by the repository that holds them, with a note for every redirection.
fn neighbor_groups(view: &View, ids: &[String]) -> (Groups, Vec<String>) {
    let own = view.repo.to_string();
    let mut notes = Vec::new();
    let mut groups: Groups = Vec::new();
    for i in ids {
        let (mut target, bare) = match split_qualified(i) {
            Some((repo, rest)) if !rest.is_empty() && view.g.states.contains_key(repo) => {
                (repo.to_string(), rest.to_string())
            }
            _ => (own.clone(), i.clone()),
        };
        if target == own && !view.st.nodes.contains(&bare) {
            let owners = view.find_id(&bare);
            if owners.len() == 1 {
                target.clone_from(&owners[0]);
                notes.push(format!("{bare} is not in {own}; used {target}:{bare}"));
            } else if !owners.is_empty() {
                notes.push(format!(
                    "{bare} is not in {own}; exists in {} (qualify it, e.g. {}:{bare})",
                    owners.join(", "),
                    owners[0]
                ));
            }
        }
        match groups.iter_mut().find(|(t, _)| *t == target) {
            Some((_, list)) => list.push(bare),
            None => groups.push((target, vec![bare])),
        }
    }
    (groups, notes)
}

fn neighbor_start_details(view: &View, groups: &Groups) -> Vec<(String, usize, bool)> {
    let mut details = Vec::new();
    for (repo, ids) in groups {
        let Some(start_view) = view.g.view(repo) else {
            continue;
        };
        for id in ids.iter().filter(|id| start_view.st.nodes.contains(id)) {
            let relations = start_view.relation_count(id);
            let id = if repo == view.repo {
                id.clone()
            } else {
                format!("{repo}:{id}")
            };
            details.push((id, relations.count, relations.is_hub()));
        }
    }
    details
}

/// The artifacts around the start ids over all repositories, and the hubs that were not expanded.
fn merge_neighbors(
    view: &View,
    groups: &Groups,
    depth: usize,
    hubs_open: bool,
) -> (Vec<Item>, Vec<String>) {
    let own = view.repo.to_string();
    let mut start: Vec<String> = Vec::new();
    for (r, bare) in groups {
        start.extend(bare.iter().map(|i| {
            if *r == own {
                i.clone()
            } else {
                format!("{r}:{i}")
            }
        }));
    }
    let mut merged: Vec<Item> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for (target, bare) in groups {
        let Some(other) = view.g.view(target) else {
            continue;
        };
        let (seen, hub_notes) = other.bfs(bare, depth, hubs_open);
        let prefix = if *target == own {
            String::new()
        } else {
            format!("{target}:")
        };
        let qualify = |x: &str| match x.split_once(':') {
            Some((repo, bare)) if repo == own => bare.to_string(),
            Some(_) => x.to_string(),
            None => format!("{prefix}{x}"),
        };
        skipped.extend(hub_notes.iter().map(|n| format!("{prefix}{n}")));
        for (k, v) in &seen.items {
            let key = qualify(k);
            if v.distance == 0 || start.contains(&key) {
                continue;
            }
            let mut seen_item = v.clone();
            seen_item.vias = v
                .vias
                .iter()
                .map(|(f, rel, out)| (qualify(f), rel.clone(), *out))
                .collect();
            let item = Item {
                seen: seen_item,
                id: key.clone(),
                xref: key.contains(':'),
            };
            match merged.iter_mut().find(|m| m.id == key) {
                None => merged.push(item),
                Some(known) if item.seen.distance < known.seen.distance => *known = item,
                Some(known) if item.seen.distance == known.seen.distance => {
                    known.seen.score += item.seen.score;
                    for via in item.seen.vias {
                        if !known.seen.vias.contains(&via) {
                            known.seen.vias.push(via);
                        }
                    }
                }
                Some(_) => {}
            }
        }
    }
    (merged, skipped)
}

/// Keep at most `max_per_repo` artifacts of every other repository; the notes say how many were left out.
fn limit_per_repo(res: Vec<Item>, max_per_repo: usize) -> (Vec<Item>, Vec<String>) {
    let (mut taken, mut hidden): (BTreeMap<String, usize>, BTreeMap<String, usize>) =
        (BTreeMap::new(), BTreeMap::new());
    let mut kept = Vec::new();
    for r in res {
        let other = r
            .xref
            .then(|| r.id.split(':').next().unwrap_or_default().to_string());
        if let Some(o) = &other {
            if taken.get(o).copied().unwrap_or(0) >= max_per_repo {
                *hidden.entry(o.clone()).or_default() += 1;
                continue;
            }
            *taken.entry(o.clone()).or_default() += 1;
        }
        kept.push(r);
    }
    let notes = hidden
        .iter()
        .map(|(o, n)| format!("{n} more from {o} not listed (repo={o}, or max_per_repo=0)"))
        .collect();
    (kept, notes)
}

fn neighbors(view: &View, args: &Args) -> Output {
    let ids = args.list("ids").unwrap_or_default();
    let depth = args.count("depth", 1).clamp(1, 4);
    let types = args.list("types");
    let max_results = args.count("max_results", 40);
    let max_per_repo = args.count("max_per_repo", 3);
    let hubs_open = args.flag("expand_hubs", false)
        || types
            .as_ref()
            .is_some_and(|t| t.iter().any(|x| x == "Requirement"));
    let (groups, notes) = neighbor_groups(view, &ids);
    let start_details = neighbor_start_details(view, &groups);
    let (merged, mut skipped) = merge_neighbors(view, &groups, depth, hubs_open);
    let mut res: Vec<Item> = merged
        .into_iter()
        .filter(|m| {
            types
                .as_ref()
                .is_none_or(|t| t.is_empty() || t.contains(&m.seen.s.kind))
        })
        .collect();
    res.sort_by(|a, b| {
        (a.seen.distance, a.seen.s.kind == "Test")
            .cmp(&(b.seen.distance, b.seen.s.kind == "Test"))
            .then_with(|| b.seen.score.total_cmp(&a.seen.score))
            .then_with(|| a.seen.s.kind.cmp(&b.seen.s.kind))
            .then_with(|| a.id.cmp(&b.id))
    });
    if max_per_repo > 0 {
        let (kept, hidden) = limit_per_repo(res, max_per_repo);
        res = kept;
        skipped.extend(hidden);
    }
    let total = res.len();
    let shown: Vec<&Item> = res.iter().take(max_results).collect();
    let also_named = unlisted_marks(view, &shown, &start_details, &skipped);
    if args.flag("verbose", false) {
        let mut out = Json::obj();
        out.set("start", Json::Arr(ids.iter().map(Json::str).collect()));
        out.set("total", Json::count(total));
        out.set(
            "results",
            Json::Arr(shown.iter().map(|r| verbose_item(view, r)).collect()),
        );
        out.set(
            "start_details",
            Json::Arr(
                start_details
                    .into_iter()
                    .map(|(detail_id, relation_count, hub)| {
                        let detail_id = detail_id.as_str();
                        let mut detail = Json::obj();
                        detail.set("id", Json::str(detail_id));
                        detail.set("relation_count", Json::count(relation_count));
                        detail.set("hub", Json::Bool(hub));
                        if let Some(mark) = view.mark(detail_id) {
                            detail.set("status", Json::str(mark));
                        }
                        detail
                    })
                    .collect(),
            ),
        );
        if !also_named.is_empty() {
            out.set(
                "also_named",
                Json::Arr(also_named.iter().map(Json::str).collect()),
            );
        }
        return Output::Data(out);
    }
    let mut lines = Vec::new();
    for r in &shown {
        let edges: Vec<String> = r
            .seen
            .vias
            .iter()
            .map(|(via, rel, out)| {
                if *out {
                    format!("{via} -{rel}-> {}", r.id)
                } else {
                    format!("{} -{rel}-> {via}", r.id)
                }
            })
            .collect();
        let extra = if edges.len() > 3 {
            format!("; +{} more", edges.len() - 3)
        } else {
            String::new()
        };
        let summary = Summary {
            id: r.id.clone(),
            ..r.seen.s.clone()
        };
        let relations = relation_count_suffix(visible_relation_count(view, &r.id, &summary.kind));
        lines.push(format!(
            "{} | d{} {}{extra}{relations}{}",
            line(&summary),
            r.seen.distance,
            edges.iter().take(3).cloned().collect::<Vec<_>>().join("; "),
            mark_suffix(view.mark(&r.id))
        ));
    }
    let mut head = format!(
        "{total} artifacts within depth {depth} of {}",
        ids.join(", ")
    );
    if total > shown.len() {
        head = format!(
            "{head} (truncated: showing {}, {} left out; narrow with types, e.g. types=[\"Requirement\"], or raise max_results)",
            shown.len(),
            total - shown.len()
        );
    }
    if !skipped.is_empty() {
        lines.push(format!(
            "not expanded or summarized (many relations): {}",
            skipped.join("; ")
        ));
    }
    let mut all = vec![head];
    all.extend(notes);
    all.extend(start_details.into_iter().map(|(id, relation_count, hub)| {
        let marker = if hub { " (hub)" } else { "" };
        format!(
            "Start artifact {id} | relations: {relation_count}{marker}{}",
            mark_suffix(view.mark(&id))
        )
    }));
    all.extend(lines);
    if !also_named.is_empty() {
        all.push(format!("also named above: {}", also_named.join(", ")));
    }
    Output::Text(all.join("\n"))
}

/// The historical artifacts that edges or notes name without a row or start line of their own.
fn unlisted_marks(
    view: &View,
    shown: &[&Item],
    start_details: &[(String, usize, bool)],
    skipped: &[String],
) -> Vec<String> {
    let listed: BTreeSet<&str> = shown
        .iter()
        .map(|r| r.id.as_str())
        .chain(start_details.iter().map(|d| d.0.as_str()))
        .collect();
    let named: BTreeSet<&str> = shown
        .iter()
        .flat_map(|r| r.seen.vias.iter().take(3).map(|v| v.0.as_str()))
        .chain(skipped.iter().map(String::as_str))
        .collect();
    named
        .difference(&listed)
        .filter(|id| view.mark(id).is_some())
        .map(|id| marked_id(view, id))
        .collect()
}

fn verbose_item(view: &View, r: &Item) -> Json {
    let mut o = Json::obj();
    o.set("distance", Json::count(r.seen.distance));
    o.set("via", Json::str(&r.seen.via));
    o.set("rel", Json::str(&r.seen.rel));
    o.set("outgoing", Json::Bool(r.seen.outgoing));
    o.set("type", Json::str(&r.seen.s.kind));
    o.set("name", Json::str(&r.seen.s.name));
    o.set("area", Json::str(&r.seen.s.area));
    o.set("path", Json::str(&r.seen.s.path));
    o.set("score", Json::Float(round(r.seen.score, 3)));
    o.set(
        "vias",
        Json::Arr(
            r.seen
                .vias
                .iter()
                .map(|(f, rel, out)| {
                    Json::Arr(vec![Json::str(f), Json::str(rel), Json::Bool(*out)])
                })
                .collect(),
        ),
    );
    o.set("id", Json::str(&r.id));
    o.set("xref", Json::Bool(r.xref));
    if let Some(mark) = view.mark(&r.id) {
        o.set("status", Json::str(mark));
    }
    if let Some(relations) = visible_relation_count(view, &r.id, &r.seen.s.kind) {
        o.set("relation_count", Json::count(relations.count));
        o.set("hub", Json::Bool(relations.is_hub()));
        o.set("hub_limit", Json::count(relations.limit));
    }
    o
}

// ---- related and for_files -----------------------------------------------------------------------------------

fn related(view: &View, args: &Args) -> String {
    let id = args.string("id", "");
    match view.related(&id, args.count("limit", 10)) {
        None => format!("{} is not a requirement", marked_id(view, &id)),
        Some(rows) if rows.is_empty() => "nothing related".into(),
        Some(rows) => rows
            .iter()
            .map(|r| {
                format!(
                    "{} | {} | {}{}",
                    line(&r.s),
                    float_text(r.score),
                    r.shares
                        .iter()
                        .map(|shared| marked_id(view, shared))
                        .collect::<Vec<_>>()
                        .join(", "),
                    mark_suffix(view.mark(&r.s.id))
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn for_files(view: &View, args: &Args) -> String {
    let paths = args.list("paths").unwrap_or_default();
    let own = view.for_files(&paths);
    let mut out: Vec<String> = Vec::new();
    if !view
        .counts()
        .iter()
        .any(|(k, n)| k == "Component" && *n > 0)
    {
        out.push("this repository has no components yet, so file ownership is unknown".into());
    }
    for c in &own.comps {
        let relations = relation_count_suffix(visible_relation_count(view, &c.id, "Component"));
        out.push(format!(
            "{} | {} | files: {}{relations}",
            c.id,
            c.name,
            c.files.join(", ")
        ));
        let mut reqs = c.reqs.clone();
        reqs.sort();
        out.push(match &c.relevant {
            None => format!(
                "    requirements ({}): {}",
                reqs.len(),
                marked_ids(view, &reqs)
            ),
            Some(relevant) if relevant.is_empty() => format!(
                "    requirements ({}, a hub): none names these files; narrow down with search",
                reqs.len()
            ),
            Some(relevant) => format!(
                "    requirements ({}, a hub): {} name these files: {}; the others are not listed, narrow down with search",
                reqs.len(),
                relevant.len(),
                marked_ids(view, relevant)
            ),
        });
    }
    for (path, s) in &own.artifacts {
        let relations = relation_count_suffix(visible_relation_count(view, &s.id, &s.kind));
        out.push(format!(
            "{path} | file of {} | {} | {}{relations}{}",
            s.id,
            s.kind,
            s.name,
            mark_suffix(view.mark(&s.id))
        ));
    }
    for (id, reqs) in &own.tests {
        let mut reqs = reqs.clone();
        reqs.sort();
        out.push(format!(
            "{id} | Test | cites {}: {}",
            reqs.len(),
            marked_ids(view, &reqs)
        ));
    }
    if !own.unowned.is_empty() {
        let listed: Vec<String> = own
            .unowned
            .iter()
            .map(|p| {
                let neighbors = own.folder_owners.get(p).map_or(&[][..], Vec::as_slice);
                match &view.st.code {
                    None if neighbors.is_empty() => p.clone(),
                    None => format!("{p} (neighbors in same folder: {})", neighbors.join(", ")),
                    Some(code) if !any_match(code, p) => {
                        format!("{p} (outside the code patterns)")
                    }
                    Some(_) => match neighbors {
                        [] => format!("{p} (add to a component's files)"),
                        [id] => format!("{p} (add to the files of {id}, a neighbor in the same folder)"),
                        _ => format!(
                            "{p} (add to the files of one of these neighbors in the same folder: {})",
                            neighbors.join(", ")
                        ),
                    },
                }
            })
            .collect();
        out.push(format!("no component owns: {}", listed.join(", ")));
    }
    if out.is_empty() {
        "no component owns these paths".into()
    } else {
        out.join("\n")
    }
}

/// Used by the web UI as well: is the text a single (qualified) reference.
#[must_use]
pub fn is_reference(text: &str) -> bool {
    is_qref(text)
}
