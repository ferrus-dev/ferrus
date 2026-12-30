# Architecture

What Ferrus is made of, the path of a task, and where the code lives. The rules each part keeps are
in [Design](design/README.md).

Ferrus drives a Supervisor-Executor workflow: the Supervisor plans tasks and reviews submissions, the
Executor implements and checks its own work. SQLite is the runtime source of truth. Agents coordinate
through native tools or MCP.

## Binaries and crates

One package builds a library and two binaries:

| Target | What it is |
|---|---|
| `ferrus` (`src/main.rs`) | HQ, the CLI, and the MCP server, with everything that touches `ferrus.db` |
| `ferrus-nano` (`src/nano/main.rs`) | The standalone Nano host; no registration, task lease, or `ferrus.db` |
| Library (`src/lib.rs`) | The repository graph, project memory, the distributed contracts, standalone Nano, and the desktop protocol |

`desktop/` is a package of its own: the [desktop application](desktop.md), a GPUI window that runs
`ferrus bridge` for each open project.

## The path of a task

1. `ferrus` without arguments opens HQ (`src/hq/`). `/task` starts a Supervisor, which calls
   `enqueue_task`; the task becomes a `pending` row and `.ferrus/tasks/<task-id>.md`.
2. The HQ scheduler prepares a workspace, a Git worktree where there is one
   (`src/hq/workspace.rs`), and starts an Executor through its adapter (`src/agents/`, or
   `src/nano/`).
3. The Executor claims the task, works, runs `check`, and calls `submit`. The final gate reruns the
   checks and moves the task to `reviewing`.
4. HQ starts a Reviewer on the frozen submission. `approve` integrates the change into the canonical
   workspace; `reject` returns the task to an Executor with notes.
   In the desktop application nobody reviews a task: the host integrates it with the same checks
   (`src/hq/context/acceptance.rs`).

An external agent reaches these operations through `ferrus serve` (`src/server/`); Nano calls them
natively. The states and transitions are in [Runtime state](design/runtime.md#task-lifecycle).

## Where things live

| Path | What |
|---|---|
| `src/cli/` | The clap entry and the command implementations; the agent skill templates in `commands/init.rs` |
| `src/config/` | `ferrus.toml`, and Claude MCP isolation in `claude.rs` |
| `src/hq/` | The scheduler, TUI, slash commands, agent manager, and Executor worktrees |
| `src/bridge.rs`, `src/hq/bridge/` | The desktop protocol, and `ferrus bridge`, which serves it over the HQ scheduler |
| `src/skills.rs`, `src/skills/` | Installing, updating, and removing the skills of a project |
| `src/server/` | The MCP server: tools, resources, prompts |
| `src/project.rs`, `src/project/` | `ferrus.db`: schema, tasks, claims, runs, the project registry, graph bindings |
| `src/state/` | Scoped human-readable artifacts |
| `src/runtime_status.rs`, `src/runtime_table.rs` | Task lifecycle states; tables for the CLI and HQ |
| `src/specs.rs`, `src/templates.rs` | Spec and milestone parsing; embedded artifact templates |
| `src/checks/` | The configured check runner |
| `src/agents/` | Launchers and configuration for external agents |
| `src/comments.rs` | Comments on lines of a change or a file: keeping, placing, and quoting them |
| `src/lsp.rs`, `src/lsp/` | The client for language servers: finding, starting, and speaking to them |
| `src/build_output.rs` | Build output that Git does not ignore, kept out of tasks |
| `src/agent_id.rs` | Stable agent IDs and MCP server names |
| `src/nano/` | The native runtime: engine, providers, managed and HQ adapters, the standalone host |
| `src/repository_graph/` | Graph contracts and the local backend |
| `src/repository_graph_runtime.rs` | The project-local graph adapter for the CLI and MCP |
| `src/project_memory/` | Memory contracts and the local ingestion backend |
| `src/project_memory_runtime.rs` | The project-local memory and federation adapter for the CLI and MCP |
| `src/distributed/` | Vendor-neutral remote identity, protocol, storage, and security contracts |
| `src/sqlite_deadline.rs` | A SQLite connection that interrupts statements at a deadline |
| `src/shared/` | Conversation rendering, input editing, terminal lifecycle |
| `src/platform/` | OS-specific process and lifecycle helpers |
| `src/legacy_state.rs` | Import of the legacy `STATE.json` |

`desktop/src/` has the window: `app.rs` and `workspace.rs` for its frame, a file for each page, `usage.rs` for
the statistics on two of them, `patch.rs` for changes of any origin, `comments.rs` and `edit.rs` for the
comments and the editor on the pages with changes and files, `assist.rs` and `assist/` for what a language
server and a model for suggestions say in that editor, `indent.rs` for how it indents, `found.rs` for the places
of a name, `settings.rs` and `settings/` for the settings, `chats.rs` for the conversations in the sidebar,
`project.rs` and `link.rs` for the connection to the bridge, and `theme.rs` for the look.

`tests/` holds the integration tests and evaluation fixtures, `benches/` the graph benchmark,
`examples/` the graph evaluation, and `scripts/` the repository checks.

The files Ferrus writes at run time are listed in
[Runtime files](cli-and-runtime.md#runtime-files).
