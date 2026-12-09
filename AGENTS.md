# Working on the Why MCP

## Why and changes

- `why/` is the source of truth for what the server does and why. Read `why/README.md` and the requirements, decisions and components that a change touches before you implement it, and update them in the same change as the code, the tests and the README. The structure follows the [Why specification](https://github.com/why-first/why).
- Every active requirement is cited by a test with `@verifies REQ-NNNN` or carries a `test_exemption`. Tests that need the marker in a fixture assemble it from `MARK` in `tests/suite/support/mod.rs`.
- Write a decision only for a significant choice with a real alternative, and ask the owner first.
- Changing a tool, its arguments or what it returns updates its entry in `src/resources/tools.json`, the instructions in `src/resources/instructions.txt` and the tool table in the README together.

## Hard rules

- The server never writes to a served repository and the MCP server opens no network port. The web UI is a separate subcommand and listens on 127.0.0.1 only.
- Telemetry is off by default and local only. Never record, log or send arguments or content unless `telemetry: true` is set, and keep the configuration and the data in the user's `~/.why-mcp`, never in this repository.
- Keep the repository free of personal paths, names and private repository details. Use generic placeholders in examples.
- Add a dependency only after the owner confirms it. The set is small on purpose: no async runtime, no MCP SDK and no regular-expression crate.

## Validation

- Run `mise install` and `mise run setup`, then `mise exec -- please sync --yes` to install the Git hooks. Keep the hooks enabled.
- Run focused tests for the code you change (`cargo test --locked <filter>`) and `mise run format` before committing; the pre-push hook runs the full suite. Run `mise run verify` for the deterministic CI checks.
- Search results, neighbor lists and every other answer must keep their format: agents and the smoke test depend on it.
- Renovate owns every pin, including the governor, the ruleset imports and the Rust toolchain.
- Releases run on the shared machinery of repository-catalog. Never tag, publish or start the release workflow without the owner's explicit instruction.
