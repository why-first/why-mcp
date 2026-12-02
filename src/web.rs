//! A small read-only web UI for browsing the Why graph of the served repositories on the local machine.

use std::fmt::Write as _;
use std::fs;

use anyhow::Result;
use tiny_http::{Header, Method, Request, Response, Server as Http, StatusCode};

use crate::graph::{Graph, Summary, View};
use crate::ingest::{is_qref, log, scan_refs};
use crate::json::Json;
use crate::telemetry::data_dir;
use crate::tools::Server;

const CSS: &str = include_str!("resources/web.css");

fn type_info(kind: &str) -> (&str, &str) {
    match kind {
        "Requirement" => (
            "Requirements",
            "Binding, verifiable conditions the product must satisfy.",
        ),
        "Decision" => (
            "Decisions",
            "Architectural choices and the rationale behind them.",
        ),
        "Component" => (
            "Components",
            "Assign every compiled file to one responsibility with explicit boundaries.",
        ),
        "ApiContract" => (
            "API contracts",
            "Interfaces with their compatibility boundary; each groups several contracts.",
        ),
        "Contract" => (
            "Contracts",
            "Single contracts inside an API contract: a document, an optional schema and the requirements they specify.",
        ),
        "Test" => (
            "Tests",
            "Test files that cite requirements; each links to the requirements they verify.",
        ),
        "Document" => (
            "Documents",
            "Markdown and schema files inside why/, mostly the documents of contracts.",
        ),
        "UseCase" => (
            "Use cases",
            "An actor's goal and interaction with the product.",
        ),
        other => (other, ""),
    }
}

fn relation_label(rel: &str, outgoing: bool) -> String {
    let (out, incoming) = match rel {
        "DECIDED_BY" => ("decided by", "decides"),
        "REALIZES" => ("realizes", "realized by"),
        "DEPENDS_ON" => ("depends on", "required by"),
        "DELEGATES_TO" => ("delegates to", "receives delegation from"),
        "SPECIFIES" => ("specifies", "specified by"),
        "CONTAINS" => ("contains", "part of"),
        "SUPERSEDES" => ("supersedes", "superseded by"),
        "VERIFIES" => ("verifies", "verified by"),
        "DOCUMENTED_BY" => ("documented by", "documents"),
        "LINKS_TO" => ("links to", "linked from"),
        "MENTIONS" => ("mentions", "mentioned by"),
        other => (other, other),
    };
    (if outgoing { out } else { incoming }).to_string()
}

#[must_use]
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

/// Percent-encode a path the way a browser expects, keeping `/`.
fn quote(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| {
                bytes
                    .get(i + 1..i + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
            })
            .flatten();
        if let Some(value) = escaped {
            out.push(value);
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Python's `str()` of a scalar, as the page shows values.
fn py_str(value: &Json) -> String {
    match value {
        Json::Null => "None".into(),
        Json::Bool(true) => "True".into(),
        Json::Bool(false) => "False".into(),
        Json::Int(i) => i.to_string(),
        Json::Float(f) => crate::json::float_text(*f),
        Json::Str(s) => s.clone(),
        other => other.compact(),
    }
}

struct Page<'a> {
    graph: &'a Graph,
    repo: Option<&'a str>,
}

impl Page<'_> {
    fn base(&self) -> String {
        format!("/r/{}", self.repo.unwrap_or_default())
    }

    fn linkify(&self, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let (mut out, mut pos) = (String::new(), 0);
        for m in scan_refs(text) {
            out.push_str(&escape(&chars[pos..m.start].iter().collect::<String>()));
            let repo = m
                .qualifier
                .as_deref()
                .filter(|q| self.graph.states.contains_key(*q))
                .or(self.repo)
                .unwrap_or_default();
            let shown: String = chars[m.start..m.end].iter().collect();
            let _ = write!(out, "<a href=\"/r/{repo}/doc/{}\">{shown}</a>", m.id);
            pos = m.end;
        }
        out.push_str(&escape(&chars[pos..].iter().collect::<String>()));
        out
    }

    fn href(&self, id: &str) -> String {
        if let Some((repo, rest)) = id.split_once(':') {
            if is_qref(id) && rest.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                return format!("/r/{repo}/doc/{rest}");
            }
        }
        format!("{}/doc/{}", self.base(), quote(id))
    }

    fn link(&self, n: &Summary) -> String {
        format!(
            "<a href=\"{}\" title=\"{}\">{}</a>",
            self.href(&n.id),
            escape(&n.name),
            escape(&n.id)
        )
    }

    fn chip(&self, n: &Summary, via: Option<&str>) -> String {
        let tip = match via {
            Some(v) => format!("{} {} \u{2014} via {v}", n.id, n.name),
            None => format!("{} {}", n.id, n.name),
        };
        let label = n.id.rsplit('/').next().unwrap_or(&n.id);
        format!(
            "<a class=\"chip\" href=\"{}\" title=\"{}\"><b>{}</b><small>{}</small></a>",
            self.href(&n.id),
            escape(&tip),
            escape(label),
            escape(&n.name)
        )
    }

    fn page(&self, title: &str, body: &str) -> String {
        let nav = match self.repo {
            Some(repo) => format!(
                "<a href=\"{b}/\">{}</a><form action=\"{b}/search\"><input type=\"search\" name=\"q\" placeholder=\"Search \u{2026}\"></form>",
                escape(repo),
                b = self.base()
            ),
            None => String::new(),
        };
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title>\n<style>{CSS}</style></head><body><header><a href=\"/\">Why</a> {nav}</header>\n<main>{body}</main></body></html>",
            escape(title)
        )
    }

    fn is_ids(value: &Json) -> bool {
        value
            .as_list()
            .is_some_and(|l| !l.is_empty() && l.iter().all(|i| i.as_str().is_some_and(is_qref)))
    }

    fn render_value(&self, value: &Json) -> String {
        match value {
            Json::Str(s) => s
                .split("\n\n")
                .map(|p| format!("<p>{}</p>", self.linkify(p)))
                .collect::<Vec<String>>()
                .concat(),
            Json::Arr(items) if Self::is_ids(value) => {
                let links: Vec<String> = items
                    .iter()
                    .map(|i| self.linkify(i.as_str().unwrap_or_default()))
                    .collect();
                format!("<div class=\"links\">{}</div>", links.join(" "))
            }
            Json::Arr(items) if items.iter().all(|i| matches!(i, Json::Str(_))) => {
                format!(
                    "<ul>{}</ul>",
                    items
                        .iter()
                        .map(|i| format!(
                            "<li>{}</li>",
                            self.linkify(i.as_str().unwrap_or_default())
                        ))
                        .collect::<Vec<String>>()
                        .concat()
                )
            }
            Json::Arr(items) => items
                .iter()
                .map(|i| format!("<div class=\"item\">{}</div>", self.render_item(i)))
                .collect::<Vec<String>>()
                .concat(),
            Json::Obj(_) => format!("<div class=\"item\">{}</div>", self.render_item(value)),
            other => format!("<p>{}</p>", escape(&py_str(other))),
        }
    }

    fn render_item(&self, item: &Json) -> String {
        let Json::Obj(pairs) = item else {
            return self.render_value(item);
        };
        let truthy = |v: &Json| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let first = item
            .get("description")
            .and_then(truthy)
            .or_else(|| item.get("name").and_then(truthy))
            .unwrap_or_default();
        let first_value = Json::Str(first.clone());
        let rest: Vec<String> = pairs
            .iter()
            .filter(|(_, v)| *v != first_value)
            .map(|(k, v)| {
                let shown = if matches!(v, Json::Arr(_) | Json::Obj(_)) {
                    self.render_value(v)
                } else {
                    self.linkify(&py_str(v))
                };
                format!(
                    "<div><span class=\"k\">{}:</span> {shown}</div>",
                    heading(k)
                )
            })
            .collect();
        (if first.is_empty() {
            String::new()
        } else {
            format!("<p>{}</p>", self.linkify(&first))
        }) + &rest.concat()
    }
}

fn heading(key: &str) -> String {
    escape(&key.replace('_', " "))
}

fn by_count(counts: &mut [(String, usize)]) {
    counts.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
}

fn repos_page(graph: &Graph, telemetry: bool) -> String {
    let page = Page { graph, repo: None };
    let mut body = String::from("<h1>Why</h1>");
    for name in graph.repos() {
        let Some(view) = graph.view(&name) else {
            continue;
        };
        let mut counts = view.counts();
        by_count(&mut counts);
        let summary: Vec<String> = counts.iter().map(|(t, n)| format!("{n} {t}")).collect();
        let _ = write!(
            body,
            "<p><a href=\"/r/{0}/\">{0}</a> <span class=\"sub\">{1}</span></p>",
            escape(&name),
            escape(&summary.join(", "))
        );
    }
    if telemetry {
        body.push_str("<p><a href=\"/feedback\">Recorded usage and feedback</a></p>");
    }
    page.page("Why", &body)
}

#[derive(Default)]
struct Tally {
    calls: std::collections::BTreeMap<String, usize>,
    sessions: std::collections::BTreeSet<String>,
    ratings: [usize; 3],
}

fn read_lines(dir: &std::path::Path, name: &str) -> Vec<serde_json::Value> {
    fs::read_to_string(dir.join(name))
        .map(|t| {
            t.lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// What the telemetry recorded in a data directory: per repository how often each tool was called, in how many
/// sessions the server was used and how the agents rated it, then the feedback itself. Shown only when the
/// telemetry is on.
pub fn feedback_page(graph: &Graph, dir: &std::path::Path) -> String {
    let (usage, entries) = (
        read_lines(dir, "usage.jsonl"),
        read_lines(dir, "feedback.jsonl"),
    );
    let field = |x: &serde_json::Value, k: &str| {
        x.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let mut tallies: std::collections::BTreeMap<String, Tally> = std::collections::BTreeMap::new();
    for x in &usage {
        let tally = tallies.entry(field(x, "repo")).or_default();
        *tally.calls.entry(field(x, "tool")).or_default() += 1;
        tally.sessions.insert(field(x, "session"));
    }
    for x in &entries {
        let slot = match field(x, "helpful").as_str() {
            "yes" => 0,
            "partly" => 1,
            _ => 2,
        };
        tallies.entry(field(x, "repo")).or_default().ratings[slot] += 1;
    }
    let overview: Vec<String> = tallies
        .iter()
        .map(|(repo, t)| {
            let tools: Vec<String> = t.calls.iter().map(|(tool, n)| format!("{tool} {n}")).collect();
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{} yes, {} partly, {} no</td></tr>",
                escape(if repo.is_empty() { "(none)" } else { repo }),
                t.calls.values().sum::<usize>(),
                t.sessions.len(),
                escape(&tools.join(", ")),
                t.ratings[0],
                t.ratings[1],
                t.ratings[2]
            )
        })
        .collect();
    let table = if overview.is_empty() {
        "<p class=\"sub\">Nothing recorded yet.</p>".to_string()
    } else {
        format!(
            "<table><tr><th>Repository</th><th>Calls</th><th>Sessions</th><th>Tools</th><th>Agent feedback</th></tr>{}</table>",
            overview.concat()
        )
    };
    let rows: Vec<String> = entries
        .iter()
        .rev()
        .map(|x| {
            format!(
                "<h3>{} \u{b7} {} \u{b7} {} \u{b7} {}</h3><p><b>found via MCP:</b> {}</p><p><b>missed:</b> {}</p><p><b>comment:</b> {}</p>",
                escape(&field(x, "ts")),
                escape(&field(x, "repo")),
                escape(&field(x, "issue")),
                escape(&field(x, "helpful")),
                escape(&field(x, "found_via_mcp")),
                escape(&field(x, "missed")),
                escape(&field(x, "comment"))
            )
        })
        .collect();
    let summary = format!(
        "{} calls and {} feedback entries",
        usage.len(),
        entries.len()
    );
    let body = format!(
        "<h1>Usage and feedback</h1><p class='sub'>{}. Stored locally, never sent anywhere.</p>{table}<h2>Feedback</h2>{}",
        escape(&summary),
        rows.concat()
    );
    Page { graph, repo: None }.page("Usage and feedback", &body)
}

fn home(page: &Page, view: &View) -> String {
    let mut counts = view.counts();
    by_count(&mut counts);
    let repo = page.repo.unwrap_or_default();
    let mut parts = vec![format!("<h1>{}</h1>", escape(repo))];
    for (kind, n) in &counts {
        let (title, blurb) = type_info(kind);
        let links: Vec<String> = view.by_type(kind).iter().map(|s| page.link(s)).collect();
        parts.push(format!(
            "<div class=\"group\"><h2>{} <span class=\"sub\">({n})</span></h2><p class=\"blurb\">{}</p><div class=\"links\">{}</div></div>",
            escape(title),
            escape(blurb),
            links.join(" ")
        ));
    }
    parts.push(format!(
        "<form method=\"post\" action=\"{}/reindex\"><button>Reload from files</button></form>",
        page.base()
    ));
    page.page(repo, &parts.concat())
}

fn doc_page(page: &Page, view: &View, id: &str, root: &std::path::Path) -> Option<String> {
    let n = view.node(id)?;
    let text = |k: &str| {
        n.get(k)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let (name, kind, area, path) = (text("name"), text("type"), text("area"), text("path"));
    let mut body = vec![format!(
        "<h1>{}</h1><p class=\"sub\"><span class=\"badge\">{}</span><span class=\"badge\">{}</span>{}<span class=\"badge\">{}</span></p>",
        escape(if name.is_empty() { id } else { &name }),
        escape(&text("id")),
        escape(type_info(&kind).0),
        if area.is_empty() {
            String::new()
        } else {
            format!("<span class=\"badge\">area: {}</span>", escape(&area))
        },
        escape(&path)
    )];
    if let Some(Json::Obj(pairs)) = n.get("document") {
        for (k, v) in pairs {
            if ["id", "name", "area"].contains(&k.as_str()) || Page::is_ids(v) {
                continue;
            }
            let linked = if k == "document" || k == "schema" {
                n.get(&format!("{k}_path")).and_then(Json::as_str)
            } else {
                None
            };
            let rendered = match linked {
                Some(target) => format!(
                    "<p><a href=\"{}\">{}</a></p>",
                    page.href(target),
                    escape(&py_str(v))
                ),
                None => page.render_value(v),
            };
            body.push(format!("<h3>{}</h3>{rendered}", heading(k)));
        }
    }
    let content = text("content");
    if !content.is_empty() {
        body.push(format!("<pre>{}</pre>", page.linkify(&content)));
    }
    let mut groups: Vec<((String, bool), Vec<Summary>)> = Vec::new();
    for r in view.hop(&[id.to_string()]) {
        match groups
            .iter_mut()
            .find(|(k, _)| k.0 == r.rel && k.1 == r.outgoing)
        {
            Some((_, rows)) => rows.push(r.s),
            None => groups.push(((r.rel, r.outgoing), vec![r.s])),
        }
    }
    groups.sort_by(|a, b| (&a.0.0, !a.0.1).cmp(&(&b.0.0, !b.0.1)));
    body.push("<h2>Direct neighbors</h2>".into());
    for ((rel, out), rows) in &groups {
        body.push(format!(
            "<p class=\"rel\">{} ({})</p><div class=\"chips\">{}</div>",
            escape(&relation_label(rel, *out)),
            rows.len(),
            rows.iter().map(|s| page.chip(s, None)).collect::<String>()
        ));
    }
    if groups.is_empty() {
        body.push("<p class=\"sub\">No relations.</p>".into());
    }
    body.push("<div id=\"deeper\" style=\"margin-top:1.5rem\"><button onclick=\"more(2)\">Load neighbors of degree 2</button></div>".into());
    body.push(format!(
        "<script>\nasync function more(d){{\n  const box=document.getElementById('deeper'); box.querySelector('button')?.remove();\n  const r=await fetch('{}/neighbors?id={}&depth='+d); box.insertAdjacentHTML('beforeend',await r.text());\n}}</script>",
        page.base(),
        escape(id)
    ));
    if n.get("document").is_some() {
        if let Ok(raw) = fs::read_to_string(root.join(&path)) {
            body.push(format!(
                "<details><summary>Source YAML</summary><pre>{}</pre></details>",
                escape(&raw)
            ));
        }
    }
    Some(page.page(&format!("{id} {name}"), &body.concat()))
}

fn neighbors_fragment(page: &Page, view: &View, id: &str, depth: usize) -> String {
    let depth = depth.clamp(2, 4);
    let (seen, _) = view.bfs(&[id.to_string()], depth, true);
    let rows: Vec<_> = seen
        .items
        .iter()
        .filter(|(_, v)| v.distance == depth)
        .collect();
    let mut out = vec![format!("<h2>Degree {depth} ({})</h2>", rows.len())];
    let mut by: Vec<(String, Vec<&(String, crate::graph::Seen)>)> = Vec::new();
    for r in &rows {
        match by.iter_mut().find(|(t, _)| *t == r.1.s.kind) {
            Some((_, items)) => items.push(r),
            None => by.push((r.1.s.kind.clone(), vec![r])),
        }
    }
    by.sort_by(|a, b| (a.1.len(), &a.0).cmp(&(b.1.len(), &b.0)));
    for (kind, mut items) in by {
        items.sort_by(|a, b| a.0.cmp(&b.0));
        out.push(format!(
            "<p class=\"rel\">{} ({})</p><div class=\"chips\">{}</div>",
            escape(type_info(&kind).0),
            items.len(),
            items
                .iter()
                .map(|(k, v)| page.chip(
                    &Summary {
                        id: k.clone(),
                        ..v.s.clone()
                    },
                    Some(&v.via)
                ))
                .collect::<String>()
        ));
    }
    if rows.is_empty() {
        out.push("<p class=\"sub\">Nothing further away.</p>".into());
    } else if depth < 4 {
        out.push(format!("<p style=\"margin-top:1rem\"><button onclick=\"this.remove();more({})\">Load degree {}</button></p>", depth + 1, depth + 1));
    }
    out.concat()
}

fn search_page(page: &Page, view: &View, query: &str) -> String {
    let rows = if query.is_empty() {
        Vec::new()
    } else {
        view.search(query, "", 40)
    };
    let items: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "<li>{} {} <span class=\"sub\">({})</span></li>",
                page.link(&r.s),
                escape(&r.s.name),
                escape(&r.s.kind)
            )
        })
        .collect();
    page.page(
        "Search",
        &format!(
            "<h1>Search</h1><p class=\"sub\">\u{201c}{}\u{201d} \u{2014} {} hits</p><ul>{}</ul>",
            escape(query),
            rows.len(),
            items.concat()
        ),
    )
}

fn query_value(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        pair.split_once('=')
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| unquote(v))
    })
}

fn header(name: &str, value: &str) -> Option<Header> {
    Header::from_bytes(name, value).ok()
}

fn respond(request: Request, code: u16, body: String, headers: Vec<Header>) {
    let mut response = Response::from_string(body).with_status_code(StatusCode(code));
    for h in header("Content-Type", "text/html; charset=utf-8")
        .into_iter()
        .chain(headers)
    {
        response.add_header(h);
    }
    if let Err(e) = request.respond(response) {
        log(&format!("could not answer: {e}"));
    }
}

fn not_found(graph: &Graph) -> String {
    Page { graph, repo: None }.page("Not found", "<h1>Not found</h1>")
}

fn route(server: &mut Server, url: &str) -> (u16, String) {
    if let Err(e) = server.ensure_fresh() {
        log(&format!("error: {e:#}"));
    }
    let graph = &server.served.graph;
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    if path == "/" {
        return (200, repos_page(graph, server.telemetry.enabled));
    }
    if path == "/feedback" && server.telemetry.enabled {
        return (200, feedback_page(graph, &data_dir()));
    }
    let Some(rest) = path.strip_prefix("/r/") else {
        return (404, not_found(graph));
    };
    let (repo, tail) = rest
        .split_once('/')
        .map(|(r, t)| (r, format!("/{t}")))
        .unwrap_or((rest, "/".into()));
    let Some(view) = graph.view(repo) else {
        return (404, not_found(graph));
    };
    let page = Page {
        graph,
        repo: Some(repo),
    };
    let root = server
        .config
        .repos()
        .into_iter()
        .find(|r| r.name == repo)
        .map(|r| r.root)
        .unwrap_or_default();
    let body = if tail == "/" {
        Some(home(&page, &view))
    } else if let Some(id) = tail.strip_prefix("/doc/") {
        doc_page(&page, &view, &unquote(id), &root)
    } else if tail == "/search" {
        Some(search_page(
            &page,
            &view,
            &query_value(query, "q").unwrap_or_default(),
        ))
    } else if tail == "/neighbors" {
        let depth = query_value(query, "depth")
            .and_then(|d| d.parse().ok())
            .unwrap_or(2);
        Some(neighbors_fragment(
            &page,
            &view,
            &query_value(query, "id").unwrap_or_default(),
            depth,
        ))
    } else {
        None
    };
    match body {
        Some(body) => (200, body),
        None => (404, not_found(graph)),
    }
}

/// Serve the UI on 127.0.0.1 until the process ends.
pub fn serve(server: &mut Server, port: u16) -> Result<()> {
    let http = Http::http(("127.0.0.1", port))
        .map_err(|e| anyhow::anyhow!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    if let Err(e) = server.ensure_fresh() {
        log(&format!("could not build the graphs: {e:#}"));
    }
    eprintln!("Why UI: http://127.0.0.1:{port}");
    for request in http.incoming_requests() {
        if *request.method() == Method::Post {
            if request.url().ends_with("/reindex") {
                if let Err(e) = server.served.ensure_fresh(&server.config, true) {
                    log(&format!("error: {e:#}"));
                }
            }
            respond(
                request,
                303,
                String::new(),
                header("Location", "/").into_iter().collect(),
            );
            continue;
        }
        let url = request.url().to_string();
        let (code, body) = route(server, &url);
        respond(request, code, body, Vec::new());
    }
    Ok(())
}
