# Why MCP

[![build](https://github.com/why-first/why-mcp/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/why-first/why-mcp/actions/workflows/ci.yml) [![audit](https://github.com/why-first/why-mcp/actions/workflows/dependency-audit.yml/badge.svg?branch=main)](https://github.com/why-first/why-mcp/actions/workflows/dependency-audit.yml) [![release](https://img.shields.io/github/v/release/why-first/why-mcp?display_name=tag&sort=semver)](https://github.com/why-first/why-mcp/releases) [![license](https://img.shields.io/badge/license-Apache%202.0-3949ab.svg)](https://opensource.org/licenses/Apache-2.0)

[![tests](https://christianpflugradt.github.io/badges-and-stuff/why-mcp/tests.svg)](https://christianpflugradt.github.io/badges-and-stuff/) [![coverage](https://christianpflugradt.github.io/badges-and-stuff/why-mcp/coverage.svg)](https://christianpflugradt.github.io/badges-and-stuff/) [![LOC](https://christianpflugradt.github.io/badges-and-stuff/why-mcp/loc.svg)](https://christianpflugradt.github.io/badges-and-stuff/)

**What and how are in the code. Y is not. This server lets coding agents find it.**

Why MCP serves the [Why](https://github.com/why-first/why) of your repositories to coding agents over the Model Context Protocol: requirements, decisions, components and contracts as a graph with full-text search, so an agent finds what constrains a change before it makes the change.

It is experimental. It is one small executable that only reads your repositories.

## What an agent can do with it

| Tool | Use |
|---|---|
| `search` | Find artifacts by topic words. Word stems match, results whose name holds all terms rank first, and a `partial` mark says that only some terms matched. Obsolete requirements and superseded decisions are marked and rank below active artifacts. |
| `find_text` | Find a path, key or phrase in the artifacts and in the documentation that the repository lists. Historical artifacts are marked and listed last. With 0 hits in one repository while others are served, it points to `repo="all"`. |
| `get` | Read one artifact in full, with its relations. Each list is stated once: `document` omits a list that the relations or another field of the answer already hold. |
| `neighbors` | Walk an artifact's relations up to a depth, filtered by type, in both directions and across repositories. Show each start artifact's relation count and hub status, plus hub details for components and contracts near or above their limit. |
| `related` | Rank the requirements that share a component, decision, contract, test file or area with one requirement. |
| `for_files` | Name file owners, the requirements they realize and the tests that cite them. Show hub details near or above the limit. For unowned paths, use declared `code` patterns to show which need a component. |
| `read_file` | Read a file inside `why/` or one that the repository lists as documentation or tests. |
| `reindex` | Force a rebuild. Normally unnecessary: changed files are detected on every call. |

Every answer of `search`, `find_text`, `get`, `neighbors`, `related` and `for_files` that names an obsolete requirement or a superseded decision marks it as such. Nothing is filtered out.

Every tool takes `repo`: the absolute path of the folder you work in, or the name, alias or source (`github:owner/name`) of a repository, ignoring case. A path serves exactly that checkout, wherever it is and also in a Git worktree, with its uncommitted changes; the repository is identified by the `source` in its `why/repository.yaml`, not by its location. `repo="all"` searches every served repository, and an id prefixed with the name of another repository and a colon points into that repository.

## Install

Why MCP is one native executable without dependencies for macOS and Linux (Apple Silicon and Intel, x86-64 and ARM64). There is no Windows build.

1. Install the executable in one of these ways, the first that fits your machine. With the Claude Code plugin, skip this step: the plugin downloads the server itself, see [Claude Code](#claude-code).

   **With [Homebrew](https://brew.sh)** from the [Why First tap](https://github.com/why-first/homebrew-tap), on macOS and Linux:

   ```bash
   brew install why-first/tap/why-mcp
   ```

   `brew upgrade` brings new releases. The executable is `$(brew --prefix)/bin/why-mcp`, for example `/opt/homebrew/bin/why-mcp`, and stays at that path across upgrades. `why.example.yaml` lies in `$(brew --prefix)/share/why-mcp/`.

   **With [Nix](https://nixos.org)** from the [Why First packages](https://github.com/why-first/packages) flake, on Apple Silicon Macs and Linux:

   ```bash
   nix profile add github:why-first/packages#why-mcp
   ```

   In your own flake, add `github:why-first/packages` as an input and its overlay, then use `pkgs.why-mcp`. `why.example.yaml` lies in `share/why-mcp/` of the package.

   **With [mise](https://mise.jdx.dev)**, which picks the archive for your platform from the release and pins its version:

   ```bash
   mise use --global github:why-first/why-mcp@0.6.0
   ```

   Change the pinned version to update. Register the shim `~/.local/share/mise/shims/why-mcp` in step 3, so that the registration survives updates. `mise where github:why-first/why-mcp` names the installation folder, which also holds `why.example.yaml` and the review skill in `skills/`. Other tools that install from GitHub releases, such as `ubi` or `eget`, find the same archives; they are not tested here.

   **Manually** from the [latest release](https://github.com/why-first/why-mcp/releases/latest): download the archive for your platform, `why-mcp-vX.Y.Z-aarch64-apple-darwin.tar.gz`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`. The Linux executables are statically linked and run on any distribution. Check it against `SHA256SUMS`, unpack it and put `why-mcp` where you keep programs, for example `~/.local/bin`. The archive also holds the example configuration and the review skill in `skills/`.

   ```bash
   tar -xzf why-mcp-v0.6.0-aarch64-apple-darwin.tar.gz
   install -m 755 why-mcp-v0.6.0-aarch64-apple-darwin/why-mcp ~/.local/bin/
   ```

   The macOS executable is not notarized. If you downloaded the archive with a browser and macOS blocks the executable, remove the quarantine mark once: `xattr -d com.apple.quarantine ~/.local/bin/why-mcp`. To build it yourself instead, `cargo build --release` produces `target/release/why-mcp`.

2. Create your configuration. `~/.why-mcp` holds everything that belongs to your machine: `why.yaml` and, if you turn the telemetry on, the recorded `data/`. Set `WHY_MCP_HOME` to use another place. The archive contains `why.example.yaml` to start from; this is what it looks like:

   ```yaml
   # ~/.why-mcp/why.yaml
   # Every repository below these folders that has a why/repository.yaml is served, once per source.
   roots:
     - ~/src

   # Optional: list a repository explicitly, for example to name it differently or to serve one outside the roots.
   repos:
     my-library:
       path: ~/elsewhere/my-library

   # Optional. Usage log and feedback tool, off by default (see Privacy).
   telemetry: false
   ```

   A repository is served when it has a `why/repository.yaml`. It is found below `roots` (to a depth of three folders, without dot, `node_modules`, `target`, `dist` and `build` folders), or listed in `repos`, or asked for by its folder: an agent that passes the path of its working folder as `repo` gets that checkout even when it is not under a root, as in a new clone or a Git worktree. When a session starts inside a checkout and a tool names that repository, that checkout is read. Further checkouts of a repository count for its alias in the usage log and feedback and stay out of searches across repositories.

3. Register the server with your agent. The command is always the path to the executable, without arguments: `$(brew --prefix)/bin/why-mcp` with Homebrew, `~/.nix-profile/bin/why-mcp` with a Nix profile, the mise shim with mise. The examples below use `~/.local/bin`.

### Claude Code

Install the plugin from the [Why First marketplace](https://github.com/why-first/packages). It registers the server as `why`, brings the [review skill](#the-feedback-review-skill) and downloads the server for your platform itself:

```text
/plugin marketplace add why-first/packages
/plugin install why-mcp@why-first
```

Or register the server by hand, without the skill:

```bash
claude mcp add --scope user why -- ~/.local/bin/why-mcp
```

Use `--scope local` for the current project only, or `--scope project` to share it through `.mcp.json`.

### OpenAI Codex

```bash
codex mcp add why -- ~/.local/bin/why-mcp
```

or in `~/.codex/config.toml` (or a trusted project's `.codex/config.toml`):

```toml
[mcp_servers.why]
command = "/home/you/.local/bin/why-mcp"
```

### OpenCode

In `opencode.json` (project) or `~/.config/opencode/opencode.json` (global):

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "why": {
      "type": "local",
      "command": ["/home/you/.local/bin/why-mcp"],
      "enabled": true
    }
  }
}
```

The layout of newer OpenCode versions differs; check the [OpenCode MCP documentation](https://opencode.ai/docs/mcp-servers/) for yours.

### Gemini CLI

In `~/.gemini/settings.json` (or `.gemini/settings.json` in a project):

```json
{
  "mcpServers": {
    "why": { "command": "/home/you/.local/bin/why-mcp" }
  }
}
```

### Cursor

In `~/.cursor/mcp.json` (or `.cursor/mcp.json` in a project):

```json
{
  "mcpServers": {
    "why": { "command": "/home/you/.local/bin/why-mcp" }
  }
}
```

### VS Code (GitHub Copilot)

In `.vscode/mcp.json` or your user profile's MCP configuration:

```json
{
  "servers": {
    "why": { "type": "stdio", "command": "/home/you/.local/bin/why-mcp" }
  }
}
```

### Any other client

Every client that can start a stdio MCP server works: give it the command `why-mcp` (with its full path) and no arguments. The executable writes only protocol messages to standard output.

Agents use the server more reliably with a rule in their instructions, for example: "Use the `why` server first to find requirements, decisions and components, and pass `repo`."

### Running it in a container

The executable reads your repositories and never writes to them. If you want an extra layer anyway, run it in a container without a network and with read-only mounts. The paths in `why.yaml` are then the paths inside the container.

```dockerfile
FROM debian:stable-slim
COPY why-mcp /usr/local/bin/why-mcp
ENTRYPOINT ["why-mcp"]
```

```bash
docker run --rm -i --network none \
  -v ~/.why-mcp:/root/.why-mcp:ro \
  -v ~/src/my-service:/repos/my-service:ro \
  why-mcp-local
```

## What the server reads

Besides `why/`, a repository says in its own `why/repository.yaml` what else is worth reading:

```yaml
code:
  - src/**
tests:
  - tests/**
docs:
  - README.md
  - docs/**
```

- `code` lists the product code patterns. For an unowned path that matches, `for_files` tells you to add it to a component's `files` and suggests components that own files in the same folder. It identifies other unowned paths as outside the patterns. Without `code`, it reports unowned paths with any same-folder components as a hint.
- `tests` lists the test files. A test cites a requirement with `@verifies REQ-NNNN` on a line of the file, in any comment syntax, and only files that cite a requirement become `Test` nodes. Without `tests`, files in a test directory or with a test file name are tried.
- `docs` lists the Markdown that is searchable as documentation. Without it a repository has none, and `AGENTS.md` and `CLAUDE.md` in the root are never indexed.
- `hub_degree` is the number of relations beyond which an artifact counts as a hub (default 25). `neighbors` does not expand a hub beyond the first step, and `for_files` lists of a component that is a hub only the requirements that name the files asked for or that the tests among them cite, with the count of the others. A repository whose components are mostly mid-sized sets it lower, for example `hub_degree: 12`.
- Both tools show the local relation count and limit for returned components and contracts that are at most five relations below the limit or have reached it. The count includes incoming and outgoing local relations. A hub marker appears above the limit.
- The repository file is described in the [Why specification](https://github.com/why-first/why/blob/main/spec/README.md#repository-file). `~/.why-mcp/why.yaml` can supply `docs` and `tests` for repositories that do not declare them.

## How it works

Each repository becomes a graph in memory: nodes for requirements, decisions, components, API contracts and contracts, the documents inside `why/` and the test files, and one relation per reference (`DECIDED_BY`, `REALIZES`, `DEPENDS_ON`, `DELEGATES_TO`, `SPECIFIES`, `CONTAINS`, `SUPERSEDES`, `DOCUMENTED_BY`, `LINKS_TO`, `VERIFIES`, `MENTIONS`). A relation is stored once and followed in both directions. SQLite full-text search with word stems and weighted columns ranks the results. The graph is rebuilt when a source file changes, and a half-written file keeps the previous graph.

The server connects at once and builds the graphs in the background: first the repository it was started in (which is served from then on, also when it is under no root), the repositories in its `linked` list and those that link it or supersede one of their decisions, then all others. A tool call waits only for the repository it asks about and its group, which it moves to the front; `repo="all"`, `reindex` and a lookup of an id that the repository does not have wait for every repository. An answer is the same as with every graph built. `why-mcp web` builds all graphs before it serves.

## Web UI

`why-mcp web` starts a read-only browser view on `http://127.0.0.1:8765`: the artifacts by type, their relations and search (`--port` changes the port). It is never started by the MCP server and listens on the local machine only; do not expose it to a network. Stop it with Ctrl+C.

## Privacy and telemetry

The server records nothing by default. If you want to know whether it is worth keeping for a project, set `telemetry: true` in `~/.why-mcp/why.yaml`: a usage log and a `feedback` tool for the agent then write to `~/.why-mcp/data`, and nothing is ever sent anywhere. `why-mcp web` shows the result at `/feedback` per repository: how often each tool was called, in how many sessions the server was used and how the agents rated it. An agent reports once per finished issue, and once for a batch of similar tasks; `helpful` is `yes`, `partly` or `no`, where `no` means the graph was not used or changed nothing. The tool refuses any other value, and it refuses an entry with no text in `comment`, `found_via_mcp` or `missed`. Each record names its repository the same way, whatever the agent passed: by the `alias` in its `why/repository.yaml`, or by the absolute path of its checkout when it has none, so that unrelated projects with the same folder name stay apart. If they do not use it or find it unhelpful, it only costs tokens and you can switch it off.

## The feedback review skill

[`skills/why-feedback-review`](skills/why-feedback-review/SKILL.md) helps you adjust the server to one repository from the feedback its agents left (see [Privacy and telemetry](#privacy-and-telemetry)). It reads `~/.why-mcp/data/feedback.jsonl`, takes only what concerns the repository you are in and what was recorded since your installed release, sets aside empty and repeated entries, and tells legitimate non-use (hooks, tooling, small repositories) from a real gap. For the rest it recommends one change per cause, which you confirm: `hub_degree` and the `code`, `tests` and `docs` patterns in `why/repository.yaml`, the instructions for the MCP in `AGENTS.md`, or a requirement, decision or component in `why/`. Defects of the server itself are only named, not handled. Copy or link the folder into the skills folder of your agent, for example `~/.claude/skills/`. A link to the folder of your installation stays current when the installation is updated: `$(brew --prefix)/share/why-mcp/skills/<skill>` with Homebrew, `share/why-mcp/skills/<skill>` of the profile with Nix. The release archive holds the same folder, for a copy by hand.

## Development

```bash
mise install && mise run setup    # tools and locked dependencies
mise run format                   # rustfmt, Ruff and shfmt
mise run build                    # the release executable in target/release
```

The Why of this repository is in [`why/`](why/README.md): requirements, decisions and components, checked by the [Why ruleset](https://github.com/why-first/why-rules).

## License

[Apache-2.0](LICENSE)
