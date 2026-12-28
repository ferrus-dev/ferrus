# Agents

How Ferrus launches agents, and what Nano may do. Limitations of each backend are in
[Agent adapters](../cli-and-runtime.md#agent-adapters).

## Adapters

- Keep backend-specific CLI behavior inside `src/agents/{claude,codex,qwen,opencode,goose}`. Shared
  orchestration depends on the `SupervisorAgent` and `ExecutorAgent` traits, not on a concrete CLI.
- A new agent needs both role adapters, model normalization, headless prompt transport where needed,
  version and config behavior, registration wiring, and focused tests.
- `opencode` is experimental. It binds a project to one working directory by Git root commit, so it is
  reliable only for the Supervisor and Reviewer roles.
- Claude Code's role-scoped MCP configuration is stored in `.claude/mcp-supervisor.json` and
  `.claude/mcp-executor.json`; its permissions are stored in `.claude/settings.local.json`.

## Nano

Nano supports managed Executors, taskless Supervisor authoring, task-scoped Reviewer and Consultant
profiles, and direct HQ workspace conversations. Its runtime and adapters stay under `src/nano/`.

- Taskless authoring requires confirmation in the host UI. Review and consultation reuse Ferrus
  operations and stop after a confirmed decision.
- Supervisor profiles expose no shell, raw writes, or external MCP tools. See the
  [Supervisor contract](../ferrus-nano/ferrus-nano-supervisor.md) and the
  [review contract](../ferrus-nano/ferrus-nano-review.md).
- Direct conversations are offered the skills in `.agents/skills` by name and description, and read one
  with `load_instructions`. Managed runs keep the instruction documents their profile selects.
- `ferrus-nano` is a separate trusted-local host, headless or interactive: no registration, task lease,
  or `ferrus.db`. It shares the core tools and contracts; its completion is separate from submit.
- Keep svir request and stream types inside `src/nano/providers/`. One client (`providers/client.rs`) serves all
  APIs; what an API wants back of its own answers is in `client/history.rs`. The Engine owns retries, budgets,
  tool effects, and journal contracts. Preserve typed non-secret transport diagnostics and the existing
  continuation format; see the [provider contract](../ferrus-nano/ferrus-nano-provider.md).

The [Nano architecture](../ferrus-nano/ferrus-nano-architecture.md) has the full design.
