//! The server answers while it builds. A named pipe in a repository holds its build until the test releases it,
//! so the order of builds and answers is fixed without any timing threshold.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};
use why_mcp::config::Config;
use why_mcp::mcp::serve;
use why_mcp::tools::Server;

/// Only a guard against a hanging test; no assertion depends on how long anything takes.
const GIVE_UP: Duration = Duration::from_secs(60);

struct Workspace {
    dir: tempfile::TempDir,
    config: String,
}

impl Workspace {
    fn new() -> Workspace {
        Workspace {
            dir: tempfile::tempdir().unwrap(),
            config: String::from("repos:\n"),
        }
    }

    /// A configured repository with one decision, DEC-0001, whose context is `context`.
    fn repository(&mut self, name: &str, linked: &[&str], context: &str) -> PathBuf {
        let root = self.dir.path().join(name);
        checkout(&root, name, linked, context);
        let _ = writeln!(self.config, "  {name}:\n    path: {}", root.display());
        root
    }

    fn server(&self, session: &Path) -> Server {
        Server::started_in(Config::parse(&self.config).unwrap(), session).unwrap()
    }
}

fn checkout(root: &Path, alias: &str, linked: &[&str], context: &str) {
    fs::create_dir_all(root.join("why/decisions")).unwrap();
    let mut file = format!(
        "repository:\n  alias: {alias}\n  source: github:example-org/{alias}\nlinked:{}\n",
        if linked.is_empty() { " []" } else { "" }
    );
    for other in linked {
        let _ = writeln!(
            file,
            "- alias: {other}\n  source: github:example-org/{other}"
        );
    }
    fs::write(root.join("why/repository.yaml"), file).unwrap();
    decision(root, 1, &format!("context: {context}\n"));
}

fn decision(root: &Path, number: u32, fields: &str) {
    fs::write(
        root.join(format!("why/decisions/DEC-{number:04}.yaml")),
        format!("id: DEC-{number:04}\nname: Rule {number} of the house\n{fields}decision: A choice.\nrationale: A reason.\n"),
    )
    .unwrap();
}

/// A test file that cannot be read until it is released, which holds the build of its repository.
struct Held(PathBuf);

impl Held {
    fn new(root: &Path) -> Held {
        fs::create_dir_all(root.join("tests")).unwrap();
        let path = root.join("tests/held.rs");
        assert!(
            Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        Held(path)
    }

    /// Waits for the build to read the pipe, then lets it finish and leaves a plain file behind, so that later
    /// rebuilds do not wait.
    fn release(self) {
        let content = "// cites nothing\n";
        let mut pipe = fs::File::options().write(true).open(&self.0).unwrap();
        let file = self.0.with_extension("tmp");
        fs::write(&file, content).unwrap();
        fs::rename(file, &self.0).unwrap();
        pipe.write_all(content.as_bytes()).unwrap();
    }
}

struct Input {
    lines: Receiver<Vec<u8>>,
    rest: Vec<u8>,
}

impl Read for Input {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.rest.is_empty() {
            self.rest = self.lines.recv().unwrap_or_default();
        }
        let count = self.rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&self.rest[..count]);
        self.rest.drain(..count);
        Ok(count)
    }
}

struct Output {
    answers: Sender<Value>,
    line: Vec<u8>,
}

impl Write for Output {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        for byte in buffer {
            if *byte == b'\n' {
                let answer = serde_json::from_slice(&std::mem::take(&mut self.line))?;
                let _ = self.answers.send(answer);
            } else {
                self.line.push(*byte);
            }
        }
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Client {
    requests: Sender<Vec<u8>>,
    answers: Receiver<Value>,
    serving: JoinHandle<()>,
}

impl Client {
    fn of(mut server: Server) -> Client {
        let (requests, lines) = channel();
        let (sent, answers) = channel();
        let serving = thread::spawn(move || {
            let input = BufReader::new(Input {
                lines,
                rest: Vec::new(),
            });
            let output = Output {
                answers: sent,
                line: Vec::new(),
            };
            serve(&mut server, input, output).unwrap();
        });
        Client {
            requests,
            answers,
            serving,
        }
    }

    fn send(&self, id: u32, method: &str, params: &Value) {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.requests
            .send(format!("{request}\n").into_bytes())
            .unwrap();
    }

    fn call(&self, id: u32, tool: &str, arguments: &Value) {
        self.send(
            id,
            "tools/call",
            &json!({"name": tool, "arguments": arguments}),
        );
    }

    /// The next answer, which must be the one to request `id`; a call returns its text.
    fn answer(&self, id: u32) -> String {
        let answer = self.answers.recv_timeout(GIVE_UP).expect("an answer");
        assert_eq!(answer["id"], id, "{answer}");
        answer["result"]["content"][0]["text"]
            .as_str()
            .map_or_else(|| answer.to_string(), str::to_string)
    }

    /// The server has read everything sent before.
    fn reached(&self, id: u32) {
        self.send(id, "ping", &json!({}));
        self.answer(id);
    }

    fn close(self) {
        drop(self.requests);
        self.serving.join().unwrap();
    }
}

// @verifies REQ-0031
#[test]
fn the_handshake_is_answered_while_a_graph_is_still_being_built() {
    let mut w = Workspace::new();
    let demo = w.repository("demo", &[], "A context.");
    let held = Held::new(&demo);
    let client = Client::of(w.server(&demo));
    client.call(1, "search", &json!({"query": "house", "repo": "demo"}));
    client.send(2, "initialize", &json!({}));
    assert!(client.answer(2).contains("serverInfo"));
    client.reached(3);
    client.send(4, "tools/list", &json!({}));
    assert!(client.answer(4).contains("find_text"));
    held.release();
    assert!(client.answer(1).starts_with("DEC-0001"));
    client.close();
}

// @verifies REQ-0031
#[test]
fn the_group_of_the_session_is_built_first_and_answers_as_the_complete_graph() {
    let mut w = Workspace::new();
    let other = w.repository("aaa", &[], "A context.");
    let demo = w.repository("demo", &["lib"], "Follows lib:DEC-0001.");
    w.repository("lib", &[], "A context.");
    w.repository("user", &["demo"], "Follows demo:DEC-0001.");
    let held = Held::new(&other);
    let client = Client::of(w.server(&demo));
    let question = json!({"ids": ["DEC-0001"], "repo": "demo"});
    client.call(1, "neighbors", &question);
    let early = client.answer(1);
    assert!(early.contains("lib:DEC-0001"), "{early}");
    assert!(early.contains("user:DEC-0001"), "{early}");
    held.release();
    client.call(2, "neighbors", &question);
    assert_eq!(client.answer(2), early);
    client.close();
}

// @verifies REQ-0031
#[test]
fn a_worktree_of_the_session_is_built_before_other_repositories() {
    let mut w = Workspace::new();
    let other = w.repository("aaa", &[], "A context.");
    w.repository("demo", &[], "A context.");
    let worktree = w.dir.path().join("task");
    checkout(&worktree, "demo", &[], "Written in the worktree.");
    let held = Held::new(&other);
    let client = Client::of(w.server(&worktree));
    client.call(1, "get", &json!({"id": "DEC-0001", "repo": "demo"}));
    assert!(client.answer(1).contains("Written in the worktree."));
    held.release();
    client.close();
}

// @verifies REQ-0031
#[test]
fn a_call_moves_its_group_before_the_other_repositories() {
    let mut w = Workspace::new();
    let demo = w.repository("demo", &[], "A context.");
    let other = w.repository("aaa", &[], "A context.");
    w.repository("wanted", &[], "A context.");
    w.repository("zzz", &["wanted"], "Follows wanted:DEC-0001.");
    let (first, second) = (Held::new(&demo), Held::new(&other));
    let client = Client::of(w.server(&demo));
    client.call(
        1,
        "neighbors",
        &json!({"ids": ["DEC-0001"], "repo": "wanted"}),
    );
    client.reached(2);
    first.release();
    let answer = client.answer(1);
    assert!(answer.contains("zzz:DEC-0001"), "{answer}");
    second.release();
    client.close();
}

// @verifies REQ-0031
#[test]
fn a_supersession_from_outside_the_links_is_known_when_the_group_is_answered() {
    let mut w = Workspace::new();
    let other = w.repository("aaa", &[], "A context.");
    let demo = w.repository("demo", &["lib"], "Follows lib:DEC-0001.");
    w.repository("lib", &[], "A context.");
    let critic = w.repository("zzz", &["lib"], "A context.");
    decision(&critic, 2, "context: Newer.\nsupersedes:\n- lib:DEC-0001\n");
    let held = Held::new(&other);
    let client = Client::of(w.server(&demo));
    client.call(
        1,
        "neighbors",
        &json!({"ids": ["DEC-0001"], "repo": "demo"}),
    );
    let answer = client.answer(1);
    assert!(answer.contains("superseded"), "{answer}");
    held.release();
    client.close();
}

// @verifies REQ-0031
#[test]
fn a_call_that_looks_across_repositories_waits_for_all_of_them() {
    let mut w = Workspace::new();
    let demo = w.repository("demo", &[], "A context.");
    let other = w.repository("aaa", &[], "A context.");
    let far = w.repository("zzz", &[], "A context.");
    decision(&far, 7, "context: Far away.\n");
    let held = Held::new(&other);
    let client = Client::of(w.server(&demo));
    client.call(1, "search", &json!({"query": "house", "repo": "all"}));
    client.call(2, "get", &json!({"id": "DEC-0007", "repo": "demo"}));
    client.reached(3);
    held.release();
    let found = client.answer(1);
    for repo in ["demo:", "aaa:", "zzz:"] {
        assert!(found.contains(repo), "{repo} {found}");
    }
    assert!(client.answer(2).contains("showing zzz:DEC-0007"));
    client.close();
}

// @verifies REQ-0031
#[test]
fn a_repository_that_cannot_be_built_blocks_no_other_and_leaves_no_call_waiting() {
    let mut w = Workspace::new();
    let broken = w.repository("broken", &[], "A context.");
    fs::write(broken.join("why/decisions/DEC-0001.yaml"), "id: [\n").unwrap();
    w.repository("demo", &[], "A context.");
    let client = Client::of(w.server(&broken));
    client.call(1, "search", &json!({"query": "house", "repo": "broken"}));
    assert!(client.answer(1).contains("served: demo"));
    client.call(2, "search", &json!({"query": "house", "repo": "all"}));
    assert!(client.answer(2).starts_with("demo:DEC-0001"));
    client.close();
}
