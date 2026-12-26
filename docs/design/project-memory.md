# Project memory

The rules for changing project memory. The contract is in
[Project memory architecture](../project_memory/project-memory-architecture.md).

## Boundary

Project memory is independently revisioned derived state in `project-memory.db`.

- The default sources are tracked specification structure, approved Outcome content, sanitized archive
  manifest metadata, and read-only terminal task, run, and check provenance.
- Never import raw task, submission, review, patch, log, question, answer, consultation, or
  integration-error bodies through the default adapters.
- Indexing must not mutate `ferrus.db`, specifications, archives, or repository graph publications.

## Repository links

- Keep repository cross-links in immutable link sets, addressed by both memory revision and repository
  snapshot. Do not make repository state an implicit input to `memory_revision_id`.
- Resolve only tracked and archive paths, explicit `path:` or `symbol:` references, and authorized task
  snapshot origins.
- Retain prior exact targets as stale after refactors, and keep never-matched or ambiguous references
  unresolved.
- Never promote similarity-only links to authoritative.

The tools that read memory are in [MCP tools](mcp-tools.md#project-context).
