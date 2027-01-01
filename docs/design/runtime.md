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
reviewing -> complete                        /approve, or the host in the desktop application
executing or addressing -> consultation      /consult
consultation -> previous work state          /wait_for_consult
active work or review -> awaiting_human      /ask_human
awaiting_human -> previous state             /wait_for_answer
working or reviewing -> failed               retry, review-cycle, or dispatch limit
pending or working -> failed                 no Executor can be started, in the desktop application
failed -> reset                              MCP /reset
failed -> pending or addressing              the user starts it again, in the desktop application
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

## References in the Git repository

Ferrus keeps trees from being pruned with references under `refs/ferrus/`: the baseline of a task and the
project before a specification (`src/project/references.rs`), and a submission in review
(`src/repository_graph/source/worktree/git.rs`).

- All worktrees of a repository share its references, and each worktree can be a project with a `t-001` of
  its own. So the name of a reference has the project in it, or a digest of the project and the task. A name with
  the task alone let one project approve against the baseline of another.
- Older versions left the project out. Such a name is still read, but only where the present one does not exist, so
  that a task from before an update can end.

A snapshot of the files ignores the Git settings of the user, except one: `core.autocrlf=true`, the usual one on
Windows. Git makes worktrees and merges into the project with it. A snapshot with other line ends than those would
have a conflict in every line of a file that a task changes.

## Executor dispatch guard

HQ respawns a headless Executor that exits without submitting. `limits.max_executor_dispatches`
(default 6; `0` disables the guard) bounds respawns per work phase through the
`tasks.executor_dispatches` counter.

- Check the gate before setup and increment only after the session starts, so failed worktree or
  process setup does not consume the budget.
- Reset the counter when a fresh `/reject` starts an Addressing phase.

## Starting an Executor

An Executor gets a worktree with the files of the project, and then a process (`src/hq/context/dispatch.rs`).
The worktree takes some twenty commands of Git. That is about a second on macOS, and much longer where a
process starts slowly, as on Windows.

- HQ waits for the worktree. The bridge of the desktop application makes it beside its loop, one at a time,
  and starts the process in a later round of the scheduler.
- No round begins while a worktree is being made: an integration would change the files that are being copied.
- The preparation runs beside everything else, so it must not write what others read, such as `project.toml`
  in the data of the project.
- The bridge tries three times to start the Executor of a task. Others go first meanwhile. Then the task fails,
  with the words of Git in its reason, and the user can [start it again](#starting-a-failed-task-again). HQ
  cannot start a failed task again, so there the task stays and the error is shown.
- An error that holds for each task, such as a missing model, stops the queue of the bridge and fails no task.
- A folder in the place of a worktree that Git does not know as one is deleted, unless the task has a baseline.
  Git leaves such a folder on Windows when it cannot delete a file that a program has open. With a baseline an
  Executor may have worked there, so the folder stays and the user is told.

## Checks

HQ `/check` runs the configured commands directly and does not mutate task state; `--force` is kept for
compatibility and changes nothing. Task retry accounting belongs to the Executor's MCP `/check`.

## Reset

`reset` is terminal, not a requeue.

- HQ `/reset` force-resets resettable tasks after confirmation, pending and active ones included. It
  clears scoped task, answer, and consultation files, and preserves the selected spec and milestone.
- MCP `/reset` is valid only from Failed, marks the row Reset, and preserves artifacts.

## Accepting a submission without a review

HQ starts a Reviewer for each submission. The bridge of the desktop application does not: its host accepts
the submission, in `src/hq/context/acceptance.rs`.

- It claims the task as `host:ferrus:<process>:<task-id>` once the run of the Executor has ended, renews
  the claim, and integrates through the same path as `/approve`: three-way merge, checks in the
  canonical workspace, rollback.
- `SubmissionMisfit` is a merge conflict or a failed check. The Executor can correct either, so the task
  goes back through the path of `/reject`, with the report as its notes and within the review-cycle budget.
- Before that, the host merges the present files of the project into the worktree and makes them its
  baseline (`src/server/tools/approve/renewal.rs`). With the old baseline a conflict could not be
  corrected: both sides would still differ from it in the same places, also with the right text. The files
  are written first and the baseline after them, since a baseline that is ahead of its files would take
  changes of the project back.
- Conflicts stay in the files as the marks of Git, and the notes name those files. A submission that still
  has such marks goes back without an integration.
- No other task starts while a submission waits or is being integrated. A new worktree copies the files
  of the project, and these are neither complete nor certain before the last check. Tasks that already run
  go on.
- Any other failure is one of the host. The task fails with a reason in words, and no run is spent on it.
- The integration runs beside the scheduler, since checks take long. After a crash the task is still
  `reviewing`, and the next host claims it when the claim runs out.

## The review of a specification

A review compares the project before the first task of a specification with the project now. The parts are
in `src/project/spec_review.rs`, and the session in `src/nano/supervisor/review.rs`.

- The first integration for a specification keeps the canonical tree from just before it, as
  `refs/ferrus/projects/<project>/specs/<sha256 of the path>`. The references to the baselines of tasks do not
  serve: they are removed after an approval. This happens in the common approval path, so it holds for work
  done in HQ too.
- It is kept only if no other task has changed the project for the specification. A later tree would hide
  earlier work, and a review of a part must not look like one of the whole.
- Work from before trees were kept falls back to the `baseline_tree` in the `run_started` event of the task
  that was completed first, its last run. No reference holds that tree, so Git may have pruned it. Then
  there is no review, and `spec_review_blocker` says why.
- The diff is limited to the paths in the `PATCH.diff` of the completed tasks. Other changes in the project
  are not a part of the specification.
- Tasks may go on during a review. So the session takes the diff under the canonical approval lock: an
  integration that is not finished may still be rolled back. A call of `read_spec_changes` without an
  offset takes it anew, and offsets are for the diff that was taken last.
- The report, the ID of the correcting task, and the base tree are a `spec_reviewed` event in `ferrus.db`,
  which is the only copy. Project memory does not read it.
- The reviewer comments on lines. The host finds the place (`src/nano/supervisor/review/remarks.rs`) by the
  text of the line first and by its number second, in the diff that the session read. It never refuses a
  comment for its place: a model that miscounts would only miscount again. What has no place in the diff
  goes to the end of the report.
- The changes and the comments of a review are kept in `reviews/<run-id>/` beside `ferrus.db`, apart from the
  conversation, so that they outlive it. The patch there is for people: it has the files that the model only
  got listed, at its end.
- The host adds the comments to the correcting task, with their lines. A comment marked as a note is not
  added.
- The correcting task has a `spec_path` and no `milestone_id`. So it completes no milestone, but blocks the
  archive until it ends, and its patch belongs to the next review.
- The archive removes the kept tree. If the specification gets open milestones again, the next first task
  keeps a new one. Reviews from before the archive stay in the list, and do not count as the last review.

## Build output in a worktree

A new project often ignores nothing yet, and a build would add hundreds of megabytes to the snapshots,
the patch, and the integration. `src/build_output.rs` finds untracked directories that say what they are: a
valid `CACHEDIR.TAG`, `pyvenv.cfg`, `node_modules`, `__pycache__`.

- Nano's host adds them to the `.gitignore` of the worktree when a session starts, after a command, and
  before a submission is captured. The line is a change of the task like any other.
- A directory with another name, such as `dist`, may be source. It is left to the model.
- HQ does not copy such directories from the canonical workspace into a new worktree.
- An integration writes only the files that differ. Others keep their times and permissions.

## Starting a failed task again

`restart_failed_task` opens a new work phase for a failed task, in one transaction. Only a command of the
user does this, never HQ or an agent.

- Check retries, review cycles, and dispatches count from zero. The task goes to `addressing` if it was
  ever rejected, so `REVIEW.md` still applies, and otherwise to `pending`.
- The worktree and its baseline stay, so the next run goes on from the files that are there.
- The `task_restarted` event names the last run before it. Nano looks for a run to recover only among
  later ones: the journal and the usage of the failed phase are not taken over.
- It is refused while a run of the task has not ended, and while another task that is neither failed nor
  reset has the same milestone.

## Artifacts

- `.ferrus/TASK.md`, `.ferrus/SPEC_TEMPLATE.md`, and `.ferrus/CONSULT_TEMPLATE.md` are templates.
- Task intent lives in `.ferrus/tasks/<task-id>.md`.
- Execution artifacts live under `.ferrus/runs/<task-id>/`: `SUBMISSION.md`, `REVIEW.md`,
  `QUESTION.md`, `ANSWER.md`, `CONSULT_REQUEST.md`, `CONSULT_RESPONSE.md`, `PATCH.diff`, and
  `INTEGRATION_ERROR.md`. `COMMENTS.json` has what the user wrote about the changes in the desktop
  application; it changes no state.
- Check and agent session logs live under `.ferrus/logs/`.
- Do not write root runtime artifact mirrors.

## Specs and milestones

`project_runtime_state` stores the selected spec. Task rows store `spec_path` and `milestone_id`;
milestone display text is resolved from the spec Markdown by milestone `ID`. Keep milestone IDs stable
across title edits.
