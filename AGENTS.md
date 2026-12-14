# Working on the Why MCP

## Why and changes

- `why/` is the source of truth for what the server does and why. Update the requirements, decisions and components a change touches in the same change as the code, the tests and the README. The structure follows the [Why specification](https://github.com/why-first/why).
- Tests that need the marker in a fixture assemble it from `MARK` in `tests/suite/support/mod.rs`.
- Write a decision only for a significant choice with a real alternative.
- Changing a tool, its arguments or what it returns updates its entry in `src/resources/tools.json`, the instructions in `src/resources/instructions.txt` and the tool table in the README together. For `feedback` these are `src/resources/feedback_tool.json`, `src/resources/feedback_block.txt` and the README section on privacy and telemetry.

## Hard rules

- The server never writes to a served repository and the MCP server opens no network port. The web UI is a separate subcommand and listens on 127.0.0.1 only.
- Telemetry is off by default and local only. Never record, log or send arguments or content unless `telemetry: true` is set, and keep the configuration and the data in the directory `WHY_MCP_HOME` names (by default `~/.why-mcp`), never in this repository.
- The dependency set is small on purpose: no async runtime, no MCP SDK and no regular-expression crate.

## Validation

- Run focused tests with `cargo test --locked <filter>`.
- Search results, neighbor lists and every other answer must keep their format: agents and the smoke test depend on it.
- Releases follow the [release documentation](https://github.com/christianpflugradt/repository-catalog/blob/main/docs/releases.md).
