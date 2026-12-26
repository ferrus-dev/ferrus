# Repository graph

The rules for changing the graph. The identities and contracts are in
[Repository graph architecture](../repository_graph/repository-graph-architecture.md).

## Boundary

The optional graph is derived machine-local state in `repo-graph.db`, separate from orchestration state
in `ferrus.db`.

- Keep backend-neutral identities, requests, responses, and ports under `src/repository_graph/`.
- Keep project-local path, config, sidecar, freshness, and verified-content adaptation in
  `src/repository_graph_runtime.rs`.
- Core config loading must remain lenient toward graph settings. Graph operations validate
  `[repository_graph]` strictly, and only when invoked.

## Task overlays

Managed Executor worktrees query a task-owned publication, composed from the pinned baseline and the
last successful changed-file overlay refresh.

- `/check` and the final submit gate refresh that overlay best-effort. Graph failures must not change
  the task or run lifecycle.
- Reuse baseline fragments for unchanged files, remove deleted-path facts, and return explicit baseline
  and overlay identities.

## Frozen reviews

Submit atomically stores a best-effort frozen graph snapshot plus an immutable Git tree with the
Reviewing handoff.

- Keep the submitted tree reachable with a task-scoped Git ref. Clean up the ref if the submission is
  abandoned, and release it only when the frozen view is no longer needed.
- Rejection resumes a mutable task successor without rewriting the frozen review run.
- Never fall back to canonical for an invalid task binding or a missing reviewer freeze.

| Session | View |
|---|---|
| Taskless | Canonical |
| Executor | Mutable task view |
| Consultant | The attached task view and Executor workspace |
| Reviewer | Frozen run view |

## Approval

- Compare actual canonical manifests around integration and rollback. Record only the post-operation
  source identity, and only when canonical content changed; a clean rollback must not record the
  proposed patch as integrated.
- Await the incremental canonical refresh after releasing the approval lock, and preserve the last
  publication on failure.
- Never couple graph outcomes to task status, leases, retries, or review cycles.

## Refresh and retention

- Coordinate refreshes with repository-scoped and view-scoped sidecar leases, never path or PID
  ownership. Renew active refresh leases for the full build.
- Protect baseline and materialized snapshots referenced by non-terminal tasks or runs, and every
  published canonical view, before collecting completed-task publications, unreferenced snapshots,
  orphan fragments, or old failed builds.
- Recovery may mark only unfinished graph builds failed. It must not mutate orchestration lifecycle
  state.
