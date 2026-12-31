# Nano Model Providers

Nano asks a model over one of three streaming APIs. It is opt-in through the `nano-openai` Cargo feature.

| API | Used for |
|---|---|
| `POST /v1/chat/completions` | Any server in `nano.toml`, first of all LM Studio, and some models of Copilot |
| `POST /v1/responses` | OpenAI, and some models of Copilot |
| `POST /v1/messages` | Anthropic, and some models of Copilot |

A settings file names a server with Chat Completions. The others belong to the providers of a project in the
[desktop application](../desktop.md#settings), and are described [below](#services). What this page says of
settings, limits, retries, and journals applies to all of them.
An OpenAI-compatible label alone does not establish endpoint or model compatibility.

svir encodes requests, classifies provider statuses, and decodes streaming
answers. A reqwest transport retains Nano's HTTP policy, bounded error-body reads,
and typed diagnostics. Engine retries and journal formats stay under Nano's control.

## Host configuration

The native launcher explicitly loads `nano::config::Config` and constructs `ModelClient`.
Selecting Nano in HQ or registration validates its host-local settings and credential.
Other Ferrus backends, MCP, graph, and memory paths do not initialize this provider.
No model is selected automatically.

Keep the settings file outside the project, for example in your private Ferrus
configuration directory. The loader opens inputs read-only and requires an existing
owner-only file (0400 or 0600 on Unix; protected owner-only DACL on Windows). Example:

```toml
base_url = "http://127.0.0.1:1234/v1"
model = "your-loaded-tool-capable-model"
reasoning_effort = "none"

# Optional host admission window; omit to leave model context sizing to the server.
# context_tokens = 208384
# Optional sampling override; omit to use the server's defaults.
# temperature = 1.0
request_timeout_ms = 120000
include_usage = true
# Optional limits of a session: its time in minutes, its input + output with repeated prompts and
# retries, and its requests. Omit for no limit.
# session_minutes = 30
# session_tokens = 1000000
# session_requests = 100

# Optional per-response ceiling. Omit to let Nano select a budgeted output cap.
# max_output_tokens = 8192

# Independent evaluation ablations; both default to true.
# native_context_enabled = false
# working_set_enabled = false

# Optional: omit entirely when LM Studio authentication is disabled.
# This file contains only the token, not a shell assignment or JSON object.
# api_key_file = "/absolute/private/host/path/lm-studio-token"

# Optional: another model for the Supervisor. Keep it last, since it is a table.
# [supervisor]
# model = "your-other-model"
# reasoning_effort = "high"
```

The key file must also be owner-only, at most 4096 bytes, and contain a nonempty
single token. It is read directly into a sensitive Authorization header. With no
key file, requests omit Authorization entirely; no dummy key is necessary.
The adapter neither reads API keys from environment variables nor exports them to
tool/MCP child environments. It never stores key contents or credential paths in
session records. Unknown settings, including inline `api_key`, fail explicitly.

The [desktop application](../desktop.md#settings) keeps the providers of a project, with their keys, in an
encrypted file of that project, and does not change this one. Older builds of it wrote a private `nano-key-*` file
beside the settings and pointed `api_key_file` to it. From this file its sessions still take what is not about a
provider, such as `request_timeout_ms` and `mcp_config_file`, and the rest only for the same server.

HTTP is permitted only on loopback; other hosts require HTTPS, with certificates verified
against the operating system's trust store. The base URL must
use `/v1` and cannot contain userinfo, a query, or a fragment. Redirects, automatic
HTTP retries, and environment proxy discovery are disabled. Authentication and
unsupported endpoint errors do not trigger protocol fallback.

Registration creates only `base_url`, `model`, and `reasoning_effort = "none"`.
Existing settings files are preserved. `temperature` is optional and is absent from
the request when omitted. The svir adapter uses `f32` sampling precision;
when set, the journal and settings digest record the decimal value actually sent.
Existing journal fields and records remain unchanged and readable.
`context_tokens` is also optional: without it Nano does not impose a model context
window or derive the output allowance from one.
The server controls its loaded context; Nano does not discover or reconfigure it.
An explicit `context_tokens` value bounds Nano's local admission and compaction;
it is never sent as a model-loading parameter. Session and byte limits still apply.

`session_minutes` limits how long one session may run, from 1 minute to 30 days, and is absent by
default. It counts the time Nano waits for the user as well, so a short limit also ends an idle
conversation. `session_tokens` and `session_requests` are described under
[HQ ownership](ferrus-nano-launch.md#hq-ownership), and the [other session
budgets](ferrus-nano-sessions.md#budgets) apply either way.

`reasoning_effort` forwards an explicit Chat Completions reasoning level: `none`,
`minimal`, `low`, `medium`, `high`, `xhigh`, or `max`. Omit it to use the server's
default. An endpoint may reject levels it does not support; Nano does not silently
substitute a different level. The effective value is recorded in the journal and
included in the settings digest. For a local thinking model, `none` can disable
reasoning when supported, allowing the output budget to go to tool calls and text.

### Models by role

`model` and `reasoning_effort` are for the Executor, direct conversations, and standalone Nano. An
optional `[supervisor]` table replaces both in every Supervisor session: planning, specifications, task
definition, reviews, and consultations. Its `model` is required, and without its `reasoning_effort` the
server decides: nothing is taken from the Executor. Everything else in the file applies to both roles, so
an explicit `context_tokens` must fit the smaller of the two models.

A model that HQ sets for a role, with `/model` or in `ferrus.toml`, replaces only the model here and keeps
the reasoning level. A live conversation of the [desktop application](../desktop.md#choosing-the-model)
can change both for itself.

LM Studio normally allows unauthenticated requests; its authentication option uses
Bearer tokens. See [LM Studio authentication](https://lmstudio.ai/docs/developer/core/authentication).

## Protocol and budgets

The first points are about Chat Completions, and the rest about every API.

- Text-only Chat Completions messages, JSON function schemas, one choice, `max_tokens`,
  and optional `stream_options.include_usage` are supported. A tool-capable loaded
  model is required. Audio, images, deprecated function calls,
  refusal/content-filter completion, and unknown delta features fail explicitly.
- SSE framing supports LF/CRLF, split UTF-8, split function names/arguments, multiple
  indexed calls, comments, and a separate trailing usage event. Calls become executable
  only after a finish reason **and `[DONE]`**. EOF before that is a failed attempt.
- `reasoning_content` and `reasoning` string deltas are preserved as opaque continuation
  data and projected back unchanged. Other signed/reasoning formats are unsupported;
  the adapter does not silently discard them.
  Reasoning consumes the same `max_output_tokens` allowance as visible text and tool arguments.
  `max_output_tokens` is an optional ceiling, with no fixed 4096-token default. Without it,
  the engine derives a cap from the response-byte allowance, one quarter of the configured
  context window when supplied, and the remaining session budget. Existing explicit values
  remain ceilings; remove the setting to select automatic allocation. Nano still sends the
  effective cap as `max_tokens` so a failed attempt has a bounded output reservation.
  A `length` finish preserves text/reasoning as history and adds a host continuation cue.
  Calls from that response are omitted from subsequent requests and never execute, including
  apparently complete calls; the next response must issue fresh complete calls. The raw
  response remains in the journal. Continuations consume the same token, turn, time, and
  no-progress budgets. Repeated truncation without tool progress ends at the no-progress limit,
  rather than causing unlimited restarts. An EOF without `[DONE]` remains a failed stream.
- Default limits are 64 MiB wire bytes per attempt, 256 KiB per SSE event, 64 tool calls,
  and 120 seconds of HTTP read inactivity. `request_timeout_ms` bounds waiting for
  response headers and each subsequent read; receiving bytes resets that timeout.
  An active stream can exceed it while the model generates a long response or patch;
  connection establishment is capped at the smaller of 10 seconds and that timeout.
  When a project runs several Executors at once, the wait is that many times as long: a server
  that answers one request at a time is silent to the others.
  The engine's independent byte, optional elapsed time, turn, token, and tool budgets still apply.
- Context admission conservatively counts serialized request bytes as tokens and
  reserves output space. Optionally configure `context_tokens` to match the loaded model's
  actual context. Known server context-overflow codes end with `Limit(ContextTokens)`;
  [context projection and compaction](ferrus-nano-compaction.md) preserve the active task.
  `session_tokens` is a separate cumulative work-phase allowance, without a limit by default.
  When the remaining allowance cannot reserve the next request, Nano ends with
  `Limit(Tokens)` even if reported usage is below that total. Set `include_usage = false` explicitly if the
  chosen server does not support streamed usage; absent usage is estimated by the engine.
- Cached input tokens and reasoning tokens are recorded when the server reports them. They are parts of the
  input and output totals, not additions to them, and change no budget.
- 429, transient 5xx/transport errors, timeout, and incomplete streams use the engine's
  existing retry budget. Backoff starts at 500 ms and is capped at 30 seconds, including
  numeric `Retry-After`. Waiting is cancellable and counts toward `session_minutes`.
  The server decides with `x-should-retry`, whatever the status: a spending limit is a 429 that does not pass.
  Failed requests consume their reserved input/output budget as estimates; completed
  provider usage remains separate. No adapter-local retries can duplicate effects.
- Started records contain the validated model, API identity, base URL, and effective
  provider settings. For a provider of a project its ID stands in place of the base URL.
  Model failure records contain typed error codes and optional non-secret transport diagnostics: HTTP status, unexpected content type, or SSE failure.
  The same evidence is logged to stderr and captured in HQ's scoped agent log, without
  response bodies, headers, or credentials. The log also has what the client found wrong in its own fixed words.
  Existing version-1 journals without these optional fields remain readable.
- What the server said, with its request ID, goes only to whoever watches the session: as `why` of the event
  `model_failed` on stdout, and from there to HQ, the terminal, or the desktop application. It may repeat the
  request, so nothing stores or logs it. The API key is taken out of it first. A session that is opened after its
  process and its HQ have ended shows the typed evidence alone.

## Services

GitHub Copilot, Anthropic, and OpenAI are reached with the same client. What differs:

- They add fields to their answers at any time, so an unknown one is not an error, unlike with a server.
- Nano sends no `temperature` to them.
- A model of Copilot has the API that its list names, in the order Messages, Responses, Chat Completions. Copilot
  has Chat Completions and Responses without `/v1`. It gets the version of its API, and `x-initiator`: `user` when
  the last message is from the user, and `agent` when it is the result of a tool. Ferrus names itself in
  `User-Agent`.
- Copilot has a list of models for each program it knows, by its OAuth app and by `Copilot-Integration-Id`. An app
  that it does not know, as the one of Ferrus, gets a few old models such as GPT-3.5. With `copilot-developer-cli`
  it gets those of the account. That is the
  [default of the Copilot SDK](https://docs.github.com/en/copilot/how-tos/copilot-sdk/setup/multi-tenancy#integration-id),
  with which GitHub lets an app [sign its users in](https://docs.github.com/en/copilot/how-tos/copilot-sdk/setup/github-oauth).
  Ferrus does not use the SDK. That GitHub picks the list like this is not documented: other clients
  [have measured it](https://github.com/BerriAI/litellm/pull/52386).
- Copilot is asked at the address that GitHub names for the plan of the account, as the
  [desktop application](../design/desktop.md#providers) found it.
- Copilot marks the models that an account may choose with `model_picker_enabled`. For some plans it marks none.
  Then the list has the models without a price, which answer when they are asked, and those with the policy
  `enabled`. This rests on what users of other tools have reported, since GitHub does not document it.
- `auto` is a model of Copilot that is not in its list. `POST /auto` gets the last message of the user, 8000
  characters at most, and names a model and a token that go with every request until the token ends. A request that
  is refused for good has the model picked again. The journal names the model `auto`, and the reasoning that goes
  back belongs to the model that was picked.
- The longest answer of a model bounds `max_tokens`, if the list of the provider says it.
- For Claude, `minimal` reasoning is sent as `low`, since it has no such level.
- Claude has to be asked for prompt caching; the other APIs cache on their own. A request has three marks, each for
  five minutes: after the system prompt, which stays when Nano shortens an old result; where the request before it
  ended, since Claude looks for what it cached only 20 blocks back, and an answer with ten calls has more; and at
  its end.
- When a model refuses to answer, what it says is the answer, and its tool calls do not count.
- `context_tokens` is not set from the list of models. Nano counts bytes as tokens, and would shorten the history
  far too early.

### Reasoning that goes back

These APIs return the reasoning signed or encrypted, and want it back with the next request. The journal keeps it as
the continuation of a response: `blocks`, with the API, provider, and model it is from. Another model never gets it.

Claude also ties a block to everything before it, the system prompt and the tools included, and [refuses a
request][prefix] in which that has changed. Nano shortens old results and sums up long sessions. So each response has
a digest of the messages it answered, and its reasoning goes back only behind the same ones. After a change the
reasoning of later answers is left out, and the next answers start anew.

[prefix]: https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks

## System policy and task input

Managed Executor requests begin with a dedicated `system` message containing Nano's
host-owned runtime policy. Task intent, rejection instructions, and supporting
`AGENTS.md` guidance remain in the initial `user` message. Tool results and retrieved
content remain untrusted evidence. The system policy does not replace a model's chat
template, and Nano does not rely on a server-side preset system prompt.

The exact system policy is persisted in the session's Started record. Replay restores
it, and context projection preserves both the system message and the active task.
Older journals without the field retain their original user-only prefix.

Sources: [LM Studio Chat Completions](https://lmstudio.ai/docs/developer/openai-compat/chat-completions),
[LM Studio tool use](https://lmstudio.ai/docs/developer/openai-compat/tools), and
[Chat Completions streaming schema](https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events).

## Verification

Deterministic fixtures and loopback HTTP tests require no model, credentials, or paid
inference. They exercise anonymous/Bearer requests, ordered calls and continuation,
partial streams, usage, retry accounting, context admission, timeout, and cancellation.

To replay a recorded timeout or length-limited response without executing tools, set `FERRUS_NANO_SMOKE_CONFIG` and
`FERRUS_NANO_SMOKE_JOURNAL`, then run the ignored
`live_lm_studio_replays_a_stopped_request_without_executing_tools` test. It uses only a
loopback endpoint, reconstructs the journal's full context projection, and verifies the current
native catalog against the recorded request size. `FERRUS_NANO_SMOKE_OUTPUT_TOKENS` optionally
changes the request's output allowance; the private smoke config may also override reasoning
effort. `FERRUS_NANO_SMOKE_REQUEST_OUTPUT` exports the reconstructed request to a new private
file instead of contacting the model. Server debug logs may truncate
message bodies and cannot substitute for the durable journal when replaying a request.
Set `FERRUS_NANO_SMOKE_CONTINUE_TRUNCATED=1` to append the completed length-limited response
and its continuation cue instead of generating that response again. The original request is
size-verified first. `FERRUS_NANO_SMOKE_RESPONSE_OUTPUT` optionally saves the generated response
to a new private file. No generated tools are executed by this diagnostic test.

```sh
cargo test --locked --features nano-openai nano::
cargo clippy --locked --features nano-openai -- -D warnings
cargo test --locked --no-default-features --features nano-openai nano::
```

For the live smoke test, start LM Studio on `127.0.0.1:1234`, load a model supporting
tool calls, and prepare the private host settings file with its exact model ID:

```sh
FERRUS_NANO_SMOKE_CONFIG=/absolute/private/host/path/nano.toml \
  cargo test --locked --features nano-openai live_lm_studio_tool_session -- --ignored --nocapture
```

The test runs a bounded session with a pure `lookup` tool, requires a successful tool
call before final completion, and reports the configured model and reported/estimated
usage. The temporary journal is removed after the test. CI never runs this test.
Live compatibility is model-specific; run this test against the configured model
before enabling that endpoint for managed execution.

For a native managed smoke with graph retrieval, a file edit, check, and submission:

```sh
FERRUS_NANO_SMOKE_CONFIG=/absolute/private/host/path/nano.toml \
  cargo test --locked --features nano-openai live_lm_studio_managed_graph_edit_check_and_submit -- --ignored --nocapture
```

This test creates a temporary SQLite project and Git repository, indexes its baseline,
and runs a small rename task under a three-minute session allowance. It requires native
`repository_search`, `apply_patch`, `check`, and `submit` calls, the expected source change,
and a durable `Submitted` outcome with the task in Reviewing. External MCP peers are
excluded. The configured check runs only inside the temporary workspace. CI ignores
this test; it does not certify a particular real task or model's general coding quality.

`FERRUS_NANO_SMOKE_CASE_DIR` optionally selects a copied HTML workload instead of the rename.
The absolute directory must contain `TASK.md` and `static/index.html`; `docs/spec.md` and
`AGENTS.md` are optional. The test copies only those fixed paths into its temporary project,
uses the configured `session_tokens`, if any, and permits up to 32 turns and ten minutes. It requires
an HTML change and native `apply_patch`, `check`, and `submit` calls. The temporary check is
`git diff --check`; this verifies the managed tool workflow, not the original project's checks
or the quality of the proposed design. It never copies a source project's runtime database.
`FERRUS_NANO_SMOKE_JOURNAL_OUTPUT` optionally exports its journal to a new private file for
inspecting call shapes and failures after the temporary project is removed.
