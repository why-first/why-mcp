"""Exercise the real executable on a fixture repository: version, MCP handshake and tools, web UI, read-only access."""

import hashlib
import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import IO, cast, final

USAGE_ERROR = 2


def parse_json(text: str) -> object:
    return cast("object", json.loads(text))


def as_object(value: object) -> dict[str, object]:
    if not isinstance(value, dict):
        raise TypeError(f"Expected a JSON object, got {type(value).__name__}")
    return cast("dict[str, object]", value)


def as_list(value: object) -> list[object]:
    if not isinstance(value, list):
        raise TypeError(f"Expected a JSON array, got {type(value).__name__}")
    return cast("list[object]", value)


def target_directory() -> Path:
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"], capture_output=True, text=True, check=False
    )
    return Path(str(as_object(parse_json(result.stdout))["target_directory"])) if result.returncode == 0 else Path("target")


def tree_digest(root: Path) -> str:
    digest = hashlib.sha256()
    for path in sorted(root.rglob("*")):
        digest.update(str(path.relative_to(root)).encode())
        if path.is_file():
            digest.update(path.read_bytes())
    return digest.hexdigest()


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    _ = path.write_text(text)


def lines(*text: str) -> str:
    return "".join(f"{line}\n" for line in text)


def fixture(root: Path) -> None:
    write(
        root / "why/requirements/REQ-0001.yaml",
        lines(
            "id: REQ-0001",
            "name: Search Words",
            "area: core",
            "description: Queries match word stems.",
            "rationale: Short queries must work.",
            "decisions:",
            "- DEC-0001",
        ),
    )
    write(
        root / "why/decisions/DEC-0001.yaml",
        lines(
            "id: DEC-0001",
            "name: Use Stems",
            "context: Exact words are too strict.",
            "decision: Match stems.",
            "rationale: Fewer misses.",
        ),
    )
    write(
        root / "why/components/COMP-0001.yaml",
        lines(
            "id: COMP-0001",
            "name: Search",
            "purpose: Answers queries.",
            "scope:",
            "- Parses queries.",
            "out_of_scope:",
            "- description: Indexing.",
            "must_not:",
            "- Write files.",
            "files:",
            "- src/search.py",
            "depends_on: []",
            "requirements:",
            "- REQ-0001",
        ),
    )
    write(
        root / "why/repository.yaml",
        "repository:\n  alias: demo\n  source: github:example-org/demo\nlinked: []\ntests:\n- tests/**\ndocs:\n- README.md\n",
    )
    write(root / "README.md", "# Demo\n\nA fixture repository.\n")
    write(root / "src/search.py", "x = 1\n")
    write(root / "tests/test_search.py", "# " + "@" + "verifies REQ-0001\n")


@final
class Session:
    def __init__(self, binary: Path, env: dict[str, str]) -> None:
        self.process: subprocess.Popen[str] = subprocess.Popen(
            [str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, text=True
        )
        if self.process.stdin is None or self.process.stdout is None:
            raise RuntimeError("The server process has no pipes")
        self.stdin: IO[str] = self.process.stdin
        self.stdout: IO[str] = self.process.stdout
        self.number = 0

    def request(self, method: str, params: dict[str, object] | None = None) -> dict[str, object]:
        self.number += 1
        message: dict[str, object] = {"jsonrpc": "2.0", "id": self.number, "method": method, "params": params or {}}
        _ = self.stdin.write(json.dumps(message) + "\n")
        self.stdin.flush()
        answer = as_object(parse_json(self.stdout.readline()))
        assert answer["id"] == self.number and "error" not in answer, answer
        return as_object(answer["result"])

    def call(self, name: str, **arguments: object) -> str:
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        assert not result["isError"], result
        return str(as_object(as_list(result["content"])[0])["text"])

    def close(self) -> None:
        self.stdin.close()
        _ = self.process.wait(timeout=10)


def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        address = cast("tuple[str, int]", probe.getsockname())
        return address[1]


def fetch(port: int, path: str, timeout: float) -> str:
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        connection.request("GET", path)
        return connection.getresponse().read().decode()
    finally:
        connection.close()


def main() -> None:
    target = os.environ.get("BUILD_TARGET")
    default_binary = target_directory() / (f"{target}/release/why-mcp" if target else "release/why-mcp")
    binary = (Path(sys.argv[1]) if len(sys.argv) > 1 else default_binary).resolve()
    release_tag = os.environ.get("RELEASE_TAG")
    with tempfile.TemporaryDirectory(prefix="why-mcp-smoke-") as temporary:
        root = Path(temporary)
        repository, home = root / "demo", root / "home"
        fixture(repository)
        write(home / "why.yaml", f"repos:\n  demo:\n    path: {repository}\n")
        before = tree_digest(repository)
        env = dict(os.environ, WHY_MCP_HOME=str(home))

        version = subprocess.run([str(binary), "--version"], capture_output=True, text=True, env=env, check=True).stdout.strip()
        if release_tag and version != f"why-mcp {release_tag.removeprefix('v')}":
            raise AssertionError("Smoke-tested binary does not match the planned release version")
        print(f"[0] why-mcp --version -> {version}")
        assert "why-mcp web" in subprocess.run([str(binary), "--help"], capture_output=True, text=True, env=env, check=True).stdout
        assert subprocess.run([str(binary), "unknown"], capture_output=True, env=env, check=False).returncode == USAGE_ERROR

        session = Session(binary, env)
        initialized = session.request(
            "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "0"}}
        )
        assert as_object(initialized["serverInfo"])["name"] == "why" and "FEEDBACK" not in str(initialized["instructions"])
        assert session.request("ping") == {}
        names = [as_object(tool)["name"] for tool in as_list(session.request("tools/list")["tools"])]
        assert names == ["search", "find_text", "get", "neighbors", "related", "for_files", "read_file", "reindex"], names
        assert "REQ-0001 | Requirement | Search Words" in session.call("search", query="word stem", repo="demo")
        assert session.call("search", query="zzzz", repo="demo") == "no hits"
        assert "Queries match word stems" in session.call("find_text", text="queries match", repo="demo")
        assert as_object(parse_json(session.call("get", id="REQ-0001", repo="demo")))["name"] == "Search Words"
        assert "DEC-0001 | Decision | Use Stems | d1" in session.call("neighbors", ids=["REQ-0001"], repo="demo")
        assert "COMP-0001 | Search | files: src/search.py" in session.call(
            "for_files", paths=["src/search.py", "tests/test_search.py"], repo="demo"
        )
        assert session.call("read_file", path="README.md", repo="demo").startswith("# Demo")
        assert session.call("read_file", path="src/search.py", repo="demo").startswith("error:")
        assert session.call("read_file", path="why/../src/search.py", repo="demo").startswith("error:")
        assert session.request("tools/call", {"name": "feedback", "arguments": {}})["isError"]
        session.close()
        print("[0] MCP handshake and all tools")

        port = free_port()
        web = subprocess.Popen([str(binary), "web", "--port", str(port)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
        try:
            page = None
            for _ in range(50):
                try:
                    page = fetch(port, "/", 2)
                    break
                except OSError:
                    time.sleep(0.1)
            assert page and "demo" in page, "the web UI did not answer"
            assert "Search Words" in fetch(port, "/r/demo/doc/REQ-0001", 5)
            assert "/feedback" not in page
        finally:
            web.terminate()
            _ = web.wait(timeout=10)
        print("[0] web UI")

        assert tree_digest(repository) == before, "the served repository was changed"
        assert not (home / "data").exists(), "telemetry wrote data although it is off"
    print("Smoke test passed: version, MCP session with all tools, read limits, web UI, read-only access and no telemetry.")


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        print(f"FAIL: {error}", file=sys.stderr)
        sys.exit(1)
    except Exception as error:  # A crash is a technical failure, never a FAIL verdict.
        print(f"ERROR: {type(error).__name__}: {error}", file=sys.stderr)
        sys.exit(2)
