# Errors and troubleshooting

One error type, a kind to act on, and what each symptom usually means.

## Contents

- [The error](#the-error)
- [Kinds](#kinds)
- [Handling them](#handling-them)
- [The request ID](#the-request-id)
- [The server's own message](#the-servers-own-message)
- [Symptom to cause: at runtime](#symptom-to-cause-at-runtime)
- [Symptom to cause: at compile time](#symptom-to-cause-at-compile-time)

## The error

Every fallible call returns `svir::Error`.

| Accessor | Gives |
|---|---|
| `kind()` | An `ErrorKind`: what went wrong, in terms code can act on |
| `is_retryable()` | Whether the same request can succeed later: the server's `x-should-retry` (svir 0.2.3), or else what the kind says |
| `retry_after()` | How long the server asked to wait, if it said, with `retry-after-ms` (svir 0.2.3) or `Retry-After`, in seconds or as an HTTP date (svir 0.2.2); capped at 30 s |
| `is_unsent()` | The request never reached the server: the connection could not be made |
| `status()` | The HTTP status of a response that was not a success; `None` for any other failure |
| `request_id()` | The provider's ID of the response (svir 0.2.3); see [the request ID](#the-request-id) |
| `detail()` | A short description written by svir |
| `server_message()` | The server's own words, if it sent any |
| `part()` | For an `Attachment` error, which attachment: `(message, part)`, the index into `request.messages` and into that message's `parts` (svir 0.2.2) |
| `source()` | The underlying error, through `std::error::Error` |

`Display` is the kind's description, the detail, and `(request req_123)` when
there is a request ID. It never contains the API key, the request URL, the
value of any other header, or the server's message. An `Attachment`
error carries no path or file name either: name the file to the person from
`part()`, as `format!("{error} (message {message}, part {part})")` does.

## Kinds

| Kind | Retryable | Raised for | What to do |
|---|---|---|---|
| `Transport` | yes | The server could not be reached; HTTP 409 (svir 0.2.3), 500, 502, 503, and 529 (svir 0.2) | Check that the server runs; retry with backoff |
| `Timeout` | yes | A connect, idle, or layer deadline passed; HTTP 408, 504 | Retry, or raise the deadline for a slow local model |
| `RateLimited` | yes | HTTP 429 | Wait `retry_after()` if present, then retry |
| `TruncatedStream` | yes | The stream ended before the answer was complete | Send the request again if the partial answer can be discarded |
| `Authentication` | no | HTTP 401, 403 | Fix the key |
| `ContextOverflow` | no | The request does not fit in the model's context | Shorten the conversation, or drop attachments |
| `ContentFilter` | no | The server's content filter blocked the prompt | Change the prompt: the same one is blocked again, and billed again |
| `Server` | no | The server reported a failure inside the stream | Read `server_message()`; the server's logs say more |
| `Protocol` | no | A malformed or inconsistent response | Report it, with the raw stream |
| `Unsupported` | no | Something svir or the wire API cannot represent, such as a Messages request without `max_tokens`; a tool call required that the request cannot make; an unexpected status; a response that is not an event stream | See the table below |
| `ResponseLimit` | no | The response passed a configured limit | Raise `Limits` on purpose |
| `Attachment` | no | A file could not be read, is not what it claims, or changed. `Display` is "an attachment could not be sent: " and the case (svir 0.2.2) | Fix the file or its media type; `part()` says which |
| `Config` | no | The URL, the key source, or a header is not acceptable | Fix the builder call |

`ErrorKind` is `#[non_exhaustive]`: a `match` needs a wildcard arm. A blocked
prompt is recognized by the error's code alone, `content_filter`, as Azure
OpenAI sends it with a 400. An answer the filter stops is not an error but
`FinishReason::ContentFilter`, and a refusal to answer is not an error either
but `FinishReason::Refusal`; see `streaming.md`.

## Handling them

```rust
use svir::prelude::*;

enum Next {
    Answer(Completion),
    RetryAfter(std::time::Duration),
    Shorten,
    GiveUp(String),
}

async fn ask(client: &Client, request: &Request) -> Next {
    let error = match client.complete(request).await {
        Ok(done) => return Next::Answer(done),
        Err(error) => error,
    };

    match error.kind() {
        ErrorKind::ContextOverflow => Next::Shorten,
        // Ask the error, not the kind: the server may have said not to retry.
        _ if error.is_retryable() => {
            Next::RetryAfter(error.retry_after().unwrap_or(std::time::Duration::from_secs(1)))
        }
        // `Display` is safe to log and to show.
        _ => Next::GiveUp(error.to_string()),
    }
}
```

* Match on the kind, never on the text of `Display` or `detail()`: the text
  can change between releases, the kinds are part of the API.
* `complete` either returns the whole answer or an error; a retry there is
  clean. With `stream`, a failure after the first event means the caller has
  shown part of an answer: retrying is a product decision, not a default.
* For retries before the response starts, prefer the `Retry` layer to a
  hand-written loop; see `client.md`.
* A proxy that wants to answer with the upstream's status reads
  `error.status()`. It is `None` for a timeout or a failure inside a stream,
  where the proxy has to pick a status of its own (502, 504).

## The request ID

The hosted APIs give every response an ID, which their support asks for:
`request-id` from the Messages API, `x-request-id` from the OpenAI APIs. svir
0.2.3 keeps it as `error.request_id()`, on every error after a response
arrived; `Completion::request_id`, an `Option<String>` in its serde form; and
`stream.request_id()`, on `EventStream` and `RawStream`, before the first
event. `Display` and the `Trace` layer show it, so do not add it to a log line
that prints the error.

It is `None` before any response, and from a server that sends neither
header; vLLM needs `--enable-request-id-headers`. A `Message` made from an
answer does not hold it, and neither does a completion from a `Decoder` of
one's own.

## The server's own message

`error.server_message()` is what the server said, cut to 4 KiB: `error.message`
from a JSON body (or `error` itself when it is a string); `detail` when a JSON
body has no `error`, as FastAPI servers such as mlx-vlm report errors (for a
list of validation errors, the first one's `msg`; svir 0.1.6); a plain-text
body; or a message inside the stream. A rejected request (400, 413, 422) or
an error inside the stream is `ContextOverflow` when its code names an
overflow, or its message speaks of the context's length, size, window, or
budget, or of compacted context, or says the prompt is too long (the
Messages API's words; svir 0.2).

It is kept out of `Display` and `Debug` on purpose. A server's message can
quote the prompt, a file name, or an internal address, and those do not
belong in logs. Show it to the person who made the request; log
`error.to_string()`.

```rust
use svir::prelude::*;

fn explain(error: &Error) -> String {
    match error.server_message() {
        Some(said) => format!("{error} (the server said: {said})"),
        None => error.to_string(),
    }
}
```

## Symptom to cause: at runtime

| Symptom | Usual cause |
|---|---|
| `Config` from `build()`: "plain HTTP to a host that is not loopback" | The URL is `http://` to another machine. Use `https://`, or `.allow_http()` for a trusted network |
| `Config`: "an https URL needs the `tls-ring` or the `tls-aws-lc` feature" | svir 0.2's default build has no TLS. Add `features = ["tls-ring"]` or `["tls-aws-lc"]`. A custom backend needs neither from 0.2.2 on. On 0.1 the message names `tls`, and means `default-features = false` without either |
| A panic elsewhere: "no process-level CryptoProvider available" | Two rustls providers are compiled in: svir's `tls-ring` (`tls` on 0.1) brought ring next to another crate's aws-lc-rs. Take svir with `tls-aws-lc`; see `client.md` |
| Cargo: "the package `svir` does not have the feature `tls`" | svir 0.2 renamed it `tls-ring`. See `migration.md` |
| `Config`: "the API key variable ... is not set" | `api_key_env` names a variable the process does not have. svir reads no `.env` file |
| `Config`: "http() must be called before layers are added" | Move `.http(backend)` above `.layer(..)` and `.wrap(..)` |
| `Config`: "a header name is not valid" | A name given to `.header(..)` has a space or another character a header name cannot have |
| `Config`: "the header ... is set by svir, not by the caller" | `.header(..)` named `authorization`, `content-type`, `content-length`, `accept`, `host`, `transfer-encoding`, `connection`, or `anthropic-version`. The Bearer key goes through `api_key` |
| `Config`: "the value of header ... is not valid" | The value has a line break, another control character, or text that is not ASCII. Often a value read from a file with its trailing newline: trim it |
| `Transport`, `is_unsent()` true | Nothing listens at the URL: the server is not running, or the port is wrong |
| `Unsupported`, detail "HTTP 404" | The base URL points somewhere that is not the API (a path too many, a web UI), or the server does not know the model. `server_message()` usually says which |
| `Unsupported`, detail "HTTP 404", on a message with an image | mlx-lm takes text only. Serve the model with mlx-vlm |
| A request to mlx-lm is slow to start, or fails to load a model | mlx-lm loads the model a request names when it is not the loaded one. Name the model as the server lists it: the path `--model` gave |
| `Unsupported`: "the response is not an event stream" | A success status with HTML or JSON: a gateway page, or an endpoint that ignores `stream` |
| `Unsupported`: "a delta field outside the protocol", or a similar "outside the protocol" | Strict decoding met a field svir does not know. Read what the server sends (`cargo run --example relay` in the svir repository); `.lenient()` skips such fields |
| `Unsupported`: "a finish reason outside the protocol" | The server stopped for a reason svir does not know (a filtered answer is `FinishReason::ContentFilter`, not this). The answer may not be what it looks like; lenient mode does not change this |
| `ContentFilter`, detail "HTTP 400" | Azure OpenAI's content filter blocked the prompt. Nothing was generated, but the evaluation was billed: change the prompt rather than send it again |
| `Unsupported`: "a tool call is required, and the request offers no tools" | `ToolChoice::Required` on a request with no tools. Add them with `.tool(..)` or `.tools(&toolbox)` |
| `Unsupported`: "a call is required of a tool the request does not offer" | `ToolChoice::tool(name)` names a tool that is not in the request: a typo, or a tool not added |
| `Unsupported`, detail "HTTP 400", on a request with a tool choice or a response format | The server does not take it, and svir never sends the request without it. The newest Claude models reject `Required` and a named tool (use a strict tool, and ask for the call in the prompt). LM Studio rejects a named tool (use `Required` with that one tool) and `ResponseFormat::Json` (use a `Schema`). OpenAI rejects `Json` unless the messages say "JSON"; OpenAI and Azure OpenAI reject a strict schema whose objects do not list every property as required with `additionalProperties: false` |
| `Unsupported`, detail "HTTP 400", on a request with a strict tool | The schema is one strict mode does not take: every object needs `additionalProperties: false`, and on OpenAI every property under `required`. See `tools.md` |
| `Unsupported`, detail "HTTP 400", from the Responses API: "max_output_tokens" | OpenAI takes no fewer than 16. Raise `max_tokens` |
| `Protocol`: "an answer that is both content and a refusal", or "a refusal with tool calls" | The server contradicts itself about what the answer is. Report it, with the raw stream; lenient mode does not change this |
| `Protocol`: "a tool call has no ID or no name" | The server sent a call without one in an answer the output limit did not cut off. With a `Length` finish such a call is in `cut_calls`, not an error (svir 0.1.7) |
| `Server`, and `server_message()` says the output "does not match the expected" format | llama.cpp could not parse what the model wrote, often a tool call it did not expect, such as one under `ToolChoice::None` |
| `Unsupported`, detail "HTTP 400" or "HTTP 422" | The server rejected the request. Read `server_message()`. Common: a model without tool or image support, or a message the server's chat template cannot take |
| `Unsupported`, detail "HTTP 400", with `lean_retry(false)`, on a request with an `Effort` | The server rejected `reasoning_effort` (or `stream_options`), and sending it again without them is off. `server_message()` says which; vLLM with Qwen3.8: "Unexpected reasoning effort high. Supported types are xhigh (default), medium, and low." Ask with an effort the server takes |
| `Unsupported`, detail "HTTP 400", on a request with tools: "\"auto\" tool choice requires --enable-auto-tool-choice and --tool-call-parser to be set" | vLLM started without a tool-call parser. Start it with `--enable-auto-tool-choice --tool-call-parser` and the parser for the model |
| `Transport`, detail "HTTP 500", on a message with an image: "image input is not supported" | llama.cpp without the model's image projector: start it with `--mmproj`. The kind is retryable, but sending the request again fails the same way |
| `Timeout`: "the server sent no response" or "the response stalled" | Silence for longer than the idle timeout (5 min by default). A local model on a long prompt can take longer; raise `idle_timeout` |
| `Timeout` from a `Timeout::first_token` layer on a local model | The deadline is shorter than the model needs to read the prompt |
| `TruncatedStream` | The connection was cut: a gateway's own timeout, a server that crashed or was unloaded |
| `ContextOverflow` before anything was sent | `context_tokens` is set and the estimate plus `max_tokens` exceeds it. Each image counts up to `image_tokens` (16384 by default, svir 0.2; on 0.1 all its bytes): lower it for a model that charges less |
| `Unsupported`: "the Messages API needs max_tokens" | Set `max_tokens` on the request; the Messages API requires it |
| `Unsupported`: "the Messages API has no minimal effort" | Use `Effort::Low` |
| `Unsupported`: "the Messages API takes a JSON answer only with a schema" | Give a `Schema` in place of `ResponseFormat::Json` |
| `Unsupported`, detail "HTTP 400", from the Messages API, naming `temperature` | Hosted Claude models take no `temperature` on API version `2026-10-21`. Leave it unset |
| `Unsupported`, detail "HTTP 400", from the Messages API: "thinking.type.disabled is not supported" | The model cannot turn thinking off. Use a low effort in place of `Effort::Off` |
| `Unsupported`, detail "HTTP 400", from the Messages API: "Invalid signature in thinking block" | An assistant turn was rebuilt by hand, or an earlier message was edited. Put the `Completion` back with `request.assistant(done)` and keep the history append-only |
| `ContextOverflow` from the server | The conversation outgrew the context. Some servers say it inside a `200` stream; svir reports both the same way |
| `ContextOverflow` from mlx-vlm on every request | The server's `--max-tokens` counts toward its context limit (`MAX_KV_SIZE`) when a request sets no `max_tokens`. Set `max_tokens`, or start the server with a lower `--max-tokens` |
| `Attachment`: "the file could not be read" | The path does not exist or cannot be read; `source()` says why, `part()` which attachment |
| `Attachment`: "an image has no media type" | An extension other than `png`, `jpg`, `jpeg`, `gif`, `webp`. Add `.media_type(..)` |
| `Attachment`: "a text file is not UTF-8" | `TextFile` is for text. Send an image as `Image`; convert anything else first |
| "stream did not contain valid UTF-8", an `std::io::Error` | Not svir: the program's own input. In a terminal without `iutf8` (`stty -a`), Backspace over a non-ASCII letter erases one byte and leaves half of it. Read bytes and check them, or `stty iutf8`. A server that sends bytes that are not text is `Protocol`: "an event is not valid UTF-8" |
| `Attachment`: "a text file is not the escaped length it declares" | `TextFile::escaped_len` declared a length the file does not have, or the file changed and kept its size. Measure the whole file with `svir::body::escaped_len` |
| `Attachment`: "the file changed size after the body was built", or "the file changed after the body was built" | The file was written to between measuring and sending. On svir 0.2.1 and older these and a wrong declared length were one message: "an attachment changed after the body was built, or is not the length it declares" |
| `ResponseLimit` | A response over 64 MiB, an event over 256 KiB, or more than 64 tool calls. Raise `Limits` if that is expected |
| `done.usage` is `None` | The server does not report usage, or refused to be asked for it: `done.left_out.usage` is then `true` (svir 0.2.5) |
| An `Effort` changes nothing, and `done.left_out.reasoning` is `true` | The model refused that level, and was asked without it: on vLLM the chat template names the levels, and Qwen3.8's has no `High`. Use an effort it takes |
| Every `Effort` stops changing anything, and `done.usage` is `None` | svir 0.2.4 or earlier: after one refused level the client drops the effort and usage for every model. `cargo update -p svir`, or use an effort the server takes and a new client |
| `done.text` starts with blank lines | The server left them after the reasoning. Trim for display |
| `done.text` holds the reasoning, then `</think>` and the answer | The server has no reasoning parser, and the model's chat template opens `<think>` in the prompt. Turn the parser on: `--reasoning-parser` for vLLM |
| `done.text` is empty and `finish` is `Length` | Reasoning used the whole output budget. Raise `max_tokens`, or lower the effort |
| `done.text` is empty and `finish` is `ToolCalls` | Not a failure: the model is waiting for tool results |
| No `Event::Reasoning` from the hosted Responses API, though the model reasons | svir asks for no reasoning summary, which the latest models refuse to an unverified organization. The reasoning is kept encrypted in `done.reasoning` and goes back with `request.assistant(done)` |
| `finish` is `ContentFilter`, though the whole answer streamed | Azure's asynchronous content filter vets the answer after streaming it, and blocked part of it. Withdraw the text the user was shown |
| `finish` is `Refusal` | The model would not answer, and `done.text` is its refusal: show it. Asked for a format, OpenAI's models refuse rather than give an answer they will not put in it |
| `finish` is `SchemaMismatch` (svir 0.2.4; `Unsupported` before) | The model could not keep to the schema of a strict tool or of the response format, and the server gave up. Discard the answer and send the request again; if it keeps happening, simplify the schema |
| `parse` fails: "the answer is not whole: it finished with Length" | The output limit cut the answer off: raise `max_tokens`. With another finish named, the text is not the answer asked for either |
| `parse` fails, and `done.text` is empty | LM Studio, with reasoning on, sent the JSON as reasoning. Add `.reasoning(Effort::Off)` |
| `parse` fails on an answer that looks right | The type and the schema disagree, or no response format was set and the model wrapped the JSON in prose or a code fence. Derive the schema from the type with `Schema::of` |
| The model never calls a tool | The model has no tool support, or the description does not say when to use the tool |
| The model answers without the call `tool_choice` required | The server took the choice and did not keep it: LM Studio with `Required`, llama.cpp with a named tool, mlx-lm with any choice. svir does not check: test `done.calls` |
| A loop with a required tool call never ends with an answer | The choice stays on the request every turn. Set `.tool_choice(ToolChoice::Auto)` with the results |
| The next request after a tool call is rejected | The assistant turn or a result is missing: `request.assistant(done).tool_results(results)` |
| The same answer, whatever model is named | Some local servers answer with the loaded model when they do not know the ID. List the models |
| A request for one model is slow once, then fast | A local server loaded the model on the first request |

## Symptom to cause: at compile time

| The compiler says | Cause |
|---|---|
| No variant `System` on `Role` | The system prompt is `Request::system(..)` |
| Cannot create a non-exhaustive struct with a struct expression | Use the constructor: `Request::new`, `Tool::new`, `ToolResult::new`, `ToolResult::error`, `Schema::new`, `Usage::new` |
| Non-exhaustive patterns on `Event`, `ErrorKind`, `FinishReason`, `Part`, `ToolChoice`, `ResponseFormat` | Add a wildcard arm |
| Use of moved value: `request` | The builder takes `self`. Write `request = request.user(..)`, and pass `&request` to `complete` and `stream` |
| No method `add` on `Tools` | Enable svir's `schemars` feature, or use `add_tool` with a schema |
| No function `of` on `Schema` | Enable svir's `schemars` feature, or write the schema with `Schema::new` |
| `T: DeserializeOwned` is not satisfied, from `parse` | The type does not derive `Deserialize`, or borrows: `parse` returns an owned value, so a field is a `String`, not a `&str` |
| No method `tool_choice` or `response_format` on `Request`, no `Schema` or `ToolChoice` in the prelude | The lock file is on svir 0.1.4 or earlier: `cargo update -p svir` |
| The trait `JsonSchema` is not implemented | The caller's `schemars` is not version 1, so its derive is a different trait |
| Cannot find `Trace` in `svir::layer` | Enable the `tracing` feature |
| Cannot find `Client` in `svir` | `default-features = false` turned the `client` feature off |
| `Layer`, `Next`, `Retry`, or `Decoder` not found | They are not in the prelude: `svir::layer::..`, `svir::openai::chat::..`, `svir::openai::responses::..`, `svir::anthropic::messages::..` |
| No field or method `left_out` | The lock file is on svir 0.2.4 or earlier: `cargo update -p svir` |
| No method `request_id`, `jitter`, or `with_retryable` | The lock file is on svir 0.2.2 or earlier: `cargo update -p svir` |
| Cannot find `testing` in `svir`, or `MockServer` not found | Enable the `testing` feature (svir 0.2.2), under `[dev-dependencies]` |
| Mismatched types: expected `Client<..>`, found `Client` | A client with a custom backend is `Client<Backend>`; name the type, or make the function generic over `B: svir::http::Backend` |
| A future is not `Send`, in a `Layer` or `Toolbox` impl | Something that is not `Send` (an `Rc`, a `std::sync::MutexGuard`) is held across an `.await` |
| Expected `ToolResult`, found `Result<..>` in `Toolbox::call` | `call` returns a result for the model, never an error: turn the failure into `ToolResult::error(&call.id, message)` |
