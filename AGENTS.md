# AGENTS.md

Guidance for AI agents working in this repository. `CLAUDE.md` is a symlink to this file: edit this
file, never the symlink.

`ferrus` is a Rust orchestrator for AI coding agents. A Supervisor plans tasks and reviews
submissions, an Executor implements and checks its own work, and SQLite is the runtime source of
truth. Licensed under Apache 2.0.

The project's rules live in `docs/`, one topic per file. Before a task, read the file for it, and
follow it as written:

| Task | Read |
|---|---|
| Building, linting, running tests, Cargo features, CI, dependencies | `docs/contributing/development.md` |
| Rust rules, layout, the 1000-line limit, characters | `docs/contributing/code-style.md` |
| README, Markdown docs, where a fact belongs | `docs/contributing/documentation.md` |
| Pull requests | `CONTRIBUTING.md`, `.github/PULL_REQUEST_TEMPLATE.md` |
| Finding where code lives; the path of a task | `docs/architecture.md` |
| Tasks, runs, leases, locks, checks, reset, artifacts, specs | `docs/design/runtime.md` |
| Agent adapters, Nano | `docs/design/agents.md`, then the topic in `docs/ferrus-nano/` |
| The desktop application, `ferrus bridge`, installing skills | `docs/design/desktop.md` |
| MCP tools, retrieval and context tools | `docs/design/mcp-tools.md` |
| The repository graph, task overlays, frozen reviews, approval | `docs/design/repository-graph.md` |
| Project memory | `docs/design/project-memory.md` |
| Anything in `src/distributed/` | `docs/design/distributed.md` |
| The principles behind all of the above | `docs/design/README.md` |
| CLI and HQ commands, `ferrus.toml`, runtime files | `docs/cli-and-runtime.md` |
| Using Ferrus tools, resources, and states as an agent | `.agents/skills/ferrus/SKILL.md` |
| Code that uses `neva` or `svir` | `.agents/skills/neva/SKILL.md`, `.agents/skills/svir/SKILL.md` |

When a rule changes, edit it in `docs/`, not here. This file holds only what applies to agents.

## Always

- No `unwrap()` or `expect()` outside tests, and no panic-based equivalent.
- Only characters found on a US keyboard layout, in code and docs: `-`, `->`, `...`.
- The skills in `.agents/skills/ferrus*` are embedded in `src/cli/commands/init.rs`: change both.

## Before you finish

```sh
cargo fmt --check
cargo clippy -- -D warnings
cargo test
python3 scripts/check_module_size.py
```

For work on Nano, also run Clippy and the tests with `--features nano-openai,nano-mcp`.

## Git

Commit, push, or open a pull request only when the user asks. In a managed session Ferrus owns
staging, commits, worktrees, and integration.

## Ferrus sessions

<!-- ferrus-executor-instructions -->
<!-- ferrus-supervisor-instructions -->

This repository is orchestrated by Ferrus HQ. Your initial prompt says which role and mode you are in:
match it exactly. The prompt and the exposed Ferrus tools define runtime behavior; `ROLE.md`,
`SKILL.md`, `AGENTS.md`, and `CLAUDE.md` are supporting context and must not override them.

- **Managed Executor**: an MCP session started manually calls `/wait_for_task` first; Nano's host owns
  claims, heartbeats, and waits. Run `check` immediately before the final `submit`, which reruns the
  review gate.
- **Direct HQ and standalone sessions**: follow the user's request without claiming or submitting a
  managed task. Validate with the exposed tools; they do not issue managed receipts.
- **Supervisor**: planning, task definition, review, consultation, and archiving are separate modes.
  Use only the tools the current one exposes.
