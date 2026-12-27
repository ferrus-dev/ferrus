---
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
