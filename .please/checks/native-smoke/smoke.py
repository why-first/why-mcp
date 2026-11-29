"""Exercise the real executable on a fixture repository: version, MCP handshake and tools, web UI, read-only access."""

import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request


def target_directory():
    result = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"], capture_output=True, text=True)
    return Path(json.loads(result.stdout)["target_directory"]) if result.returncode == 0 else Path("target")


def tree_digest(root):
    digest = hashlib.sha256()
    for path in sorted(root.rglob("*")):
        digest.update(str(path.relative_to(root)).encode())
        if path.is_file():
            digest.update(path.read_bytes())
    return digest.hexdigest()


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def fixture(root):
    write(
        root / "why/requirements/REQ-0001.yaml",
        "id: REQ-0001\nname: Search Words\narea: core\ndescription: Queries match word stems.\nrationale: Short queries must work.\ndecisions:\n- DEC-0001\n",
    )
    write(
        root / "why/decisions/DEC-0001.yaml",
        "id: DEC-0001\nname: Use Stems\ncontext: Exact words are too strict.\ndecision: Match stems.\nrationale: Fewer misses.\n",
    )
    write(
        root / "why/components/COMP-0001.yaml",
        "id: COMP-0001\nname: Search\npurpose: Answers queries.\nscope:\n- Parses queries.\nout_of_scope:\n- description: Indexing.\nmust_not:\n- Write files.\nfiles:\n- src/search.py\ndepends_on: []\nrequirements:\n- REQ-0001\n",
    )
    write(
        root / "why/repository.yaml",
        "repository:\n  alias: demo\n  source: github:example-org/demo\nlinked: []\ntests:\n- tests/**\ndocs:\n- README.md\n",
    )
    write(root / "README.md", "# Demo\n\nA fixture repository.\n")
    write(root / "src/search.py", "x = 1\n")
    write(root / "tests/test_search.py", "# " + "@" + "verifies REQ-0001\n")


class Session:
    def __init__(self, binary, env):
        self.process = subprocess.Popen(
            [str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, text=True
        )
        self.number = 0

    def request(self, method, params=None):
        self.number += 1
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.number, "method": method, "params": params or {}}) + "\n")
        self.process.stdin.flush()
        answer = json.loads(self.process.stdout.readline())
        assert answer["id"] == self.number and "error" not in answer, answer
        return answer["result"]

    def call(self, name, **arguments):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        assert not result["isError"], result
        return result["content"][0]["text"]

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=10)


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def main():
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
        assert subprocess.run([str(binary), "unknown"], capture_output=True, env=env).returncode == 2

        session = Session(binary, env)
        initialized = session.request(
            "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "0"}}
        )
        assert initialized["serverInfo"]["name"] == "why" and "FEEDBACK" not in initialized["instructions"]
        assert session.request("ping") == {}
        names = [tool["name"] for tool in session.request("tools/list")["tools"]]
        assert names == ["search", "find_text", "get", "neighbors", "related", "for_files", "read_file", "reindex"], names
        assert "REQ-0001 | Requirement | Search Words" in session.call("search", query="word stem", repo="demo")
        assert "no hits" == session.call("search", query="zzzz", repo="demo")
        assert "Queries match word stems" in session.call("find_text", text="queries match", repo="demo")
        assert json.loads(session.call("get", id="REQ-0001", repo="demo"))["name"] == "Search Words"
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
                    page = urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=2).read().decode()
                    break
                except OSError:
                    time.sleep(0.1)
            assert page and "demo" in page, "the web UI did not answer"
            assert "Search Words" in urllib.request.urlopen(f"http://127.0.0.1:{port}/r/demo/doc/REQ-0001", timeout=5).read().decode()
            assert "/feedback" not in page
        finally:
            web.terminate()
            web.wait(timeout=10)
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
