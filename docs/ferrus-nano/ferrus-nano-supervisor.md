# Nano Supervisor authoring

Nano supports taskless Supervisor conversations in HQ with `nano-openai`. Register the
loaded model as usual:

```sh
ferrus register --supervisor nano --supervisor-model YOUR_LOADED_MODEL_ID
ferrus
```

Registration provisions the same private `~/.ferrus/nano.toml` as the Executor, using
Ferrus home-directory resolution on every platform. It never replaces an existing file.
After provisioning, omit `--supervisor-model` to clear the HQ override and use the file's
model. `FERRUS_NANO_CONFIG` selects an explicit absolute private provider file.
`ferrus nano --version` needs no provider configuration.

| HQ entry point | Native profile | Authoring tool |
| --- | --- | --- |
| `/supervisor`, `/plan` | `plan` | None; discuss and inspect only |
| `/task`, `/run` task-definition stage | `task` | `enqueue_task` |
| `/spec` | `spec` | `create_spec` |
| `/archive-spec` | `archive` | `archive_spec` for the launch-selected spec |
| None; the desktop application | `spec-review` | `finish_review` for the launch-selected spec |

These profiles use the existing task, specification, and archive operations directly,
without loopback MCP. Native file/search, scoped instructions, repository graph, and
project-memory reads remain available under the existing source and freshness policies.
`definition_context` provides the selected spec, linked task metadata, and authoring templates.
Archive and spec-review sessions read linked terminal task/run evidence with
`read_archive_artifact`; ordinary file tools retain their runtime-path protections. A
spec-review session reads everything the tasks changed as [one
diff](../design/runtime.md#the-review-of-a-specification) with `read_spec_changes`: a call
without an offset takes the diff anew and lists the files, each with the offset of its part,
and `next_offset` goes on in pages of up to 20 KiB. `finish_review` takes a Markdown
`report`, optional `comments` on lines, and an optional `fix_task`, to which the host adds the comments.
Tools are selected by the host profile, independently of model requests or supporting documents.
There is no task lease, Executor submission, task review, or consultation authority.

Before each write, the terminal displays the proposed task, specification, or Outcome as
readable text in a scrollable confirmation view. Press Enter, or type `approve` and Enter,
to authorize the operation. This is the single approval step; Nano submits the draft to this
view without first asking for approval in conversation. `reject` or Esc declines it;
Ctrl-C ends the session. Conversation text, queued steering, and model claims cannot approve
a write. Task origins must identify
an incomplete milestone without a live task; specifications require unique stable milestone
IDs. Outcome content is accepted only by the archive profile through the existing archive
workflow. Shell commands, arbitrary file writes, and external MCP peers are not exposed in
these Supervisor profiles, so they cannot bypass confirmation.

The [desktop application](../desktop.md) runs the `spec`, `archive`, `task`, and
`spec-review` profiles without a terminal, through
`ferrus nano supervisor --mode MODE --stdio` and the [JSONL
protocol](ferrus-nano-launch.md). With `--spec PATH` an archive or spec-review session is
for that specification instead of the selected one, and the selection stays as it is. A task
session with `--spec PATH` and one `--milestone ID` for each task refuses a task with any
other origin, or without one. The proposed call in the journal is the draft, and only a
`decide` command that names this call approves or declines it. A decision for any other call
is refused, and closing the pipe confirms nothing.

Confirmed operations are journaled before execution, share the canonical approval lock,
and finish before shutdown returns. Task, spec, archive, and spec-review sessions end after saving
their requested count; planning remains open until cancelled. SQLite run identity and role
are checked independently of conversation content. Failed authoring sessions keep their
stop reason visible until Esc returns to HQ, and save `diagnostics.log` beside their
machine-local `nano/sessions/<run-id>/events.jsonl` journal. Archive retains normal provenance and
best-effort memory refresh; a failed refresh does not undo a successful archive.

HQ also launches [task-scoped Reviewer and Consultant profiles](ferrus-nano-review.md).
Those profiles use independent run bindings and authority; taskless conversations do not
gain review or consultation tools. Executor and standalone MCP support are unchanged.
Live-model validation remains opt-in; automated authoring tests use a local mock provider
and exercise terminal confirmation without contacting an LLM.
