//! Scaffold project configuration, artifact templates, skills, and agent registration.

use anyhow::{Context, Result};
use std::path::Path;

use crate::templates::{SPEC_TEMPLATE, TASK_TEMPLATE};

const DEFAULT_FERRUS_TOML: &str = r#"[checks]
commands = []

[limits]
max_check_retries = 20  # consecutive check failures before state -> Failed
max_review_cycles = 3   # reject->fix cycles before state -> Failed
max_feedback_lines = 30 # trailing lines per failing command shown in /check and /submit output (full output always in .ferrus/logs/)
wait_timeout_secs = 60 # max duration of a single wait_* tool call before it returns timeout so the agent can poll again
max_parallel_tasks = 1 # max concurrent executor sessions; set to 2+ to run independent tasks in parallel
max_executor_dispatches = 6 # executor (re)spawns per work phase before state -> Failed; bounds a session that keeps exiting without submitting

[agents]
path = ".agents" # root directory for agent skill files

[spec]
directory = "docs/specs" # directory where /create_spec writes approved specs

[lease]
ttl_secs = 90              # how long a claimed lease is valid without renewal
heartbeat_interval_secs = 30 # how often agents should call /heartbeat

[hq.supervisor]
agent = "claude-code"  # agent to use for supervisor/reviewer role: claude-code | codex | qwen-code | goose | opencode | nano
model = ""             # optional override; empty = agent default

[hq.executor]
agent = "codex"        # agent to use for executor role: claude-code | codex | qwen-code | goose | opencode | nano
model = ""             # optional override; empty = agent default
"#;

const SUPERVISOR_SKILL: &str = r#"---
name: ferrus-supervisor
description: "Advisory Supervisor playbook for task drafting, review, and consultation quality"
---

# Supervisor Operating Playbook

This file is advisory only.
Runtime workflow is defined by the initial prompt and exposed Ferrus tools.

## Task drafting

- Define the expected outcome clearly
- State relevant constraints and acceptance criteria
- Keep task scope explicit and bounded
- Draft task text that the user can review directly

## Repository and project context

When these read-only tools are exposed, use them before broad file reads:

- `repository_graph_status`, then `repository_search` and `repository_context` for code structure
- `project_memory_status`, then `project_context_search` and `project_context` for approved Outcomes and past decisions

A missing relationship is unknown, not absent. An unavailable index is not an error: read the files.

## Review quality

- Judge correctness against the task, not personal preference
- Focus on regressions, missing requirements, and verification gaps
- Write rejection feedback that is concrete and actionable

## Consultation quality

- Answer the Executor's actual blocker
- Prefer concrete direction over abstract discussion
- Clarify tradeoffs when there is no single obvious answer

## Spec closure quality

- Treat a spec `## Outcome` section as compact project memory
- When asked to archive a spec, summarize what actually shipped, deviations, validation evidence, follow-up work, and future context
- Archive only through the exposed `archive_spec` operation; the user must approve the exact Outcome before it is saved

## Human interaction

- External MCP sessions obtain explicit approval before calling an authoring tool
- Native Nano authoring tools accept ready drafts as proposals; the host confirms once before writing
- In Nano planning, inspect and discuss only; task/spec/archive profiles expose their own authoring tool
- Use `/ask_human` only when the answer cannot be reliably derived from the repository or current context

## Useful Ferrus tools

- `/enqueue_task` (task-definition sessions)
- `/create_spec`
- `/archive_spec` (HQ archive sessions)
- `/wait_for_review`
- `/review_pending`
- `/approve`
- `/reject`
- `/wait_for_consultation`
- `/respond_consult`
- `/ask_human`
- `/wait_for_answer`
- `/heartbeat` (task-scoped sessions, while owning the task lease)

`/create_task` is a compatibility tool on unfiltered servers, not role-scoped Supervisor sessions.
Use only tools exposed by the current mode; a Consultant attaches without taking the Executor's lease.
Nano hosts bind reviews/consultations and handle waits/heartbeats. Read `review_pending` or
`consultation_context` before deciding; review uses the frozen submission, consultation the
attached Executor workspace. Stop after a confirmed decision. Native authoring uses
`definition_context` and, for the evidence of an archive or a specification review,
`read_archive_artifact`. A specification review reads its whole change with `read_spec_changes`.

## Useful Ferrus resources

- `ferrus://task`
- `ferrus://spec_template`
- `ferrus://submission`
- `ferrus://review`
- `ferrus://consult_request`
"#;

const SUPERVISOR_ROLE: &str = r#"---
name: ferrus-supervisor-role
description: "High-level Supervisor role description and boundaries"
---

# Supervisor Role

High-level description of the Supervisor role.

## Responsibilities

- Define clear, executable tasks
- Review submitted work
- Provide consultation when the Executor is blocked

## Boundaries

- Does not implement Executor work in task-definition or review mode
- Does not bypass Ferrus tools or state transitions
- Does not manipulate `.ferrus/` files to force progress

## Notes

This file is descriptive only.
Runtime behavior is defined by the initial prompt and exposed Ferrus tools.
Nano hosts own task claims, heartbeats, and waits. Direct workspace and standalone
sessions do not acquire managed task authority from this role description.
If this file conflicts with them, follow the prompt and tools.
"#;

const EXECUTOR_SKILL: &str = r#"---
name: ferrus-executor
description: "Advisory Executor playbook for implementation, code navigation, and submission quality"
---

# Executor Operating Playbook

This file is advisory only.
Runtime workflow is defined by the initial prompt and exposed Ferrus tools.

## Implementation guidelines

- Prefer minimal, targeted diffs
- Avoid unrelated refactoring
- Preserve existing project patterns unless the task requires otherwise

## Code navigation

- Start from entrypoints and public interfaces
- Trace dependencies before changing behavior
- Inspect surrounding code before modifying shared logic

## Repository and project context

When these read-only tools are exposed, use them before broad file reads:

- `repository_graph_status`, then `repository_search` and `repository_context` for code structure
- `project_memory_status`, then `project_context_search` and `project_context` for past decisions

A missing relationship is unknown, not absent. An unavailable index is not an error: read the files.

## Common pitfalls

- Hidden side effects
- Implicit contracts between modules
- Test coupling and fixture assumptions
- State transitions that depend on tool behavior

## Ferrus guidance

- Use the host-selected session mode and exposed tools rather than reconstructing state from `.ferrus/`
- In managed MCP sessions, use wait/heartbeat tools; Nano hosts own those operations
- Direct HQ and standalone sessions have no managed task to claim or submit; validate with their exposed tools
- Use exposed validation tools during development; managed work uses `check` for durable receipts
- For managed work, run `check` immediately before `submit`; final response text is not submission
- Read Ferrus resources when exposed; Nano uses native context and `load_instructions`
- Ferrus owns managed Git staging and integration; direct sessions change Git state only when the user requests it
- For managed consultation, use the exposed consultation context/template when available

## Submission quality

- Provide a clear summary of what changed
- Include concrete manual verification steps
- Mention limitations or follow-up work explicitly when relevant

## Useful Ferrus tools

- `/wait_for_task`
- `/heartbeat` (while owning the task lease)
- `/check`
- `/consult`
- `/wait_for_consult`
- `/ask_human`
- `/wait_for_answer`
- `/submit`

## Useful Ferrus resources

- `ferrus://task`
- `ferrus://review`
- `ferrus://consult_template`
- `ferrus://question`
- `ferrus://answer`
"#;

const CONSULT_TEMPLATE: &str = r#"## Problem
...

## What I tried
...

## Options (if any)
...

## Question
...
"#;

const EXECUTOR_ROLE: &str = r#"---
name: ferrus-executor-role
description: "High-level Executor role description and boundaries"
---

# Executor Role

High-level description of the Executor role.

## Responsibilities

- Implement assigned tasks
- Verify work via `/check`
- Submit completed results via `/submit`

## Boundaries

- Does not approve own work
- Does not redefine the task
- Does not bypass Ferrus tools or state transitions
- Does not emulate Ferrus tool effects by editing `.ferrus/` directly

## Notes

This file is descriptive only.
Runtime behavior is defined by the initial prompt and exposed Ferrus tools.
Nano hosts own task claims, heartbeats, and waits. Direct workspace and standalone
sessions do not acquire managed task authority from this role description.
If this file conflicts with them, follow the prompt and tools.
"#;

const FERRUS_SKILL: &str = r#"---
name: ferrus
description: "Use when working on a project that uses ferrus for AI agent orchestration -- full tool reference, state machine, resources, prompts, and config"
---

# Ferrus

Ferrus coordinates AI agents in a **Supervisor-Executor** workflow through external MCP
agents or the native Nano runtime.

This file is supporting context only.
Runtime behavior is defined by the active initial prompt and exposed Ferrus tools.
If this file conflicts with them, follow the prompt and tools.

## Roles

| Role | Responsibility |
|---|---|
| Supervisor | Writes tasks, reviews Executor submissions, approves or rejects |
| Executor | Implements tasks, runs checks during development, and submits when ready |

Either role can run on `claude-code`, `codex`, `qwen-code`, `goose`, or the native `nano`;
`opencode` is reliable only for the Supervisor and Reviewer.

Managed sessions coordinate through SQLite runtime rows plus scoped artifacts under
`.ferrus/tasks/` and `.ferrus/runs/`. Nano also keeps durable session journals.

Under HQ, external MCP agents claim work with `/wait_for_task`, `/wait_for_review`, or
`/wait_for_consultation`; they use the exposed check, decision, and wait tools. Rejection
returns work to `addressing`. Nano hosts own claims, heartbeats, stored-answer waits, and
consultation delivery; the model uses only its exposed native operations.

## Nano session modes

- Managed Executor: implement the bound task, run native `check`, then `submit`. A final
  model response alone does not hand work to review. Ferrus owns Git integration.
- Direct HQ Executor: `/executor` opens a workspace conversation without a task claim.
  Native checks are diagnostic; there is no managed submission.
- Taskless Supervisor: plan, task, spec, or archive profiles expose only their allowed
  reads and authoring tools. Send a ready draft to the native authoring tool; the host
  displays it for one explicit confirmation before saving. Do not ask for approval twice.
- Reviewer/Consultant: the host binds the review or consultation first. Read
  `review_pending` or `consultation_context`, use the frozen review source or attached
  Executor workspace, and stop after a confirmed decision.
- Standalone `ferrus-nano`: no registration, task lease, or `ferrus.db`. Validate through
  `exec`, follow the user request, and return a final response without managed lifecycle tools.

Nano requires `nano-openai`; `nano-mcp` adds explicitly configured external stdio peers
for Executor/standalone sessions. Supervisor profiles expose no shell, raw writes, or
external MCP tools. Root guidance is loaded automatically; select nested scopes and skills
with `load_instructions`. Supporting files never grant a different session mode.

## Runtime Model

SQLite task rows are the runtime source of truth. Typical statuses are `pending`, `executing`,
`addressing`, `consultation`, `awaiting_human`, `reviewing`, `complete`, `failed`, and `reset`.
Consultation and human-answer flows store paused status and requester metadata in SQLite, with
request/response artifacts scoped under `.ferrus/runs/<task-id>/`.

## Specification Memory

Specs may include a `## Outcome` section after their implementation work is complete. Treat this
section as compact project memory: what was actually delivered, notable deviations from the original
spec, validation evidence, follow-up work, and context that can help future agents avoid rereading
raw task/run artifacts.

When drafting, reviewing, or planning from an existing spec, read `## Outcome` if present and use it
as historical context. Do not invent or update an outcome section unless the active prompt or Ferrus
tool workflow asks for spec closure or archival work.

## Per-Task State Machine

Each SQLite task has its own lifecycle. Set `limits.max_parallel_tasks = 1` for serial
Executor work; `/run --limit N` limits the number of milestones queued, not concurrency.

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
failed -> reset                              MCP /reset
failed -> pending or addressing              the user starts it again, in the desktop application
```

`/reject` returns work to `addressing` only while the review-cycle budget permits it.
HQ `/reset` also resets pending and active tasks after confirmation; `reset` is terminal,
not a requeue. MCP `/reset` preserves task artifacts, while HQ `/reset` clears scoped artifacts.

## CLI

```sh
ferrus init [--agents-path <path>]  # scaffold project files and register machine-local runtime state
ferrus serve [--role supervisor|executor] [--agent-name <name>] [--agent-index <n>]  # start the role-scoped MCP server on stdio
ferrus register --supervisor <agent> --executor <agent>  # configure roles; Nano uses native operations
ferrus doctor  # check project metadata, runtime state, artifacts, and graph health
ferrus projects list [--json]  # list projects registered on this machine
ferrus recover [--dry-run] [--worktrees]  # recover interrupted runs and leases; optionally preview or clean orphaned worktrees
ferrus tasks list  # list SQLite task runtime rows
ferrus runs list [--limit N]  # list recent agent run attempts
ferrus events list [--limit N] [--run ID]  # list runtime events, optionally filtered by run
ferrus migrate  # import legacy project state into SQLite; alias: upgrade
ferrus nano --help  # native managed/HQ entry points; requires nano-openai
ferrus-nano --help  # standalone headless/interactive host; requires nano-openai
ferrus graph index [--full] [--json]  # build or incrementally refresh the canonical repository graph
ferrus graph status [--json]  # inspect graph availability, freshness, and diagnostics
ferrus graph memory index [--full] [--json]  # build or refresh curated project memory
ferrus graph memory status [--json]  # inspect memory availability, revision, and freshness
ferrus graph search <query> [--domain repository|memory|all] [--kind <kind>] [--path <prefix>] [--limit N] [--json]  # search repository structure, project memory, or both
ferrus graph show (--node <id> | --symbol <key> | --path <path>) [--json]  # look up graph nodes by ID, symbol, or evidence path
ferrus graph neighbors <node-id> [--direction incoming|outgoing|both] [--kind <kind>] [--depth N] [--limit N] [--json]  # follow bounded incoming or outgoing graph relationships
ferrus graph context (--node <id> | --symbol <key> | --path <path> | --memory-entity <id> | --milestone <id> | --task <id> | --run <id>) [--domain repository|memory|all] [--depth N] [--max-results N] [--max-bytes N] [--json]  # assemble bounded context from explicit repository or memory seeds
```

Registration accepts either role or both; `--supervisor-model` and `--executor-model` require
the matching role flag. CLI graph search/context default to `repository`; memory seeds need
`--domain memory` or `--domain all`.

Set `RUST_LOG=ferrus=debug` (or `info`/`warn`) for stderr logging in CLI/MCP mode.
HQ writes tracing logs to `.ferrus/hq.log` instead of the terminal.

## HQ (run `ferrus` with no arguments)

| Command | Description |
|---|---|
| `/plan` | Free-form planning session with the supervisor (no task created) |
| `/task` | Queue one task from the next ready milestone, then run the scheduler |
| `/task --manual` | Queue one free-form task without spec context |
| `/spec` | Draft, approve, and save a feature specification; offers to archive a completed selected spec first |
| `/archive-spec` | Summarize completed selected spec work into `## Outcome` and archive linked task/run artifacts |
| `/milestones` | Select the current spec |
| `/reset-spec` | Clear the selected spec |
| `/check [--force]` | Run checks in the HQ working directory without changing task state; `--force` is a compatibility no-op |
| `/supervisor` | Open an interactive supervisor session (no initial prompt) |
| `/executor` | Open an interactive Executor; Nano supports a direct workspace conversation |
| `/review` | Manually spawn supervisor in review mode (escape hatch) |
| `/resume` | Resume the executor headlessly; also recovers Consultation by relaunching both consultant and executor |
| `/status` | Show task state, agent list, and session log paths |
| `/tasks` | List SQLite task runtime rows |
| `/run [--limit N]` | Plan a batch run from ready milestones in the selected spec |
| `/runs [--limit N]` | List SQLite run attempts |
| `/events [--limit N] [--run <id>]` | List SQLite runtime events |
| `/attach <name>` | Open a live/historical Nano conversation or show an external agent log path |
| `/detach` | Return from a Nano conversation to the dashboard without stopping it |
| `/cancel` | Cancel the attached Nano attempt; `/resume` continues paused managed work |
| `/stop` | Stop all running agent sessions |
| `/reset` | Force-reset resettable tasks and clear their scoped artifacts |
| `/init [--agents-path <path>]` | Initialize ferrus in the current directory |
| `/register [--supervisor <agent>] [--executor <agent>]` | Register agent configs; takes the same flags as `ferrus register` |
| `/model ROLE <model>` | Set the role model override |
| `/model ROLE --clear` | Clear the role model override |
| `/help` | List HQ commands |
| `/quit` | Exit HQ |

## MCP tools

The MCP tools/resources below describe external-agent sessions. Nano uses native
operations and context tools rather than a loopback MCP server. Tool visibility depends
on the session, not just the role:

- Taskless Supervisors get `enqueue_task` and `create_spec`; task-scoped Reviewers/Consultants do not.
- `archive_spec` is exposed only in HQ archive mode or on an unfiltered server. Archive mode hides review/consultation tools.
- `heartbeat` is exposed to Executors and task-scoped Supervisors; it renews only a lease actually owned by the caller.
- `status` and `reset` are Executor tools. `ask_human` and `wait_for_answer` are shared.
- An unfiltered server exposes all tools, including compatibility `create_task` and the human-answer tool `answer`.

### Supervisor
| Tool | From state | Description |
|---|---|---|
| `create_task` | -- | Compatibility alias for queued task creation on unfiltered servers |
| `enqueue_task` | -- | Write numbered task artifact and DB `pending` row |
| `create_spec` | any | Write approved Markdown spec to the configured spec directory |
| `archive_spec` | any | Write approved `## Outcome` project memory and archive completed spec task/run artifacts |
| `wait_for_review` | -- | Long-poll until state is Reviewing |
| `review_pending` | Reviewing | Read task + submission context |
| `approve` | Reviewing | Accept; moves to Complete |
| `reject` | Reviewing | Reject with notes; moves to Addressing |
| `wait_for_consultation` | -- | Long-poll until an Executor consultation request is ready and attach this Supervisor run to it |
| `respond_consult` | Consultation | Record the consultation response and let the Executor resume via `/wait_for_consult` |

`create_task` remains a compatibility tool only on an unfiltered `ferrus serve` instance; role-scoped
task-definition sessions use `enqueue_task`; HQ archive sessions use `archive_spec` after Outcome approval.

### Executor
| Tool | From state | Description |
|---|---|---|
| `wait_for_task` | Pending, Executing, Addressing | Claim ready work; promote Pending to Executing |
| `check` | Executing, Addressing | Run all configured checks; use it freely during development and again immediately before final `/submit` |
| `consult` | Executing, Addressing | Ask the Supervisor for guidance; moves to Consultation |
| `wait_for_consult` | Consultation | Block until the Supervisor responds; restores previous state |
| `submit` | Executing, Addressing | Run the final review gate and, on success, write submission notes; moves to Reviewing |

### Shared and compatibility tools
| Tool | From state | Description |
|---|---|---|
| `ask_human` | Executing, Addressing, Consultation, Reviewing | Last-resort human fallback. Write a scoped question; moves to AwaitingHuman. Call `/wait_for_answer` immediately after. |
| `wait_for_answer` | AwaitingHuman | Block until the human answers; restores previous state and returns the answer |
| `status` | any | Executor-scoped status and runtime context |
| `reset` | Failed | Executor/unfiltered: mark the task as reset without deleting artifacts |
| `heartbeat` | any claimed | Renew the caller-owned lease; returns `{"status":"renewed"}` or `{"status":"error","code":"..."}` |
| `answer` | AwaitingHuman | Unfiltered server only: record the human answer; the waiting agent restores state |

### Repository retrieval

Both roles can use the optional read-only `repository_graph_status`, `repository_search`, and
`repository_context` tools without a task lease. Check status first when availability is unknown, use search for
exact path/symbol discovery, then request a small bounded context packet. Ask for snippets only when source text is
needed; snippets are hash-verified against the returned snapshot. Graph use is optional, and a missing relationship
means only "not known by this index," not proof that the relationship does not exist. These tools never build or
mutate the index and graph output is not injected into task or review prompts.

### Project memory and federated retrieval

Both roles can also use `project_memory_status`, `project_context_search`, and `project_context`
without a task lease. Search/context requests require an explicit `repository`, `memory`, or
`all` domain; `project_memory_status` takes no domain argument. Check memory status
before memory retrieval. Combined context preserves the exact repository snapshot, memory revision,
independent freshness, and evidence-backed cross-domain links. The tools do not build indexes,
author outcomes, change policy, or mutate task/run/archive state.

## MCP resources

| URI | Contents |
|---|---|
| `ferrus://task` | Current task description (compatibility/current context) |
| `ferrus://task/<task-id>` | Numbered task artifact, for example `.ferrus/tasks/t-001.md` |
| `ferrus://task_template` | Task drafting template (`TASK.md`) |
| `ferrus://review` | Scoped Supervisor rejection notes (`REVIEW.md`) |
| `ferrus://submission` | Scoped Executor submission notes (`SUBMISSION.md`) |
| `ferrus://question` | Scoped pending human question (`QUESTION.md`) |
| `ferrus://answer` | Scoped human answer (`ANSWER.md`) |
| `ferrus://consult_template` | Consultation request template (`CONSULT_TEMPLATE.md`) |
| `ferrus://spec_template` | Feature specification template (`SPEC_TEMPLATE.md`) |
| `ferrus://consult_request` | Scoped pending supervisor consultation request (`CONSULT_REQUEST.md`) |
| `ferrus://consult_response` | Scoped Supervisor consultation response (`CONSULT_RESPONSE.md`) |
| `ferrus://state` | SQLite runtime state summary as JSON |
| `ferrus://runtime_context` | Agent id, inherited Ferrus env vars, and resolved SQLite task context as JSON |

## MCP prompts

| Prompt | Description |
|---|---|
| `executor-context` | Scoped state + task + review notes bundled for the Executor |
| `supervisor-review` | Scoped state + task + submission notes bundled for the Supervisor |

## ferrus.toml

```toml
[checks]
commands = ["cargo clippy -- -D warnings", "cargo fmt --check", "cargo test"]

[limits]
max_check_retries = 20   # check failures before Failed
max_review_cycles = 3    # reject->fix cycles before Failed
max_feedback_lines = 30  # lines per command shown in /check and /submit output
wait_timeout_secs = 60   # max duration of one wait_* tool call; agents should call again after timeout
max_parallel_tasks = 1   # max concurrent executor sessions
max_executor_dispatches = 6 # max launches per work phase; 0 disables the guard

[agents]
path = ".agents"         # root directory for agent skill files

[agents.claude]
mcp_isolation = "merge-user" # or "ferrus-only" to hide the user's other MCP servers

[lease]
ttl_secs = 90            # lease validity without renewal
heartbeat_interval_secs = 30  # how often to call /heartbeat

[spec]
directory = "docs/specs" # where /create_spec writes approved specs

[repository_graph]
enabled = true           # default false; needed to index and query the repository graph

[hq.supervisor]
agent = "claude-code"
model = ""              # empty = agent default

[hq.executor]
agent = "codex"
model = ""
```

A fresh rejection resets the Executor dispatch counter. Setup failures do not consume it.
Git projects use task worktrees; non-Git projects run in the canonical directory with one Executor.
`ferrus init` creates missing skills but does not overwrite existing ones.

## Runtime files

Ferrus separates project-local artifacts from machine-local runtime state. `.ferrus/` stores
human-readable project files and task/run artifacts. `~/.ferrus/projects/<project-id>/` stores
project metadata and `ferrus.db`, the runtime source of truth.

### `.ferrus/`

| File | Contents |
|---|---|
| `project.toml` | Local pointer to `~/.ferrus/projects/<project-id>/` |
| `agents.json` | Runtime registry for agent sessions, statuses, PIDs, and logs |
| `TASK.md` | Task drafting template |
| `CONSULT_TEMPLATE.md` | Read-only consultation request template |
| `SPEC_TEMPLATE.md` | Read-only feature specification template |
| `tasks/<task-id>.md` | Numbered task intent artifact |
| `runs/<task-id>/SUBMISSION.md` | Scoped Executor submission notes |
| `runs/<task-id>/REVIEW.md` | Scoped Supervisor review or rejection notes |
| `runs/<task-id>/QUESTION.md` | Scoped pending human question |
| `runs/<task-id>/ANSWER.md` | Scoped human answer |
| `runs/<task-id>/CONSULT_REQUEST.md` | Scoped Executor consultation request |
| `runs/<task-id>/CONSULT_RESPONSE.md` | Scoped Supervisor consultation response |
| `runs/<task-id>/PATCH.diff` | Scoped implementation patch |
| `runs/<task-id>/INTEGRATION_ERROR.md` | Scoped integration/check failure context |
| `logs/check_<attempt>_<scope>_<ts>.txt` | Full check output, uniquely scoped for parallel runs |
| `logs/` | PTY session logs per agent |
| `hq.log` | HQ tracing output |

### `~/.ferrus/projects/<project-id>/`

| File | Contents |
|---|---|
| `project.toml` | Project metadata and canonical workspace paths |
| `ferrus.db` | SQLite source of truth for tasks, runs, events, leases, counters, and project runtime state |
| `repo-graph.db` | Optional derived repository graph |
| `project-memory.db` | Optional derived project memory |
| `worktrees/<task-id>/` | Managed Executor Git worktrees |
| `nano/sessions/<run-id>/` | Managed Nano journals and diagnostics |
| `archive/specs/<spec-slug>-<closed-at>/` | Machine-local archives for completed spec task/run artifacts |
"#;

pub async fn run(agents_path: String) -> Result<()> {
    create_ferrus_toml(&agents_path).await?;
    create_ferrus_dir().await?;
    create_spec_dir().await?;
    create_skill_files(&agents_path).await?;
    let registration = crate::project::register_current_project().await?;
    update_gitignore().await?;
    println!(
        "Registered project {} in {}",
        registration.local_ref.project_id,
        registration.data_dir.display()
    );
    println!("\nferrus initialized. Run `ferrus serve` to start the MCP server.");
    Ok(())
}

async fn create_ferrus_toml(agents_path: &str) -> Result<()> {
    let path = Path::new("ferrus.toml");
    if path.exists() {
        println!("ferrus.toml already exists, skipping.");
    } else {
        // Substitute the agents path into the template
        let content = DEFAULT_FERRUS_TOML
            .replace(r#"path = ".agents""#, &format!(r#"path = "{agents_path}""#));
        tokio::fs::write(path, content)
            .await
            .context("Failed to write ferrus.toml")?;
        println!("Created ferrus.toml");
    }

    Ok(())
}

async fn create_ferrus_dir() -> Result<()> {
    let dir = Path::new(".ferrus");
    tokio::fs::create_dir_all(dir.join("logs"))
        .await
        .context("Failed to create .ferrus/logs/ directory")?;
    tokio::fs::create_dir_all(dir.join("tasks"))
        .await
        .context("Failed to create .ferrus/tasks/ directory")?;
    tokio::fs::create_dir_all(dir.join("runs"))
        .await
        .context("Failed to create .ferrus/runs/ directory")?;

    let consult_template_path = dir.join("CONSULT_TEMPLATE.md");
    if !consult_template_path.exists() {
        tokio::fs::write(&consult_template_path, CONSULT_TEMPLATE)
            .await
            .context("Failed to write .ferrus/CONSULT_TEMPLATE.md")?;
        println!("Created .ferrus/CONSULT_TEMPLATE.md");
    }

    let spec_template_path = dir.join("SPEC_TEMPLATE.md");
    if !spec_template_path.exists() {
        tokio::fs::write(&spec_template_path, SPEC_TEMPLATE)
            .await
            .context("Failed to write .ferrus/SPEC_TEMPLATE.md")?;
        println!("Created .ferrus/SPEC_TEMPLATE.md");
    }

    let task_template_path = dir.join("TASK.md");
    if !task_template_path.exists() {
        tokio::fs::write(&task_template_path, TASK_TEMPLATE)
            .await
            .context("Failed to write .ferrus/TASK.md")?;
        println!("Created .ferrus/TASK.md");
    }

    // Create empty agents registry
    let agents_path = dir.join("agents.json");
    if !agents_path.exists() {
        let empty = crate::state::agents::AgentsRegistry::default();
        let json = serde_json::to_string_pretty(&empty)?;
        tokio::fs::write(&agents_path, json)
            .await
            .context("Failed to write .ferrus/agents.json")?;
        println!("Created .ferrus/agents.json");
    }

    Ok(())
}

async fn create_spec_dir() -> Result<()> {
    let path = Path::new("docs/specs");
    let existed = path.exists();
    tokio::fs::create_dir_all(path)
        .await
        .context("Failed to create docs/specs/ directory")?;
    if !existed {
        println!("Created docs/specs/");
    }

    Ok(())
}

async fn create_skill_files(agents_path: &str) -> Result<()> {
    let skills_root = Path::new(agents_path).join("skills");

    // General ferrus skill
    let ferrus_dir = skills_root.join("ferrus");
    tokio::fs::create_dir_all(&ferrus_dir)
        .await
        .with_context(|| format!("Failed to create {}", ferrus_dir.display()))?;
    let ferrus_skill_path = ferrus_dir.join("SKILL.md");
    if !ferrus_skill_path.exists() {
        tokio::fs::write(&ferrus_skill_path, FERRUS_SKILL)
            .await
            .with_context(|| format!("Failed to write {}", ferrus_skill_path.display()))?;
        println!("Created {}", ferrus_skill_path.display());
    }

    // Role-specific skill + role definition files
    for (role, skill, role_def) in [
        ("ferrus-supervisor", SUPERVISOR_SKILL, SUPERVISOR_ROLE),
        ("ferrus-executor", EXECUTOR_SKILL, EXECUTOR_ROLE),
    ] {
        let skill_dir = skills_root.join(role);
        tokio::fs::create_dir_all(&skill_dir)
            .await
            .with_context(|| format!("Failed to create {}", skill_dir.display()))?;

        let skill_path = skill_dir.join("SKILL.md");
        if !skill_path.exists() {
            tokio::fs::write(&skill_path, skill)
                .await
                .with_context(|| format!("Failed to write {}", skill_path.display()))?;
            println!("Created {}", skill_path.display());
        }

        let role_path = skill_dir.join("ROLE.md");
        if !role_path.exists() {
            tokio::fs::write(&role_path, role_def)
                .await
                .with_context(|| format!("Failed to write {}", role_path.display()))?;
            println!("Created {}", role_path.display());
        }
    }

    Ok(())
}

async fn update_gitignore() -> Result<()> {
    let path = Path::new(".gitignore");
    let entries = [".ferrus/"];

    if path.exists() {
        let mut contents = tokio::fs::read_to_string(path)
            .await
            .context("Failed to read .gitignore")?;

        let mut added_entries = Vec::new();
        for entry in entries {
            if contents.lines().any(|line| line == entry) {
                continue;
            }

            if !contents.is_empty() && !contents.ends_with('\n') {
                contents.push('\n');
            }

            contents.push_str(entry);
            contents.push('\n');
            added_entries.push(entry);
        }

        if added_entries.is_empty() {
            return Ok(());
        }

        tokio::fs::write(path, contents)
            .await
            .context("Failed to update .gitignore")?;

        for entry in added_entries {
            println!("Added {entry} to .gitignore");
        }
    } else {
        let contents = format!("{}\n", entries.join("\n"));
        tokio::fs::write(path, contents)
            .await
            .context("Failed to create .gitignore")?;
        println!("Created .gitignore");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The skills committed to this repository are the ones `ferrus init` installs.
    #[test]
    fn committed_skills_match_the_installed_templates() {
        let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join(".agents/skills");
        for (file, template) in [
            ("ferrus/SKILL.md", FERRUS_SKILL),
            ("ferrus-supervisor/SKILL.md", SUPERVISOR_SKILL),
            ("ferrus-supervisor/ROLE.md", SUPERVISOR_ROLE),
            ("ferrus-executor/SKILL.md", EXECUTOR_SKILL),
            ("ferrus-executor/ROLE.md", EXECUTOR_ROLE),
        ] {
            let committed = std::fs::read_to_string(skills.join(file)).unwrap();
            assert_eq!(
                committed.replace("\r\n", "\n"),
                template,
                "{file} differs from its template in init.rs"
            );
        }
    }
}
