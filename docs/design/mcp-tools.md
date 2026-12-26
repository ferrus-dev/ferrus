# MCP tools

## Registering a tool

A tool file in `src/server/tools/` exposes `pub const DESCRIPTION: &str`, optionally
`pub const INPUT_SCHEMA: &str`, and `pub async fn handler(...)`. Register it by hand with
`app.map_tool()` in `src/server/mod.rs`; do not add macros for tool registration.

Visibility depends on the session, not only on the role. The
[runtime reference](../cli-and-runtime.md#cli-commands) says which session sees what.

## Repository retrieval

`repository_graph_status`, `repository_search`, and `repository_context` are read-only and visible to
both roles.

- They require no task lease and must not mutate tasks, runs, events, or either database.
- Do not inject graph output into task or review prompts.
- Structural responses omit source bodies. Requested snippets must pass the snapshot-aware,
  hash-verified content boundary.
- Treat a missing relationship as unknown, not absent.

The contract is in [Repository graph retrieval](../repository_graph/repository-graph-retrieval.md).

## Project context

`project_memory_status`, `project_context_search`, and `project_context` are read-only and visible to
both roles.

- Federated requests must supply an explicit `repository`, `memory`, or `all` domain.
- They must not build either sidecar, author outcomes, change source policy, or mutate orchestration
  state.
- Report repository snapshot and memory revision freshness independently. Cross domains only through
  evidence-backed links for those exact revisions.

Spec archive is the only approved Outcome authoring workflow. Refresh memory best-effort after the
archive commit, and never turn a refresh failure into an archive failure.
