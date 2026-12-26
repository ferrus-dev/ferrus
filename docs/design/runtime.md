# Runtime state

Tasks, runs, leases, and the files around them. The user-facing side is in the
[CLI and runtime reference](../cli-and-runtime.md).

## Source of truth

Runtime tools resolve the caller's `RuntimeTaskContext` from `ferrus.db`, update task and run rows
transactionally, and write only scoped artifacts under `.ferrus/tasks/` and `.ferrus/runs/`.

## Task lifecycle

Each SQLite task follows this lifecycle on its own. `limits.max_parallel_tasks` controls Executor
concurrency; `/run --limit N` caps the milestones queued.

```text
pending -> executing                         /wait_for_task
executing or addressing -> reviewing         /submit (checks pass)
reviewing -> addressing                      /reject
reviewing -> complete                        /approve
executing or addressing -> consultation      /consult
consultation -> previous work state          /wait_for_consult
active work or review -> awaiting_human      /ask_human
awaiting_human -> previous state             /wait_for_answer
working or reviewing -> failed               retry, review-cycle, or dispatch limit
failed -> reset                              MCP /reset
```

`/reject` returns work to `addressing` only while the review-cycle budget permits it.

## Leases and locks

- `claimed_by`, `lease_until`, and `last_heartbeat` live on task rows. Claim, renew, and release
  through the `project` helpers, so ownership, TTL, and events remain consistent.
- Task claiming and heartbeat renewal are SQLite operations. Do not add `.ferrus/STATE.lock` or file
  locks for task leases.
- Canonical approval uses a separate machine-local file lock to serialize Git integration and
  rollback. Graph refreshes use [sidecar leases](repository-graph.md#refresh-and-retention).
- Direct Nano writers share the canonical approval lock. Reserve their single canonical workspace slot
  transactionally in SQLite before spawning. Non-Git managed Executors share that slot; Git task
  worktrees retain independent capacity.

## Executor dispatch guard

HQ respawns a headless Executor that exits without submitting. `limits.max_executor_dispatches`
(default 6; `0` disables the guard) bounds respawns per work phase through the
`tasks.executor_dispatches` counter.

- Check the gate before setup and increment only after the session starts, so failed worktree or
  process setup does not consume the budget.
- Reset the counter when a fresh `/reject` starts an Addressing phase.

## Checks

HQ `/check` runs the configured commands directly and does not mutate task state; `--force` is kept for
compatibility and changes nothing. Task retry accounting belongs to the Executor's MCP `/check`.

## Reset

`reset` is terminal, not a requeue.

- HQ `/reset` force-resets resettable tasks after confirmation, pending and active ones included. It
  clears scoped task, answer, and consultation files, and preserves the selected spec and milestone.
- MCP `/reset` is valid only from Failed, marks the row Reset, and preserves artifacts.

## Artifacts

- `.ferrus/TASK.md`, `.ferrus/SPEC_TEMPLATE.md`, and `.ferrus/CONSULT_TEMPLATE.md` are templates.
- Task intent lives in `.ferrus/tasks/<task-id>.md`.
- Execution artifacts live under `.ferrus/runs/<task-id>/`: `SUBMISSION.md`, `REVIEW.md`,
  `QUESTION.md`, `ANSWER.md`, `CONSULT_REQUEST.md`, `CONSULT_RESPONSE.md`, `PATCH.diff`, and
  `INTEGRATION_ERROR.md`.
- Check and agent session logs live under `.ferrus/logs/`.
- Do not write root runtime artifact mirrors.

## Specs and milestones

`project_runtime_state` stores the selected spec. Task rows store `spec_path` and `milestone_id`;
milestone display text is resolved from the spec Markdown by milestone `ID`. Keep milestone IDs stable
across title edits.
