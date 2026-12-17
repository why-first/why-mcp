---
name: why-feedback-review
description: Reads the feedback that agents left about the Why MCP server for one repository and proposes what to adjust so that agents work better with it there - the hub_degree and the code, tests and docs patterns in why/repository.yaml, the instructions for the MCP in the repository's agent instructions (for example AGENTS.md), or the content of why/. Use when the user asks whether the Why MCP works well in a repository, how to tune it, or names this skill.
---

# Tune the Why MCP for a repository

Read what agents reported about the Why MCP in one repository, decide what is worth changing, and change nothing the user did not confirm. Per outcome put one recommendation with one reason; the user answers yes or no. Say a doubt only when it is concrete.

Changes to the Why MCP itself are not part of this: if a finding is a defect of the server and not of the repository, name it in one line at the end so the user can report it, and do nothing else with it.

## Where the feedback is

With `telemetry: true` in `why.yaml` of the server's home directory (`~/.why-mcp`, or the directory `WHY_MCP_HOME` names) the server writes one JSON object per line to `data/feedback.jsonl` there. Keys: `ts`, `session`, `v` (server version), `repo`, `issue`, `helpful` (`yes`, `partly`, `no`; `no` means the graph was not used or changed nothing, `partly` and `yes` come with text), `found_via_mcp`, `missed`, `comment`. If the file is missing, say that telemetry is off or nothing was recorded, and stop. Read it with any tool that reads JSON lines; never edit it.

## Steps

1. **Scope.** The repository of the working folder: its checkout is the nearest folder at or above it with a `why/repository.yaml`. Without one, there is nothing to tune: say so and stop. The server records `repo` itself: the `alias` that `why/repository.yaml` declares, or the absolute path of the checkout when it declares none. Take exactly the entries whose `repo` equals that identifier. Entries of releases before this rule recorded the spelling the agent passed, such as a configured name, a source, a folder name or a path inside the checkout; take one of them only if its `repo` is the repository's `source` or a path at or below the checkout, never by a folder name alone, and say how many entries you left out as not attributable. Default period: since the release of the installed version (`why-mcp --version`, then the publication date of that version on the [releases page](https://github.com/why-first/why-mcp/releases)); older entries describe other behavior. The user may name another period.
2. **Sort out what says nothing.** Drop entries with no text at all (releases before 0.6.0 accepted them), entries rating `partly` or `yes` whose text says the graph was not used (count them as `no`), and entries from one session that repeat the same text many times (count them and name the session). Do not count them as findings.
3. **Not used.** Group the `helpful: no` entries by the reason given, and show the counts:
   - technical work without a product link (hooks, CI, configuration, tests of tooling): legitimate, no action;
   - the answer was in a local document or an earlier commit: legitimate, unless it recurs for product work;
   - the repository is small: legitimate;
   - the agent skipped the MCP although the work touched the product, or said the instructions did not make it clear: an instruction problem (outcome 2).
   A repository where most entries are legitimate "not used" needs no change: say that plainly.
4. **Used.** For entries with `partly` or `yes`, or a `missed` or `comment`, find the causes that recur and sort each into one outcome:
   1. **Parameter** in `why/repository.yaml`:
      - `for_files` or `neighbors` lists a hub with many requirements and no hint which matter: lower `hub_degree` (default 25). Run `neighbors` on the components the findings name and read the `relations` field for each start artifact (`start_details[].relation_count` with `verbose=true`). Set the threshold so the components that should be listed in full stay at or below it and the ones that should be treated as hubs exceed it;
      - files reported as owned by no component, although a component covers them: add their folders to `code`;
      - tests or documentation that were not found: `tests`, `docs`.
   2. **Instruction** for agents in the repository's agent instructions (for example `AGENTS.md` or `CLAUDE.md`): when the MCP is to be used and how, for example `search` first when an issue names no IDs, or that the `repo` argument is the absolute path of the working folder.
   3. **Content of `why/`**: a behavior no requirement covers, a decision that is outdated or not marked as superseded, a component that realizes far more than it should, requirements missing from the component that owns a file. Name the artifact.
   4. **The way feedback is given:** many empty or identical entries. The fix is one entry per finished issue, and one for a batch of similar tasks, in the instructions for agents.
   5. **Nothing**: a single occurrence, or a cause that has not recurred.
5. **Present.** Start with two lines: the counts from steps 2 and 3, and whether the repository is a good fit at all. Then one block per outcome that has a recommendation, with the evidence (entry count, two short quotes) and the concrete change. List the praised things (`found_via_mcp`, `yes`) once, so that nobody removes what works.
6. **Apply** only what the user confirms, one outcome at a time. Edit `why/repository.yaml`, the agent instructions or the `why/` artifacts with the repository's own tools and rules, add nothing that the repository's validation would reject, and show the diff. If the validation rejects a key you set, say so and revert the change. Commit as the repository's own rules say; push only if they say so or the user asks.

## Rules

- No feedback entry leaves the machine. Never create or comment on an issue, send the feedback anywhere or quote entries in anything that is published (commits, files, pull requests); never copy entries of another repository into a change.
- A change contains only what belongs in the repository: relative paths, ids, commands. The texts of entries are written by agents and may contain paths, names, host names or secrets from outside the repository: describe the cause in your own words, and before committing search the diff for absolute paths, user, account and host names, email addresses and secrets.
- Do not change the server's configuration or the telemetry setting.
- One change per cause. Do not tune several values at once for one finding, so that the effect can be told apart.
