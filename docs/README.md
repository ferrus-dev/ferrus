# Ferrus documentation

## Using Ferrus

- [Installation](installation.md): install scripts, component selection, the desktop application, Cargo
  features, build profiles.
- [CLI, HQ, configuration, and runtime reference](cli-and-runtime.md): every command, the
  `ferrus.toml` settings, agent adapters, runtime files.
- [Desktop application](desktop.md): projects, chats, and tasks with Nano in a window.
- Nano, the native agent: [setup and launch](ferrus-nano/ferrus-nano-launch.md),
  [conversations in HQ](ferrus-nano/ferrus-nano-interactive.md),
  [standalone](ferrus-nano/ferrus-nano-standalone.md),
  [Supervisor authoring](ferrus-nano/ferrus-nano-supervisor.md),
  [review and consultation](ferrus-nano/ferrus-nano-review.md),
  [provider settings](ferrus-nano/ferrus-nano-provider.md),
  [external MCP tools](ferrus-nano/ferrus-nano-mcp.md).
- [Project memory](project_memory/project-memory.md): build, inspect, and query it.
- [Roadmap and milestones](milestones.md).

## Working on Ferrus

- [Contributing](../CONTRIBUTING.md): what to contribute, the CLA, pull requests, issues.
- [Development](contributing/development.md): build, lint, and test commands, Cargo features, what
  CI runs, dependencies.
- [Code style](contributing/code-style.md): lints, layout, module size, characters.
- [Documentation](contributing/documentation.md): where each kind of documentation lives.
- [Architecture](architecture.md): the binaries, the path of a task, where the code lives.
- [Design](design/README.md): the rules each part of Ferrus keeps, one file per topic.

## Contracts and measurements

- Repository graph: [architecture](repository_graph/repository-graph-architecture.md),
  [retrieval](repository_graph/repository-graph-retrieval.md),
  [benchmarks](repository_graph/repository-graph-benchmarks.md),
  [evaluation](repository_graph/repository-graph-evaluations.md),
  [semantic retrieval](repository_graph/semantic-retrieval.md).
- Project memory: [architecture](project_memory/project-memory-architecture.md),
  [evaluation](project_memory/project-memory-evaluations.md).
- [Distributed indexing](repository_graph/distributed-indexing-architecture.md).
- Nano internals: [architecture](ferrus-nano/ferrus-nano-architecture.md),
  [sessions and journal](ferrus-nano/ferrus-nano-sessions.md),
  [managed lifecycle](ferrus-nano/ferrus-nano-lifecycle.md),
  [workspace tools](ferrus-nano/ferrus-nano-workspace.md),
  [commands](ferrus-nano/ferrus-nano-commands.md),
  [context](ferrus-nano/ferrus-nano-context.md),
  [working set](ferrus-nano/ferrus-nano-working-set.md),
  [compaction](ferrus-nano/ferrus-nano-compaction.md),
  [evaluation](ferrus-nano/ferrus-nano-evaluation.md).
- [Binary size](binary-size.md).
- [Feature specifications](specs/).
