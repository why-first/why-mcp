//! The tools of the server: what an agent can ask, and how the answers read.

use std::collections::BTreeMap;
use std::fs;

use anyhow::Result;

use crate::config::Config;
use crate::fresh::Served;
use crate::glob::any_match;
use crate::graph::{Graph, Hit, Seen, Summary, View};
use crate::ingest::is_qref;
use crate::json::{Json, float_text, round};
use crate::telemetry::Telemetry;

pub const VERSION: &str = "why-1";
const SMALL_SCHEMA: usize = 1500; // characters; larger schemas come with include_schema=true or read_file

pub enum Output {
    Text(String),
    Data(Json),
}

impl Output {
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
            Some(Json::Float(f)) => *f as i64,
            Some(Json::Str(s)) => s.trim().parse().unwrap_or(default),
            _ => default,
        }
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
    pub fn new(config: Config) -> Server {
        let telemetry = Telemetry::new(config.telemetry);
        Server {
            config,
            served: Served::default(),
            telemetry,
        }
    }

    pub fn ensure_fresh(&mut self) -> Result<bool> {
        self.served.ensure_fresh(&self.config, false)
    }

    fn graph(&self) -> &Graph {
        &self.served.graph
    }

    /// The repository to query: the given one, or the only one served.
    fn resolve(&self, repo: &str) -> std::result::Result<String, String> {
        let names = self.graph().repos();
        if names.iter().any(|n| n == repo) {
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
        let hint =
            " Use search or find_text with repo=\"all\" to look across the served repositories.";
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
                self.served.ensure_fresh(&self.config, true)?;
                return Ok(Output::Text("reindexed".into()));
            }
            "feedback" if self.telemetry.enabled => {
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
        let result = self.dispatch(name, &Args(&args), &repo_name)?;
        let chars = result.text().chars().count();
        self.telemetry.record(
            "usage.jsonl",
            vec![
                ("v", Json::str(VERSION)),
                ("repo", Json::str(&repo_name)),
                ("tool", Json::str(name)),
                ("args", args.clone()),
                ("chars", Json::Int(chars as i64)),
            ],
        );
        Ok(result)
    }

    fn dispatch(&self, name: &str, args: &Args, repo: &str) -> Result<Output> {
        let graph = self.graph();
        if repo == "all" {
            return Ok(Output::Text(if name == "search" {
                self.search_all(args)
            } else {
                self.find_text_all(args)
            }));
        }
        let view = graph.view(repo).expect("a resolved repository is served");
        Ok(match name {
            "search" => Output::Text(search(&view, args)),
            "find_text" => Output::Text(find_text(&view, args)),
            "get" => Output::Data(get(&view, args)),
            "neighbors" => neighbors(&view, args),
            "related" => Output::Text(related(&view, args)),
            "for_files" => Output::Text(for_files(&view, args)),
            "read_file" => Output::Text(self.read_file(args, repo)),
            _ => unreachable!("tools are checked before"),
        })
    }

    fn search_all(&self, args: &Args) -> String {
        let (hits, partial) = self.graph().search_all(
            &args.string("query", ""),
            &args.string("type", ""),
            args.int("limit", 10).max(0) as usize,
        );
        search_lines(&hits, partial)
    }

    fn find_text_all(&self, args: &Args) -> String {
        let (text, limit) = (
            args.string("text", ""),
            args.int("limit", 20).max(0) as usize,
        );
        let (mut total, mut hits) = (0, Vec::new());
        for name in self.graph().repos() {
            let view = self
                .graph()
                .view(&name)
                .expect("a listed repository is served");
            let (n, found) = view.find_text(&text, limit, 60);
            total += n;
            hits.extend(found.into_iter().map(|mut h| {
                h.id = format!("{name}:{}", h.id);
                h
            }));
        }
        hits.truncate(limit);
        find_text_lines(total, &hits, limit)
    }

    fn read_file(&self, args: &Args, repo: &str) -> String {
        let path = args.string("path", "");
        let Some(entry) = self.config.repos().into_iter().find(|r| r.name == repo) else {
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

    fn feedback(&self, args: &Args) -> String {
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
            number.parse::<i64>().map(Json::Int).unwrap_or(Json::Null),
        ));
        for key in ["helpful", "found_via_mcp", "missed", "comment"] {
            entry.push((key, Json::str(args.string(key, ""))));
        }
        self.telemetry.record("feedback.jsonl", entry);
        "feedback recorded, thank you".into()
    }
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
        .find(|i| split_qualified(i).is_some_and(|(_, id)| is_plain_id(id)));
    if let (Some(first), 1) = (first, ids.len()) {
        let (repo, bare) = split_qualified(first).expect("checked above");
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
                "{} | {}{}",
                line(&h.s),
                float_text(h.score),
                if partial { " | partial" } else { "" }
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
        args.int("limit", 10).max(0) as usize,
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
        out.push(format!("{} | {} | {}", h.id, h.kind, h.name));
        out.extend(h.snippets.iter().map(|s| format!("    {s}")));
    }
    out.join("\n")
}

fn find_text(view: &View, args: &Args) -> String {
    let limit = args.int("limit", 20).max(0) as usize;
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
        e.set("error", Json::str(format!("unknown id {id}")));
        return e;
    };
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
                "{} | {} | {}",
                edge(&r.s.id, r.outgoing, &r.rel, id),
                r.s.kind,
                r.s.name
            ))
        })
        .collect();
    n.set("relations", Json::Arr(relations));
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

fn get(view: &View, args: &Args) -> Json {
    let id = args.string("id", "");
    let (include_files, include_schema) = (
        args.flag("include_files", true),
        args.flag("include_schema", false),
    );
    if view.summary(&id).is_none() {
        let owners = view.find_id(&id);
        if owners.len() == 1 {
            let other = view.g.view(&owners[0]).expect("an owner is served");
            let mut n = get_record(&other, &id, include_files, include_schema);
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
                        .map(|o| Json::Str(format!("{o}:{id}")))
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

fn neighbors(view: &View, args: &Args) -> Output {
    let ids = args.list("ids").unwrap_or_default();
    let own = view.repo.to_string();
    let depth = args.int("depth", 1).clamp(1, 4) as usize;
    let types = args.list("types");
    let max_results = args.int("max_results", 40).max(0) as usize;
    let max_per_repo = args.int("max_per_repo", 3);
    let expand = args.flag("expand_hubs", false);
    let mut notes = Vec::new();
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for i in &ids {
        let (mut target, bare) = match split_qualified(i) {
            Some((repo, rest)) if !rest.is_empty() && view.g.states.contains_key(repo) => {
                (repo.to_string(), rest.to_string())
            }
            _ => (own.clone(), i.clone()),
        };
        if target == own && !view.st.nodes.contains(&bare) {
            let owners = view.find_id(&bare);
            if owners.len() == 1 {
                target = owners[0].clone();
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
    let mut start: Vec<String> = Vec::new();
    for (r, bare) in &groups {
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
    for (target, bare) in &groups {
        let Some(other) = view.g.view(target) else {
            continue;
        };
        let hubs_open = expand
            || types
                .as_ref()
                .is_some_and(|t| t.iter().any(|x| x == "Requirement"));
        let (seen, hub_notes) = other.bfs(bare, depth, hubs_open);
        let prefix = if *target == own {
            String::new()
        } else {
            format!("{target}:")
        };
        let qualify = |x: &str| {
            if x.contains(':') {
                x.to_string()
            } else {
                format!("{prefix}{x}")
            }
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
                xref: k.contains(':'),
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
        let (mut taken, mut hidden): (BTreeMap<String, i64>, BTreeMap<String, usize>) =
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
        res = kept;
        skipped.extend(
            hidden.iter().map(|(o, n)| {
                format!("{n} more from {o} not listed (repo={o}, or max_per_repo=0)")
            }),
        );
    }
    let total = res.len();
    let shown: Vec<&Item> = res.iter().take(max_results).collect();
    if args.flag("verbose", false) {
        let mut out = Json::obj();
        out.set("start", Json::Arr(ids.iter().map(Json::str).collect()));
        out.set("total", Json::Int(total as i64));
        out.set(
            "results",
            Json::Arr(shown.iter().map(|r| verbose_item(r)).collect()),
        );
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
        lines.push(format!(
            "{} | d{} {}{extra}",
            line(&summary),
            r.seen.distance,
            edges.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    let mut head = format!(
        "{total} artifacts within depth {depth} of {}",
        ids.join(", ")
    );
    if total > shown.len() {
        head += &format!(
            " (showing {}; narrow with types or raise max_results)",
            shown.len()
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
    all.extend(lines);
    Output::Text(all.join("\n"))
}

fn verbose_item(r: &Item) -> Json {
    let mut o = Json::obj();
    o.set("distance", Json::Int(r.seen.distance as i64));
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
    o
}

// ---- related and for_files -----------------------------------------------------------------------------------

fn related(view: &View, args: &Args) -> String {
    let id = args.string("id", "");
    match view.related(&id, args.int("limit", 10).max(0) as usize) {
        None => format!("{id} is not a requirement"),
        Some(rows) if rows.is_empty() => "nothing related".into(),
        Some(rows) => rows
            .iter()
            .map(|r| {
                format!(
                    "{} | {} | {}",
                    line(&r.s),
                    float_text(r.score),
                    r.shares.join(", ")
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
        out.push(format!(
            "{} | {} | files: {}",
            c.id,
            c.name,
            c.files.join(", ")
        ));
        let mut reqs = c.reqs.clone();
        reqs.sort();
        out.push(format!(
            "    requirements ({}): {}",
            reqs.len(),
            reqs.join(" ")
        ));
    }
    for (path, s) in &own.artifacts {
        out.push(format!(
            "{path} | file of {} | {} | {}",
            s.id, s.kind, s.name
        ));
    }
    for (id, reqs) in &own.tests {
        let mut reqs = reqs.clone();
        reqs.sort();
        out.push(format!(
            "{id} | Test | cites {}: {}",
            reqs.len(),
            reqs.join(" ")
        ));
    }
    if !own.unowned.is_empty() {
        out.push(format!("no component owns: {}", own.unowned.join(", ")));
    }
    if out.is_empty() {
        "no component owns these paths".into()
    } else {
        out.join("\n")
    }
}

/// Used by the web UI as well: is the text a single (qualified) reference.
pub fn is_reference(text: &str) -> bool {
    is_qref(text)
}
