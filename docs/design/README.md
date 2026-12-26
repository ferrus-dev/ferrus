# Design

The rules each part of Ferrus keeps. Read the topic before changing it, and update the file in the
same pull request as the code that changes a rule. Where the code lives is in
[Architecture](../architecture.md).

| Topic | Covers |
|---|---|
| [Runtime state](runtime.md) | SQLite, the task lifecycle, leases and locks, the dispatch guard, artifacts, checks, reset |
| [Agents](agents.md) | Agent adapters, Nano's boundaries, configuration files |
| [Desktop](desktop.md) | The window, `ferrus bridge`, its protocol and authority |
| [MCP tools](mcp-tools.md) | Registering tools, the read-only retrieval and context tools |
| [Repository graph](repository-graph.md) | The graph boundary, task overlays, frozen reviews, refresh and retention |
| [Project memory](project-memory.md) | Memory sources, repository links, federation |
| [Distributed indexing](distributed.md) | Remote identity, workers, publication, APIs, deletion |

## Principles

- **SQLite is the runtime source of truth.** Markdown artifacts are for people and agents to read;
  they are not a mirrored state machine.
- **Local first.** Local paths never depend on remote types and never start a network client.
- **Derived state is separate and rebuildable.** The graph and project memory have their own
  databases. A failure there never changes a task or a run.
- **Unknown is not absent.** A missing graph relationship or an unavailable index is reported as such.
