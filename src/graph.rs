//! The in-memory graph of each repository plus an SQLite FTS5 index (also in memory) for search.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::Result;
use rusqlite::Connection;

use crate::ingest::{Loaded, Node};
use crate::json::{Json, round};

pub const HUB_DEGREE: usize = 25; // default; a repository can set its own hub_degree
pub const START_HUB_DEGREE: usize = 12; // with several start ids, such a start lists no requirements, only a count

pub(crate) struct RelationCount {
    pub count: usize,
    pub limit: usize,
}

impl RelationCount {
    pub fn is_hub(&self) -> bool {
        self.count > self.limit
    }
}

fn rel_weight(rel: &str) -> f64 {
    match rel {
        "DECIDED_BY" | "SUPERSEDES" => 1.0,
        "SPECIFIES" => 0.9,
        "REALIZES" => 0.8,
        "VERIFIES" => 0.7,
        "DEPENDS_ON" | "DELEGATES_TO" => 0.6,
        "LINKS_TO" => 0.4,
        _ => 0.5, // CONTAINS, DOCUMENTED_BY, MENTIONS
    }
}

#[derive(Debug, Clone)]
pub struct Adj {
    pub other: String,
    pub rel: String,
    pub outgoing: bool,
}

#[derive(Debug, Clone)]
pub struct XOut {
    pub repo: String,
    pub tid: String,
    pub rel: String,
}

pub struct State {
    pub nodes: crate::ingest::Nodes,
    /// path -> (title, text), only for `find_text` and search.
    pub texts: Vec<(String, String, String)>,
    text_index: HashMap<String, usize>,
    pub adj: HashMap<String, Vec<Adj>>,
    pub xout: HashMap<String, Vec<XOut>>,
    pub code: Option<Vec<String>>,
    /// Beyond this many relations an artifact is a hub.
    pub hub_degree: usize,
    db: Connection,
}

fn fts(columns: &str) -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(&format!(
        "CREATE VIRTUAL TABLE fts USING fts5({columns}, tokenize='porter unicode61')"
    ))?;
    Ok(db)
}

impl State {
    pub fn build(loaded: Loaded, texts: Vec<(String, String, String)>) -> Result<State> {
        let Loaded {
            nodes,
            edges,
            xedges,
        } = loaded;
        let mut adj: HashMap<String, Vec<Adj>> =
            nodes.iter().map(|n| (n.id.clone(), Vec::new())).collect();
        for ((a, b, rel), _) in &edges.items {
            if !(adj.contains_key(a) && adj.contains_key(b)) {
                continue;
            }
            if let Some(list) = adj.get_mut(a) {
                list.push(Adj {
                    other: b.clone(),
                    rel: rel.clone(),
                    outgoing: true,
                });
            }
            if let Some(list) = adj.get_mut(b) {
                list.push(Adj {
                    other: a.clone(),
                    rel: rel.clone(),
                    outgoing: false,
                });
            }
        }
        let mut xout: HashMap<String, Vec<XOut>> = HashMap::new();
        for ((src, repo, tid, rel), _) in &xedges.items {
            xout.entry(src.clone()).or_default().push(XOut {
                repo: repo.clone(),
                tid: tid.clone(),
                rel: rel.clone(),
            });
        }
        let db = fts("id, name, f_main, f_why, f_rest")?;
        {
            let mut insert = db.prepare("INSERT INTO fts VALUES (?1, ?2, ?3, ?4, ?5)")?;
            for n in nodes.iter() {
                insert.execute([&n.id, &n.name, &n.f_main, &n.f_why, &n.f_rest])?;
            }
            for (path, title, body) in &texts {
                insert.execute([path, title, body, "", ""])?;
            }
        }
        let text_index = texts
            .iter()
            .enumerate()
            .map(|(i, t)| (t.0.clone(), i))
            .collect();
        Ok(State {
            nodes,
            texts,
            text_index,
            adj,
            xout,
            code: None,
            hub_degree: HUB_DEGREE,
            db,
        })
    }

    /// The hub degree the repository declares; without one the default stays.
    #[must_use]
    pub fn with_hub_degree(mut self, declared: Option<usize>) -> State {
        self.hub_degree = declared.unwrap_or(HUB_DEGREE);
        self
    }

    fn text(&self, path: &str) -> Option<&(String, String, String)> {
        self.text_index.get(path).map(|&i| &self.texts[i])
    }
}

type XIn = Vec<(String, String, String)>; // (source repo, source id, rel)

pub struct Graph {
    pub states: BTreeMap<String, State>,
    xin: HashMap<(String, String), XIn>,
    all_db: Connection,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub area: String,
    pub path: String,
}

impl Summary {
    #[must_use]
    pub fn of(n: &Node) -> Summary {
        Summary {
            id: n.id.clone(),
            kind: n.kind.clone(),
            name: n.name.clone(),
            area: n.area.clone(),
            path: n.path.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub s: Summary,
    pub score: f64,
    /// Why the artifact no longer binds, if it does not.
    pub mark: Option<&'static str>,
    key: Vec<String>,
}

/// An edge incident to a frontier artifact.
#[derive(Debug, Clone)]
pub struct Row {
    pub from: String,
    pub rel: String,
    pub outgoing: bool,
    pub s: Summary,
}

#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub distance: usize,
    pub via: String,
    pub rel: String,
    pub outgoing: bool,
    pub s: Summary,
    pub score: f64,
    pub vias: Vec<(String, String, bool)>,
}

#[derive(Debug, Default)]
pub struct SeenMap {
    pub items: Vec<(String, Seen)>,
    index: HashMap<String, usize>,
}

impl SeenMap {
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Seen> {
        self.index.get(id).map(|&i| &self.items[i].1)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Seen> {
        self.index.get(id).copied().map(|i| &mut self.items[i].1)
    }

    fn insert(&mut self, id: String, seen: Seen) {
        self.index.insert(id.clone(), self.items.len());
        self.items.push((id, seen));
    }

    fn contains(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }
}

pub struct FoundText {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub mark: Option<&'static str>,
    pub snippets: Vec<String>,
}

pub struct Component {
    pub id: String,
    pub name: String,
    pub files: Vec<String>,
    pub reqs: Vec<String>,
    /// For a hub: the requirements that name one of the files or are cited by one of the test files asked for.
    pub relevant: Option<Vec<String>>,
}

pub struct Related {
    pub s: Summary,
    pub score: f64,
    pub shares: Vec<String>,
}

pub struct Ownership {
    pub comps: Vec<Component>,
    pub unowned: Vec<String>,
    /// For an unowned path: the components that own other files in the same folder.
    pub folder_owners: BTreeMap<String, Vec<String>>,
    pub tests: Vec<(String, Vec<String>)>,
    pub artifacts: Vec<(String, Summary)>,
}

/// Further checkouts of a repository are served as `alias@folder`.
fn is_other_checkout(name: &str) -> bool {
    name.contains('@')
}

impl Graph {
    pub fn new(states: BTreeMap<String, State>) -> Result<Graph> {
        let mut xin: HashMap<(String, String), XIn> = HashMap::new();
        for (repo, st) in states.iter().filter(|(repo, _)| !is_other_checkout(repo)) {
            let mut sources: Vec<&String> = st.xout.keys().collect();
            sources.sort();
            for src in sources {
                for x in &st.xout[src] {
                    if states
                        .get(&x.repo)
                        .is_some_and(|t| t.nodes.contains(&x.tid))
                    {
                        xin.entry((x.repo.clone(), x.tid.clone()))
                            .or_default()
                            .push((repo.clone(), src.clone(), x.rel.clone()));
                    }
                }
            }
        }
        let db = fts("repo UNINDEXED, id, name, f_main, f_why, f_rest")?;
        {
            let mut insert = db.prepare("INSERT INTO fts VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for (repo, st) in states.iter().filter(|(repo, _)| !is_other_checkout(repo)) {
                for n in st.nodes.iter() {
                    insert.execute([repo, &n.id, &n.name, &n.f_main, &n.f_why, &n.f_rest])?;
                }
                for (path, title, body) in &st.texts {
                    insert.execute([repo, path, title, body, "", ""])?;
                }
            }
        }
        Ok(Graph {
            states,
            xin,
            all_db: db,
        })
    }

    pub fn empty() -> Result<Graph> {
        Graph::new(BTreeMap::new())
    }

    /// The repositories to list and search across; further checkouts of a repository stay out.
    pub fn repos(&self) -> Vec<String> {
        self.states
            .keys()
            .filter(|name| !is_other_checkout(name))
            .cloned()
            .collect()
    }

    /// Why an artifact is historical: a requirement that says it is obsolete, or a decision that another one
    /// supersedes, also from another repository.
    fn mark(&self, repo: &str, id: &str) -> Option<&'static str> {
        let st = self.states.get(repo)?;
        let node = st.nodes.get(id)?;
        match node.kind.as_str() {
            "Requirement" => {
                let obsolete = node.doc.as_ref().and_then(|d| d.get("obsolete"));
                matches!(obsolete, Some(Json::Bool(true))).then_some("obsolete")
            }
            "Decision" => {
                let local = st
                    .adj
                    .get(id)
                    .is_some_and(|a| a.iter().any(|x| x.rel == "SUPERSEDES" && !x.outgoing));
                let foreign = self
                    .xin
                    .get(&(repo.to_string(), id.to_string()))
                    .is_some_and(|x| x.iter().any(|(_, _, rel)| rel == "SUPERSEDES"));
                (local || foreign).then_some("superseded")
            }
            _ => None,
        }
    }

    pub fn view<'a>(&'a self, repo: &'a str) -> Option<View<'a>> {
        self.states.get(repo).map(|st| View { g: self, st, repo })
    }

    /// Search every repository through one shared index (comparable scores); ids are qualified repo:ID.
    pub fn search_all(&self, query: &str, kind: &str, limit: usize) -> (Vec<Hit>, bool) {
        let terms = terms(query);
        if terms.is_empty() {
            return (Vec::new(), false);
        }
        let make = |key: &[String], raw: f64| {
            let st = self.states.get(&key[0])?;
            let mut found = hit(st, &key[1], raw, &format!("{}:", key[0]));
            found.mark = self.mark(&key[0], &key[1]);
            Some(found)
        };
        rank(
            &self.all_db,
            "repo, id",
            "0.0, 4.0, 4.0, 2.0, 1.0, 0.5",
            &terms,
            &make,
            kind,
            limit,
        )
    }
}

fn terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|t| t.replace('"', ""))
        .filter(|t| !t.is_empty())
        .collect()
}

/// Historical artifacts come after all active ones. All terms must match. If nothing does, hits that contain several of the terms (two, or a third of a long
/// query) are returned and marked partial.
fn rank(
    db: &Connection,
    keys: &str,
    weights: &str,
    terms: &[String],
    make: &dyn Fn(&[String], f64) -> Option<Hit>,
    kind: &str,
    limit: usize,
) -> (Vec<Hit>, bool) {
    let columns = keys.split(',').count();
    let run = |joiner: &str| -> rusqlite::Result<Vec<Hit>> {
        let matching = terms
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(joiner);
        let mut stmt = db.prepare(&format!(
            "SELECT {keys}, -bm25(fts, {weights}) FROM fts WHERE fts MATCH ?1"
        ))?;
        let rows = stmt.query_map([matching], |row| {
            let key = (0..columns)
                .map(|i| row.get::<_, String>(i))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((key, row.get::<_, f64>(columns)?))
        })?;
        let mut hits: Vec<Hit> = Vec::new();
        let in_name = names_matching_all(db, keys, terms)?;
        for row in rows {
            let (key, raw) = row?;
            if let Some(mut h) = make(&key, raw) {
                if kind.is_empty() || h.s.kind == kind {
                    h.key = key;
                    hits.push(h);
                }
            }
        }
        hits.sort_by(|a, b| {
            a.mark
                .is_some()
                .cmp(&b.mark.is_some())
                .then_with(|| in_name.contains(&b.key).cmp(&in_name.contains(&a.key)))
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| a.s.id.cmp(&b.s.id))
        });
        let mut seen = BTreeSet::new();
        hits.retain(|h| seen.insert(h.s.id.clone())); // a contract and its documents can match together
        Ok(hits)
    };
    let attempt = || -> rusqlite::Result<(Vec<Hit>, bool)> {
        let full = run(" AND ")?;
        if !full.is_empty() || terms.len() < 2 {
            return Ok((full.into_iter().take(limit).collect(), false));
        }
        let mut counts: HashMap<Vec<String>, usize> = HashMap::new();
        for t in terms {
            let mut stmt = db.prepare(&format!("SELECT {keys} FROM fts WHERE fts MATCH ?1"))?;
            let rows = stmt.query_map([format!("\"{t}\"")], |row| {
                (0..columns)
                    .map(|i| row.get::<_, String>(i))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })?;
            for row in rows {
                *counts.entry(row?).or_default() += 1;
            }
        }
        let need = if terms.len() == 2 {
            1
        } else {
            2.max(terms.len() / 3 + 1)
        };
        let part: Vec<Hit> = run(" OR ")?
            .into_iter()
            .filter(|h| counts.get(&h.key).copied().unwrap_or(0) >= need)
            .collect();
        let partial = !part.is_empty();
        Ok((part.into_iter().take(limit).collect(), partial))
    };
    attempt().unwrap_or_default()
}

/// Keys whose name contains every term; they rank above incidental matches in other fields.
fn names_matching_all(
    db: &Connection,
    keys: &str,
    terms: &[String],
) -> rusqlite::Result<HashSet<Vec<String>>> {
    let columns = keys.split(',').count();
    let all = terms
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut stmt = db.prepare(&format!("SELECT {keys} FROM fts WHERE fts MATCH ?1"))?;
    let rows = stmt.query_map([format!("name : ({all})")], |row| {
        (0..columns)
            .map(|i| row.get::<_, String>(i))
            .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    rows.collect()
}

/// A search hit for a graph node, a text-only document (type Doc) or - for a contract's own document or
/// schema - the contract itself, which is what the reader is after.
fn hit(st: &State, id: &str, raw: f64, qualify: &str) -> Hit {
    let make = |s: Summary, score: f64| Hit {
        s,
        score: round(score, 2),
        mark: None,
        key: Vec::new(),
    };
    let Some(node) = st.nodes.get(id) else {
        let title = st.text(id).map(|t| t.1.clone()).unwrap_or_default();
        let s = Summary {
            id: format!("{qualify}{id}"),
            kind: "Doc".into(),
            name: title,
            area: String::new(),
            path: id.to_string(),
        };
        return make(s, raw * 0.4);
    };
    if node.kind == "Document" {
        let owner = st
            .adj
            .get(id)
            .and_then(|a| a.iter().find(|x| x.rel == "DOCUMENTED_BY" && !x.outgoing))
            .map(|x| x.other.clone());
        if let Some((owner, c)) = owner.and_then(|o| st.nodes.get(&o).map(|c| (o, c))) {
            let mut s = Summary::of(c);
            s.id = format!("{qualify}{owner}");
            s.name = format!(
                "{} (match in {})",
                c.name,
                id.rsplit('/').next().unwrap_or(id)
            );
            return make(s, raw);
        }
        let mut s = Summary::of(node);
        s.id = format!("{qualify}{id}");
        return make(s, raw * 0.5);
    }
    let mut s = Summary::of(node);
    s.id = format!("{qualify}{id}");
    make(s, raw)
}

fn specificity(degree: usize) -> f64 {
    1.0 / (2.0 + f64::from(u32::try_from(degree).unwrap_or(u32::MAX))).log2()
}

/// A repository's graph for the queries of one request.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub g: &'a Graph,
    pub st: &'a State,
    pub repo: &'a str,
}

impl View<'_> {
    pub fn degree(&self, id: &str) -> usize {
        self.st.adj.get(id).map_or(0, Vec::len)
    }

    pub(crate) fn relation_count(&self, id: &str) -> RelationCount {
        RelationCount {
            count: self.degree(id),
            limit: self.st.hub_degree,
        }
    }

    /// Search with word stems; name and description hits weigh more than rationale or other fields and
    /// documents rank below artifacts. Returns (hits, partial).
    #[must_use]
    pub fn search_ex(&self, query: &str, kind: &str, limit: usize) -> (Vec<Hit>, bool) {
        let terms = terms(query);
        if terms.is_empty() {
            return (Vec::new(), false);
        }
        let make = |key: &[String], raw: f64| {
            let mut found = hit(self.st, &key[0], raw, "");
            found.mark = self.mark(&key[0]);
            Some(found)
        };
        rank(
            &self.st.db,
            "id",
            "4.0, 4.0, 2.0, 1.0, 0.5",
            &terms,
            &make,
            kind,
            limit,
        )
    }

    #[must_use]
    pub fn search(&self, query: &str, kind: &str, limit: usize) -> Vec<Hit> {
        self.search_ex(query, kind, limit).0
    }

    /// Other repositories that hold an artifact with this id.
    #[must_use]
    pub fn find_id(&self, id: &str) -> Vec<String> {
        self.g
            .states
            .iter()
            .filter(|(r, st)| r.as_str() != self.repo && st.nodes.contains(id))
            .map(|(r, _)| r.clone())
            .collect()
    }

    /// Case-insensitive literal substring search over the complete text of every artifact and document,
    /// plus the listed documentation (type Doc, text only). Returns (total, hits).
    #[must_use]
    pub fn find_text(&self, text: &str, limit: usize, context: usize) -> (usize, Vec<FoundText>) {
        let needle: Vec<char> = text.to_lowercase().chars().collect();
        let mut items: Vec<(String, String, String, &str)> = self
            .st
            .nodes
            .iter()
            .map(|n| {
                (
                    n.kind.clone(),
                    n.id.clone(),
                    n.name.clone(),
                    n.text.as_str(),
                )
            })
            .collect();
        items.extend(
            self.st
                .texts
                .iter()
                .map(|(p, t, b)| ("Doc".to_string(), p.clone(), t.clone(), b.as_str())),
        );
        let mut found: Vec<_> = items
            .into_iter()
            .filter(|i| {
                contains(&i.3.to_lowercase().chars().collect::<Vec<_>>(), &needle, 0).is_some()
            })
            .collect();
        found.sort_by_cached_key(|i| (self.mark(&i.1).is_some(), i.0.clone(), i.1.clone()));
        let total = found.len();
        let width = text.chars().count();
        let hits = found
            .into_iter()
            .take(limit)
            .map(|(kind, id, name, body)| {
                let low: Vec<char> = body.to_lowercase().chars().collect();
                let original: Vec<char> = body.chars().collect();
                let (mut snippets, mut pos) = (Vec::new(), 0);
                while snippets.len() < 3 {
                    let Some(i) = contains(&low, &needle, pos) else {
                        break;
                    };
                    let a = i.saturating_sub(context);
                    let to = (i + width + context).min(original.len());
                    let slice: String = original[a.min(original.len())..to].iter().collect();
                    snippets.push(format!(
                        "{}{}\u{2026}",
                        if a > 0 { "\u{2026}" } else { "" },
                        slice.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                    pos = i + width + context;
                }
                FoundText {
                    mark: self.mark(&id),
                    id,
                    kind,
                    name,
                    snippets,
                }
            })
            .collect();
        (total, hits)
    }

    /// Why an artifact is historical; a qualified id is looked up in its repository.
    #[must_use]
    pub fn mark(&self, id: &str) -> Option<&'static str> {
        match id.split_once(':') {
            Some((repo, bare)) if self.g.states.contains_key(repo) => self.g.mark(repo, bare),
            _ => self.g.mark(self.repo, id),
        }
    }

    /// The artifact as a record: its fields, and the document (YAML artifacts) or the content (Markdown, JSON).
    pub fn node(&self, id: &str) -> Option<Json> {
        let n = self.st.nodes.get(id)?;
        let mut out = Json::obj();
        out.set("id", Json::str(&n.id));
        out.set("type", Json::str(&n.kind));
        out.set("name", Json::str(&n.name));
        out.set("area", Json::str(&n.area));
        out.set("path", Json::str(&n.path));
        if let Some(files) = &n.files {
            out.set("files", Json::Arr(files.iter().map(Json::str).collect()));
        }
        if let Some(p) = &n.document_path {
            out.set("document_path", Json::str(p));
        }
        if let Some(p) = &n.schema_path {
            out.set("schema_path", Json::str(p));
        }
        match &n.doc {
            Some(doc) => out.set("document", doc.clone()),
            None => out.set("content", Json::str(&n.text)),
        }
        Some(out)
    }

    #[must_use]
    pub fn content(&self, id: &str) -> Option<&str> {
        self.st.nodes.get(id).map(|n| n.text.as_str())
    }

    pub fn summary(&self, id: &str) -> Option<Summary> {
        self.st.nodes.get(id).map(Summary::of)
    }

    /// Edges incident to the frontier ids. References into other repositories show up as qualified ids
    /// (repo:ID); they are not expanded further, query that repository for its own neighbors.
    #[must_use]
    pub fn hop(&self, frontier: &[String]) -> Vec<Row> {
        let mut rows = Vec::new();
        for a in frontier {
            for x in self.st.adj.get(a).into_iter().flatten() {
                if let Some(n) = self.st.nodes.get(&x.other) {
                    rows.push(Row {
                        from: a.clone(),
                        rel: x.rel.clone(),
                        outgoing: x.outgoing,
                        s: Summary::of(n),
                    });
                }
            }
            for x in self.st.xout.get(a).into_iter().flatten() {
                if let Some(n) = self.g.states.get(&x.repo).and_then(|t| t.nodes.get(&x.tid)) {
                    let mut s = Summary::of(n);
                    s.id = format!("{}:{}", x.repo, x.tid);
                    rows.push(Row {
                        from: a.clone(),
                        rel: x.rel.clone(),
                        outgoing: true,
                        s,
                    });
                }
            }
            for (src_repo, src_id, rel) in self
                .g
                .xin
                .get(&(self.repo.to_string(), a.clone()))
                .into_iter()
                .flatten()
            {
                if let Some(n) = self
                    .g
                    .states
                    .get(src_repo)
                    .and_then(|t| t.nodes.get(src_id))
                {
                    let mut s = Summary::of(n);
                    s.id = format!("{src_repo}:{src_id}");
                    rows.push(Row {
                        from: a.clone(),
                        rel: rel.clone(),
                        outgoing: false,
                        s,
                    });
                }
            }
        }
        rows.sort_by(|a, b| a.s.id.cmp(&b.s.id));
        rows
    }

    /// References from an artifact into repositories or artifacts that are not served.
    #[must_use]
    pub fn unresolved(&self, id: &str) -> Vec<String> {
        self.st
            .xout
            .get(id)
            .into_iter()
            .flatten()
            .filter(|x| {
                !self
                    .g
                    .states
                    .get(&x.repo)
                    .is_some_and(|t| t.nodes.contains(&x.tid))
            })
            .map(|x| format!("{}:{}", x.repo, x.tid))
            .collect()
    }

    fn xin_count(&self, id: &str) -> usize {
        self.g
            .xin
            .get(&(self.repo.to_string(), id.to_string()))
            .map_or(0, Vec::len)
    }

    /// Shortest distance (and one parent edge) for every artifact within `depth` of ids.
    ///
    /// With `expand_hubs=false`, artifacts with more than `hub_degree` relations are returned but not expanded
    /// further, and when several start ids are given a hub among them only contributes its non-requirement
    /// neighbors (a note with the count goes to the second value).
    #[must_use]
    pub fn bfs(&self, ids: &[String], depth: usize, expand_hubs: bool) -> (SeenMap, Vec<String>) {
        let mut seen = SeenMap::default();
        for id in ids {
            if !seen.contains(id) {
                seen.insert(id.clone(), Seen::default());
            }
        }
        let mut frontier: BTreeSet<String> = ids.iter().cloned().collect();
        let mut skipped: Vec<String> = Vec::new();
        let start_hub_degree = START_HUB_DEGREE.min(self.st.hub_degree);
        let (mut start_hubs, mut cross_hubs) = (BTreeSet::new(), BTreeSet::new());
        let (mut counts, mut cross_counts): (BTreeMap<String, usize>, BTreeMap<String, usize>) =
            (BTreeMap::new(), BTreeMap::new());
        if !expand_hubs && ids.len() > 1 {
            start_hubs = ids
                .iter()
                .filter(|i| self.degree(i) > start_hub_degree)
                .cloned()
                .collect();
            cross_hubs = ids
                .iter()
                .filter(|i| self.xin_count(i) > start_hub_degree)
                .cloned()
                .collect();
        }
        for d in 1..=depth {
            if !expand_hubs && d > 1 {
                let hubs: BTreeSet<String> = frontier
                    .iter()
                    .filter(|i| self.relation_count(i).is_hub())
                    .cloned()
                    .collect();
                skipped.extend(hubs.iter().cloned());
                frontier.retain(|i| !hubs.contains(i));
            }
            let mut next = BTreeSet::new();
            let current: Vec<String> = frontier.iter().cloned().collect();
            for r in self.hop(&current) {
                if d == 1 && start_hubs.contains(&r.from) && r.s.kind == "Requirement" {
                    *counts.entry(r.from.clone()).or_default() += 1;
                    continue;
                }
                if d == 1 && cross_hubs.contains(&r.from) && r.s.id.contains(':') && !r.outgoing {
                    *cross_counts.entry(r.from.clone()).or_default() += 1;
                    continue;
                }
                let score = rel_weight(&r.rel)
                    * specificity(self.degree(&r.from))
                    * specificity(self.degree(&r.s.id))
                    * 0.5f64.powi(i32::try_from(d).unwrap_or(i32::MAX) - 1);
                let via = (r.from.clone(), r.rel.clone(), r.outgoing);
                if !seen.contains(&r.s.id) {
                    next.insert(r.s.id.clone());
                    seen.insert(
                        r.s.id.clone(),
                        Seen {
                            distance: d,
                            via: r.from.clone(),
                            rel: r.rel.clone(),
                            outgoing: r.outgoing,
                            s: r.s.clone(),
                            score,
                            vias: vec![via],
                        },
                    );
                } else if let Some(known) = seen.get_mut(&r.s.id).filter(|k| k.distance == d) {
                    if !known.vias.contains(&via) {
                        known.vias.push(via);
                    }
                    if rel_weight(&r.rel) > rel_weight(&known.rel) {
                        known.via.clone_from(&r.from);
                        known.rel.clone_from(&r.rel);
                        known.outgoing = r.outgoing;
                    }
                    known.score += score;
                }
            }
            frontier = next;
        }
        skipped.extend(
            counts
                .iter()
                .map(|(h, n)| format!("{h}: {n} requirements not listed (types=[\"Requirement\"] or expand_hubs=true lists them)")),
        );
        skipped.extend(cross_counts.iter().map(|(h, n)| {
            format!("{h}: {n} references from other repositories not listed, query it alone")
        }));
        (seen, skipped)
    }

    /// Components owning each path (with their requirements), requirements cited by test files among the
    /// paths, and the paths nobody owns.
    #[must_use]
    pub fn for_files(&self, paths: &[String]) -> Ownership {
        let mut sorted: Vec<&String> = paths.iter().collect();
        sorted.sort();
        let tests: Vec<(String, Vec<String>)> = sorted
            .iter()
            .filter(|p| self.st.nodes.get(p).is_some_and(|n| n.kind == "Test"))
            .map(|p| {
                (
                    (*p).clone(),
                    self.st.adj[p.as_str()]
                        .iter()
                        .filter(|a| a.rel == "VERIFIES" && a.outgoing)
                        .map(|a| a.other.clone())
                        .collect(),
                )
            })
            .collect();
        let mut components: Vec<&Node> = self
            .st
            .nodes
            .iter()
            .filter(|n| n.kind == "Component")
            .collect();
        components.sort_by(|a, b| a.id.cmp(&b.id));
        let mut comps = Vec::new();
        for n in components {
            let mine: Vec<String> = n
                .files
                .iter()
                .flatten()
                .filter(|f| paths.contains(f))
                .cloned()
                .collect();
            if !mine.is_empty() {
                let reqs: Vec<String> = self.st.adj[&n.id]
                    .iter()
                    .filter(|a| a.rel == "REALIZES" && a.outgoing)
                    .map(|a| a.other.clone())
                    .collect();
                let relevant = self
                    .relation_count(&n.id)
                    .is_hub()
                    .then(|| self.relevant_requirements(&reqs, &mine, &tests));
                comps.push(Component {
                    id: n.id.clone(),
                    name: n.name.clone(),
                    files: mine,
                    reqs,
                    relevant,
                });
            }
        }
        let mut artifacts = Vec::new();
        for p in paths {
            for n in self.st.nodes.iter() {
                if n.kind != "Test" && (*p == n.path || *p == n.id) && p.starts_with("why/") {
                    artifacts.push((p.clone(), Summary::of(n)));
                }
            }
        }
        let owned: BTreeSet<&String> = comps
            .iter()
            .flat_map(|c| &c.files)
            .chain(tests.iter().map(|t| &t.0))
            .chain(artifacts.iter().map(|a| &a.0))
            .collect();
        let unowned: Vec<String> = paths
            .iter()
            .filter(|p| !owned.contains(p))
            .cloned()
            .collect();
        let folder_owners = self.folder_owners(&unowned);
        Ownership {
            comps,
            unowned,
            folder_owners,
            tests,
            artifacts,
        }
    }

    /// Of the requirements of a hub, those that name one of the files (by path or file name) or that a test
    /// file asked for cites.
    fn relevant_requirements(
        &self,
        reqs: &[String],
        files: &[String],
        tests: &[(String, Vec<String>)],
    ) -> Vec<String> {
        let names: Vec<&str> = files
            .iter()
            .flat_map(|f| [f.as_str(), f.rsplit('/').next().unwrap_or(f)])
            .collect();
        let mut out: Vec<String> = reqs
            .iter()
            .filter(|id| {
                tests.iter().any(|(_, cited)| cited.contains(id))
                    || self
                        .st
                        .nodes
                        .get(id)
                        .is_some_and(|n| names.iter().any(|name| n.text.contains(name)))
            })
            .cloned()
            .collect();
        out.sort();
        out
    }

    fn folder_owners(&self, unowned: &[String]) -> BTreeMap<String, Vec<String>> {
        let folder = |path: &str| path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string();
        let mut out = BTreeMap::new();
        for path in unowned {
            let dir = folder(path);
            let owners: BTreeSet<&str> = self
                .st
                .nodes
                .iter()
                .filter(|n| n.kind == "Component")
                .filter(|n| n.files.iter().flatten().any(|f| folder(f) == dir))
                .map(|n| n.id.as_str())
                .collect();
            if !owners.is_empty() {
                out.insert(path.clone(), owners.into_iter().map(String::from).collect());
            }
        }
        out
    }

    /// Artifact types with their counts, in the order the types first occur.
    #[must_use]
    pub fn counts(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for n in self.st.nodes.iter() {
            match out.iter_mut().find(|(k, _)| *k == n.kind) {
                Some(entry) => entry.1 += 1,
                None => out.push((n.kind.clone(), 1)),
            }
        }
        out
    }

    pub fn by_type(&self, kind: &str) -> Vec<Summary> {
        let mut out: Vec<Summary> = self
            .st
            .nodes
            .iter()
            .filter(|n| n.kind == kind)
            .map(Summary::of)
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Requirements most similar to a requirement: overlap in components, decisions, contracts, tests and area,
    /// each shared item weighted by how specific it is. `None` when the id is no requirement.
    #[must_use]
    pub fn related(&self, id: &str, limit: usize) -> Option<Vec<Related>> {
        let base = self.st.nodes.get(id).filter(|n| n.kind == "Requirement")?;
        let facets = |rid: &str| -> BTreeMap<&'static str, BTreeSet<String>> {
            let mut f: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
            for a in self.st.adj.get(rid).into_iter().flatten() {
                let kind = match a.rel.as_str() {
                    "REALIZES" => "component",
                    "DECIDED_BY" => "decision",
                    "SPECIFIES" => "contract",
                    "VERIFIES" => "test",
                    _ => continue,
                };
                f.entry(kind).or_default().insert(a.other.clone());
            }
            f
        };
        let weight = |kind: &str| match kind {
            "contract" => 0.8,
            _ => 1.0,
        };
        let area_size = self
            .st
            .nodes
            .iter()
            .filter(|n| n.kind == "Requirement" && n.area == base.area)
            .count();
        let mine = facets(id);
        let mut rows = Vec::new();
        for n in self
            .st
            .nodes
            .iter()
            .filter(|n| n.kind == "Requirement" && n.id != id)
        {
            let theirs = facets(&n.id);
            let (mut score, mut why) = (0.0, Vec::new());
            let mut structural = false;
            for (kind, items) in &mine {
                if let Some(other) = theirs.get(kind) {
                    for shared in items.intersection(other) {
                        structural |= *kind != "test";
                        score += weight(kind) * specificity(self.degree(shared));
                        why.push(shared.clone());
                    }
                }
            }
            if !base.area.is_empty() && n.area == base.area {
                score += 0.3 * specificity(area_size);
                why.push(format!("area {}", n.area));
            }
            if score != 0.0 {
                rows.push((
                    structural,
                    Related {
                        s: Summary::of(n),
                        score: round(score, 2),
                        shares: why,
                    },
                ));
            }
        }
        rows.sort_by(|(sa, a), (sb, b)| {
            sb.cmp(sa)
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| a.s.id.cmp(&b.s.id))
        });
        rows.truncate(limit);
        Some(rows.into_iter().map(|(_, r)| r).collect())
    }

    /// Files of the components that realize a requirement.
    #[must_use]
    pub fn code_files(&self, requirement: &str) -> Vec<Component> {
        self.st
            .adj
            .get(requirement)
            .into_iter()
            .flatten()
            .filter(|a| a.rel == "REALIZES" && !a.outgoing)
            .filter_map(|a| self.st.nodes.get(&a.other))
            .map(|n| Component {
                id: n.id.clone(),
                name: n.name.clone(),
                files: n.files.clone().unwrap_or_default(),
                reqs: Vec::new(),
                relevant: None,
            })
            .collect()
    }
}

fn contains(haystack: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return (from <= haystack.len()).then_some(from);
    }
    (from..haystack.len().saturating_sub(needle.len() - 1))
        .find(|&i| haystack[i..i + needle.len()] == *needle)
}
