//! Loads the files of one repository into nodes and edges.
//!
//! One node per artifact (the full document is kept), one directed relationship per reference. Relationships are
//! stored once; the graph traverses them in both directions, so the reverse view needs no duplicate edges.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};

use crate::config::Repo;
use crate::glob::any_match;
use crate::json::Json;
use crate::yaml;

const PREFIXES: [&str; 6] = ["REQ", "DEC", "COMP", "API", "CON", "UC"];
const PRUNE: [&str; 6] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "__pycache__",
];
const CODE_SUFFIXES: [&str; 16] = [
    ".rs", ".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".kt", ".java", ".go", ".cs", ".rb",
    ".php", ".swift", ".scala", ".sh",
];
const TEST_DIRS: [&str; 5] = ["test", "tests", "__tests__", "spec", "specs"];
const SKIP_ROOT_MD: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const MAIN_KEYS: [&str; 5] = ["description", "purpose", "decision", "scope", "summary"];
const WHY_KEYS: [&str; 2] = ["rationale", "context"];

pub fn log(message: &str) {
    eprintln!("{message}");
}

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub area: String,
    pub path: String,
    /// The full artifact document; absent for documents and tests.
    pub doc: Option<Json>,
    pub text: String,
    pub f_main: String,
    pub f_why: String,
    pub f_rest: String,
    pub files: Option<Vec<String>>,
    pub document_path: Option<String>,
    pub schema_path: Option<String>,
}

/// Nodes in insertion order with lookup by id.
#[derive(Debug, Default)]
pub struct Nodes {
    list: Vec<Node>,
    index: HashMap<String, usize>,
}

impl Nodes {
    pub fn insert(&mut self, node: Node) {
        if let Some(&i) = self.index.get(&node.id) {
            self.list[i] = node;
        } else {
            self.index.insert(node.id.clone(), self.list.len());
            self.list.push(node);
        }
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Node> {
        self.index.get(id).map(|&i| &self.list[i])
    }

    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Node> {
        self.list.iter()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// Edges (source, target, relationship) in insertion order, each with the fields it was found in.
#[derive(Debug, Default)]
pub struct EdgeMap<K: std::hash::Hash + Eq + Clone> {
    pub items: Vec<(K, BTreeSet<String>)>,
    index: HashMap<K, usize>,
}

impl<K: std::hash::Hash + Eq + Clone> EdgeMap<K> {
    pub fn add(&mut self, key: K, field: &str) {
        if let Some(&i) = self.index.get(&key) {
            self.items[i].1.insert(field.to_string());
        } else {
            self.index.insert(key.clone(), self.items.len());
            self.items.push((key, BTreeSet::from([field.to_string()])));
        }
    }

    pub fn set(&mut self, key: K, fields: BTreeSet<String>) {
        if let Some(&i) = self.index.get(&key) {
            self.items[i].1 = fields;
        } else {
            self.index.insert(key.clone(), self.items.len());
            self.items.push((key, fields));
        }
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.items.retain(|(k, _)| keep(k));
        self.index = self
            .items
            .iter()
            .enumerate()
            .map(|(i, (k, _))| (k.clone(), i))
            .collect();
    }
}

pub type Edge = (String, String, String);
pub type CrossEdge = (String, String, String, String);

#[derive(Debug, Default)]
pub struct Loaded {
    pub nodes: Nodes,
    pub edges: EdgeMap<Edge>,
    pub xedges: EdgeMap<CrossEdge>,
}

// ---- references --------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub struct RefMatch {
    pub start: usize,
    pub end: usize,
    pub qualifier: Option<String>,
    pub id: String,
    pub id_start: usize,
    pub id_end: usize,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn id_at(chars: &[char], i: usize) -> Option<usize> {
    if i > 0 && is_word(chars[i - 1]) {
        return None;
    }
    for prefix in PREFIXES {
        let n = prefix.chars().count();
        if chars.len() >= i + n + 5
            && chars[i..i + n].iter().copied().eq(prefix.chars())
            && chars[i + n] == '-'
            && chars[i + n + 1..i + n + 5].iter().all(char::is_ascii_digit)
        {
            let end = i + n + 5;
            return (end == chars.len() || !is_word(chars[end])).then_some(end);
        }
    }
    None
}

/// Every artifact ID in a text, with the repository qualifier (`repo:ID`) when it has one.
#[must_use]
pub fn scan_refs(text: &str) -> Vec<RefMatch> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<RefMatch> = Vec::new();
    let mut taken = 0;
    let mut i = 0;
    while i < chars.len() {
        let Some(end) = id_at(&chars, i) else {
            i += 1;
            continue;
        };
        let (mut start, mut qualifier) = (i, None);
        if i >= 2 && chars[i - 1] == ':' {
            let mut q = i - 1;
            while q > taken
                && (chars[q - 1].is_ascii_lowercase()
                    || chars[q - 1].is_ascii_digit()
                    || chars[q - 1] == '_'
                    || chars[q - 1] == '-')
            {
                q -= 1;
            }
            let before_ok = q == 0 || !(is_word(chars[q - 1]) || chars[q - 1] == '-');
            if q < i - 1 && chars[q].is_ascii_lowercase() && before_ok {
                qualifier = Some(chars[q..i - 1].iter().collect::<String>());
                start = q;
            }
        }
        out.push(RefMatch {
            start,
            end,
            qualifier,
            id: chars[i..end].iter().collect(),
            id_start: i,
            id_end: end,
        });
        taken = end;
        i = end;
    }
    out
}

/// (repository qualifier or None, ID) for every ID in a text, without those that are part of a path or URL.
#[must_use]
pub fn find_refs(text: &str) -> Vec<(Option<String>, String)> {
    let chars: Vec<char> = text.chars().collect();
    scan_refs(text)
        .into_iter()
        .filter(|m| {
            (m.id_start == 0 || chars[m.id_start - 1] != '/')
                && !chars[m.id_end..]
                    .iter()
                    .take(5)
                    .copied()
                    .eq(".yaml".chars())
        })
        .map(|m| (m.qualifier, m.id))
        .collect()
}

/// Whether a whole text is one (qualified) ID.
#[must_use]
pub fn is_qref(text: &str) -> bool {
    let n = text.chars().count();
    scan_refs(text)
        .first()
        .is_some_and(|m| m.start == 0 && m.end == n)
}

fn structured(prefix: &str, key: &str) -> &'static str {
    match (prefix, key) {
        ("REQ", "decisions") => "DECIDED_BY",
        ("COMP", "requirements") => "REALIZES",
        ("COMP", "depends_on") => "DEPENDS_ON",
        ("COMP", "out_of_scope") => "DELEGATES_TO",
        ("DEC", "supersedes") => "SUPERSEDES",
        ("CON", "requirements") => "SPECIFIES",
        _ => "MENTIONS",
    }
}

fn kind_of(prefix: &str) -> String {
    match prefix {
        "REQ" => "Requirement",
        "DEC" => "Decision",
        "COMP" => "Component",
        "API" => "ApiContract",
        "CON" => "Contract",
        "UC" => "UseCase",
        other => other,
    }
    .to_string()
}

/// Every string inside a document, in order.
pub fn texts(value: &Json, out: &mut Vec<String>) {
    match value {
        Json::Str(s) => out.push(s.clone()),
        Json::Arr(items) => items.iter().for_each(|i| texts(i, out)),
        Json::Obj(pairs) => pairs.iter().for_each(|(_, v)| texts(v, out)),
        _ => {}
    }
}

fn all_texts(value: &Json) -> Vec<String> {
    let mut out = Vec::new();
    texts(value, &mut out);
    out
}

// ---- files ---------------------------------------------------------------------------------------------------

fn suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

fn posix(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every file below the repository root in the order a directory walk visits them: the files of a directory
/// first, then its subdirectories. Pruned and (unless listed) hidden directories are skipped.
#[must_use]
pub fn walk(repo: &Repo) -> Vec<PathBuf> {
    fn visit(dir: &Path, repo: &Repo, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let is_dir = kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
            if is_dir {
                if kind.is_dir()
                    && !PRUNE.contains(&name.as_str())
                    && (!name.starts_with('.') || repo.hidden_dirs.contains(&name))
                {
                    dirs.push((name, entry.path()));
                }
            } else {
                files.push((name, entry.path()));
            }
        }
        files.sort();
        dirs.sort();
        out.extend(files.into_iter().map(|(_, p)| p));
        for (_, sub) in dirs {
            visit(&sub, repo, out);
        }
    }
    let mut out = Vec::new();
    visit(&repo.root, repo, &mut out);
    out
}

fn relative(repo: &Repo, path: &Path) -> String {
    posix(path.strip_prefix(&repo.root).unwrap_or(path))
}

/// A test file: matches the declared patterns, else the conventions (a test directory or a test file name).
/// Whether it counts is decided by citing a requirement.
#[must_use]
pub fn is_test(rel: &str, repo: &Repo) -> bool {
    if !repo.tests.is_empty() {
        return any_match(&repo.tests, rel);
    }
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if !CODE_SUFFIXES.contains(&suffix(name)) {
        return false;
    }
    let named = name.starts_with("test_")
        || name.contains("_test.")
        || name.contains("Test.")
        || name.contains("Tests.")
        || name.contains(".test.")
        || name.contains(".spec.");
    let parts: Vec<&str> = rel.split('/').collect();
    named
        || parts[..parts.len() - 1]
            .iter()
            .any(|p| TEST_DIRS.contains(&p.to_lowercase().as_str()))
}

/// Markdown listed under docs; the files agents get preloaded are never indexed.
#[must_use]
pub fn is_text(rel: &str, repo: &Repo) -> bool {
    if suffix(rel.rsplit('/').next().unwrap_or(rel)) != ".md"
        || (SKIP_ROOT_MD.contains(&rel) && !rel.contains('/'))
    {
        return false;
    }
    any_match(&repo.docs, rel)
}

#[must_use]
pub fn is_why(rel: &str) -> bool {
    rel.split('/').next() == Some("why")
        && matches!(
            suffix(rel.rsplit('/').next().unwrap_or(rel)),
            ".md" | ".json" | ".yaml"
        )
}

/// Every file the graph is built from.
#[must_use]
pub fn source_files(repo: &Repo) -> Vec<PathBuf> {
    walk(repo)
        .into_iter()
        .filter(|p| {
            let rel = relative(repo, p);
            is_why(&rel) || is_test(&rel, repo) || is_text(&rel, repo)
        })
        .collect()
}

fn title_of(content: &str, fallback: &str) -> String {
    content
        .lines()
        .find_map(|l| l.strip_prefix("# "))
        .map_or_else(|| fallback.to_string(), |t| t.trim().to_string())
}

/// path -> (title, text) of the documentation that `find_text` covers besides the graph.
#[must_use]
pub fn load_texts(repo: &Repo) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for path in walk(repo) {
        let rel = relative(repo, &path);
        if is_text(&rel, repo) {
            if let Ok(content) = fs::read_to_string(&path) {
                let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                out.push((rel, title_of(&content, &name), content));
            }
        }
    }
    out
}

fn visit(dir: &Path, extensions: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => visit(&path, extensions, out),
            Ok(_) if path.is_file() => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if extensions.contains(&suffix(&name)) {
                    out.push(path);
                }
            }
            _ => {}
        }
    }
}

fn files_below(root: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    visit(root, extensions, &mut out);
    out.sort_by_key(|p| {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    });
    out
}

fn split_text(doc: &Json) -> (String, String, String) {
    let (mut main, mut why, mut rest) = (Vec::new(), Vec::new(), Vec::new());
    if let Json::Obj(pairs) = doc {
        for (key, value) in pairs {
            if ["id", "name", "area"].contains(&key.as_str()) {
                continue;
            }
            let target = if MAIN_KEYS.contains(&key.as_str()) {
                &mut main
            } else if WHY_KEYS.contains(&key.as_str()) {
                &mut why
            } else {
                &mut rest
            };
            texts(value, target);
        }
    }
    (main.join(" "), why.join(" "), rest.join(" "))
}

/// Lexical path normalization below a root; `None` when the path leaves the root.
fn within(root_relative: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for component in root_relative.components() {
        match component {
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

fn link_targets(content: &str) -> Vec<String> {
    let chars: Vec<char> = content.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < chars.len() {
        if chars[i] == ']' && chars[i + 1] == '(' {
            let start = i + 2;
            let mut end = start;
            while end < chars.len()
                && !matches!(chars[end], ')' | '#')
                && !chars[end].is_whitespace()
            {
                end += 1;
            }
            if end > start {
                out.push(chars[start..end].iter().collect());
            }
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// The requirement IDs a line cites with `@verifies`, in order.
#[must_use]
pub fn cited_ids(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let marker: Vec<char> = "@verifies".chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + marker.len() <= chars.len() {
        if chars[i..i + marker.len()] != marker[..] {
            i += 1;
            continue;
        }
        let mut j = i + marker.len();
        let gap = j;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if j == gap {
            i += 1;
            continue;
        }
        let mut found = false;
        loop {
            let id: String = chars[j..(j + 8).min(chars.len())].iter().collect();
            if id.len() == 8
                && id.starts_with("REQ-")
                && id[4..].chars().all(|c| c.is_ascii_digit())
            {
                out.push(id);
                found = true;
                j += 8;
                while j < chars.len() && (chars[j] == ',' || chars[j].is_whitespace()) {
                    j += 1;
                }
            } else {
                break;
            }
        }
        i = if found { j } else { i + 1 };
    }
    out
}

// ---- loading -------------------------------------------------------------------------------------------------

fn blank_node(id: &str, kind: &str, name: &str, path: &str) -> Node {
    Node {
        id: id.into(),
        kind: kind.into(),
        name: name.into(),
        path: path.into(),
        ..Node::default()
    }
}

fn add_edge(
    loaded: &mut Loaded,
    own: &str,
    src: &str,
    qualifier: Option<String>,
    tid: &str,
    rel: &str,
    field: &str,
) {
    match qualifier {
        Some(q) if q != own => loaded
            .xedges
            .add((src.into(), q, tid.into(), rel.into()), field),
        _ if tid != src => loaded
            .edges
            .add((src.into(), tid.into(), rel.into()), field),
        _ => {}
    }
}

fn add_edges(loaded: &mut Loaded, own: &str, src: &str, prefix: &str, doc: &Json) {
    if let Json::Obj(pairs) = doc {
        for (key, value) in pairs {
            let rel = structured(prefix, key);
            for text in all_texts(value) {
                for (qualifier, tid) in find_refs(&text) {
                    add_edge(loaded, own, src, qualifier, &tid, rel, key);
                }
            }
        }
    }
}

/// Add the node of one document; returns the prefix of its ID.
fn add_node(
    loaded: &mut Loaded,
    doc: &Json,
    path: &str,
    extra: (Option<String>, Option<String>),
) -> Option<String> {
    let id = doc.get("id")?.as_str()?.to_string();
    let prefix = id.split('-').next().unwrap_or_default().to_string();
    let (main, why, rest) = split_text(doc);
    let mut strings = Vec::new();
    texts(doc, &mut strings);
    let files = doc.get("files").and_then(Json::as_list).map(|items| {
        items
            .iter()
            .map(|f| f.as_str().map_or_else(|| f.compact(), str::to_string))
            .collect()
    });
    loaded.nodes.insert(Node {
        id,
        kind: kind_of(&prefix),
        name: doc
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string(),
        area: doc
            .get("area")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string(),
        path: path.to_string(),
        doc: Some(doc.clone()),
        text: strings.join(" "),
        f_main: main,
        f_why: why,
        f_rest: rest,
        files,
        document_path: extra.0,
        schema_path: extra.1,
    });
    Some(prefix)
}

/// Reads the artifacts in why/ into nodes and edges.
fn load_artifacts(repo: &Repo, loaded: &mut Loaded) -> Result<()> {
    let root = &repo.root;
    let own = repo.name.as_str();
    for file in files_below(&root.join("why"), &[".yaml"]) {
        let rel_path = relative(repo, &file);
        let text = fs::read_to_string(&file).with_context(|| format!("cannot read {rel_path}"))?;
        let Some(doc) = yaml::parse(&text).with_context(|| rel_path.clone())? else {
            continue;
        };
        let Some(id) = doc.get("id").and_then(Json::as_str).map(str::to_string) else {
            continue;
        };
        if id.starts_with("API-") {
            let head = Json::Obj(
                doc.as_pairs()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(k, _)| k != "contracts")
                    .collect(),
            );
            let Some(prefix) = add_node(loaded, &head, &rel_path, (None, None)) else {
                continue;
            };
            add_edges(loaded, own, &id, &prefix, &head);
            let base = rel_path.rsplit_once('/').map_or("", |(dir, _)| dir);
            for contract in doc
                .get("contracts")
                .and_then(Json::as_list)
                .cloned()
                .unwrap_or_default()
            {
                let Some(cid) = contract
                    .get("id")
                    .and_then(Json::as_str)
                    .map(str::to_string)
                else {
                    continue;
                };
                let (mut document_path, mut schema_path) = (None, None);
                for key in ["document", "schema"] {
                    if let Some(target) = contract
                        .get(key)
                        .and_then(Json::as_str)
                        .filter(|t| !t.is_empty())
                    {
                        let joined = if base.is_empty() {
                            target.to_string()
                        } else {
                            format!("{base}/{target}")
                        };
                        loaded
                            .edges
                            .add((cid.clone(), joined.clone(), "DOCUMENTED_BY".into()), key);
                        if key == "document" {
                            document_path = Some(joined);
                        } else {
                            schema_path = Some(joined);
                        }
                    }
                }
                for target in contract
                    .get("resources")
                    .and_then(Json::as_list)
                    .into_iter()
                    .flatten()
                    .filter_map(Json::as_str)
                {
                    let joined = if base.is_empty() {
                        target.to_string()
                    } else {
                        format!("{base}/{target}")
                    };
                    loaded
                        .edges
                        .add((cid.clone(), joined, "DOCUMENTED_BY".into()), "resources");
                }
                add_node(loaded, &contract, &rel_path, (document_path, schema_path));
                loaded
                    .edges
                    .add((id.clone(), cid.clone(), "CONTAINS".into()), "contracts");
                add_edges(loaded, own, &cid, "CON", &contract);
            }
        } else if let Some(prefix) = add_node(loaded, &doc, &rel_path, (None, None)) {
            add_edges(loaded, own, &id, &prefix, &doc);
        }
    }
    Ok(())
}

/// Reads the documents in why/ and the references and links they contain.
fn load_documents(repo: &Repo, loaded: &mut Loaded) {
    let root = &repo.root;
    let own = repo.name.as_str();
    let documents = files_below(&root.join("why"), &[".md", ".json"]);
    let mut contents: Vec<(String, PathBuf, String)> = Vec::new();
    for path in &documents {
        let rel = relative(repo, path);
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let mut node = blank_node(&rel, "Document", &title_of(&content, &name), &rel);
        node.text.clone_from(&content);
        node.f_main.clone_from(&content);
        loaded.nodes.insert(node);
        contents.push((rel, path.clone(), content));
    }
    for (rel, path, content) in &contents {
        let mut seen = std::collections::HashSet::new();
        for (qualifier, tid) in find_refs(content) {
            if seen.insert((qualifier.clone(), tid.clone())) {
                add_edge(loaded, own, rel, qualifier, &tid, "MENTIONS", "content");
            }
        }
        if suffix(rel) == ".md" {
            let parent = path.parent().unwrap_or(root);
            for target in link_targets(content) {
                if target.starts_with("http") || target.starts_with('/') {
                    continue;
                }
                let joined = parent
                    .strip_prefix(root)
                    .unwrap_or(Path::new(""))
                    .join(&target);
                if let Some(found) = within(&joined) {
                    if found != *rel && loaded.nodes.contains(&found) {
                        loaded
                            .edges
                            .add((rel.clone(), found, "LINKS_TO".into()), "content");
                    }
                }
            }
        }
    }
}

/// Reads the test files that cite requirements.
fn load_tests(repo: &Repo, loaded: &mut Loaded) {
    for path in walk(repo) {
        let rel = relative(repo, &path);
        if !is_test(&rel, repo) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let mut cited: Vec<(String, BTreeSet<String>)> = Vec::new();
        for (number, line) in content.lines().enumerate() {
            for id in cited_ids(line) {
                let place = format!("line {}", number + 1);
                match cited.iter_mut().find(|(i, _)| *i == id) {
                    Some(entry) => {
                        entry.1.insert(place);
                    }
                    None => cited.push((id, BTreeSet::from([place]))),
                }
            }
        }
        if cited.is_empty() {
            continue; // a test file that cites no requirement is not part of the graph
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        loaded.nodes.insert(blank_node(&rel, "Test", &name, &rel));
        for (id, places) in cited {
            loaded
                .edges
                .set((rel.clone(), id, "VERIFIES".into()), places);
        }
    }
}

/// The repositories whose decisions the decisions of `repo` supersede, without building its graph.
#[must_use]
pub fn superseded_repos(repo: &Repo) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for file in files_below(&repo.root.join("why/decisions"), &[".yaml"]) {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        if !text.contains("supersedes") {
            continue;
        }
        let Some(doc) = yaml::parse(&text).ok().flatten() else {
            continue;
        };
        if let Some(value) = doc.get("supersedes") {
            for text in all_texts(value) {
                out.extend(find_refs(&text).into_iter().filter_map(|(repo, _)| repo));
            }
        }
    }
    out
}

/// Reads why/, the test files and the documentation of one repository.
pub fn load(repo: &Repo) -> Result<Loaded> {
    let mut loaded = Loaded::default();
    load_artifacts(repo, &mut loaded)?;
    load_documents(repo, &mut loaded);
    load_tests(repo, &mut loaded);

    let nodes = &loaded.nodes;
    let mut missing = Vec::new();
    loaded.edges.retain(|(s, t, r)| {
        let found = nodes.contains(t);
        if !found {
            missing.push(format!(
                "warning: {s} -[{r}]-> {t}: target not found, skipped"
            ));
        }
        found
    });
    for m in &missing {
        log(m);
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_found_with_and_without_a_qualifier() {
        let found = find_refs("see shared:DEC-0004, REQ-0001 and (COMP-0002).");
        assert_eq!(
            found,
            vec![
                (Some("shared".into()), "DEC-0004".into()),
                (None, "REQ-0001".into()),
                (None, "COMP-0002".into())
            ]
        );
    }

    #[test]
    fn ids_in_paths_urls_and_longer_numbers_are_no_references() {
        assert_eq!(
            find_refs("see why/decisions/DEC-0008.yaml and DEC-0002"),
            vec![(None, "DEC-0002".into())]
        );
        assert_eq!(
            find_refs("https://example.org/x/DEC-0009.yaml"),
            [] as [(
                std::option::Option<std::string::String>,
                std::string::String
            ); 0]
        );
        assert_eq!(
            find_refs("REQ-00012 and XREQ-0001"),
            [] as [(
                std::option::Option<std::string::String>,
                std::string::String
            ); 0]
        );
    }

    #[test]
    fn a_qualifier_needs_a_lowercase_name_that_starts_cleanly() {
        assert_eq!(
            find_refs("Shared:DEC-0001"),
            vec![(None, "DEC-0001".into())]
        );
        assert_eq!(
            find_refs("my-repo_1:API-0001"),
            vec![(Some("my-repo_1".into()), "API-0001".into())]
        );
        assert_eq!(
            find_refs("REQ-0001:DEC-0002"),
            vec![(None, "REQ-0001".into()), (None, "DEC-0002".into())]
        );
    }

    #[test]
    fn a_whole_text_can_be_one_reference() {
        assert!(is_qref("REQ-0001") && is_qref("why:DEC-0002"));
        assert!(!is_qref("REQ-0001 and more") && !is_qref("text"));
    }

    #[test]
    fn the_marker_cites_requirements_in_any_comment_syntax() {
        assert_eq!(
            cited_ids("// @verifies REQ-0001, REQ-0002"),
            ["REQ-0001", "REQ-0002"]
        );
        assert_eq!(
            cited_ids("-- @verifies REQ-0003 REQ-0004 trailing"),
            ["REQ-0003", "REQ-0004"]
        );
        assert_eq!(
            cited_ids("# REQ-0001 is only mentioned"),
            [] as [std::string::String; 0]
        );
        assert_eq!(
            cited_ids("@verifiesREQ-0001"),
            [] as [std::string::String; 0]
        );
    }

    #[test]
    fn conventions_find_test_directories_and_test_file_names() {
        let repo = Repo::default();
        for name in [
            "src/test/kotlin/AppTest.kt",
            "src/tests/test_x.py",
            "web/app.spec.ts",
            "src/a_test.go",
        ] {
            assert!(is_test(name, &repo), "{name}");
        }
        for name in ["src/main.py", "docs/guide.md", "src/contest.ts"] {
            assert!(!is_test(name, &repo), "{name}");
        }
    }

    #[test]
    fn only_listed_markdown_counts_as_documentation() {
        let repo = Repo {
            docs: vec!["*.md".into(), "docs/**".into()],
            ..Repo::default()
        };
        assert!(is_text("README.md", &repo) && is_text("docs/guide.md", &repo));
        assert!(!is_text("AGENTS.md", &repo) && !is_text("notes/x.md", &repo));
        assert!(!is_text("README.md", &Repo::default()));
    }
}
