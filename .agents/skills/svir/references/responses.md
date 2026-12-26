# The OpenAI Responses API

`Client::openai_responses(url)` (svir 0.2.2) talks to the OpenAI Responses
API, behind the same `Request`, `Event`, and `Completion` as Chat
Completions. Code written for one runs against the other with another
constructor. Everything else in the other references holds, with the
differences below.

## Contents

- [A call](#a-call)
- [The client](#the-client)
- [What a request says](#what-a-request-says)
- [Reasoning, and sending it back](#reasoning-and-sending-it-back)
- [The answer](#the-answer)
- [Errors](#errors)
- [Compatible servers](#compatible-servers)

## A call

```rust
use svir::prelude::*;

async fn ask(model: &str) -> Result<(), Error> {
    let client = Client::openai_responses("https://api.openai.com")
        .api_key_env("OPENAI_API_KEY")
        .build()?;
    let request = Request::new(model)
        .reasoning(Effort::High)
        .user("Why do rivers meander?");

    let mut stream = client.stream(&request).await?;
    while let Some(event) = stream.next().await {
        match event? {
            Event::Text(piece) => print!("{piece}"),
            Event::Completed(done) => println!("\n{:?}", done.usage),
            _ => {}
        }
    }

    Ok(())
}
```

The hosted API is HTTPS: on the built-in transport the crate needs
`features = ["tls-ring"]` or `["tls-aws-lc"]`, or `build()` fails with
`Config`.

## The client

| | |
|---|---|
| Server | The URL given, with or without `/v1`: `https://api.openai.com`, or a local server that serves `/v1/responses`. No default |
| Key | `api_key`, `api_key_env`, `api_key_file`, sent as `Authorization: Bearer` |
| Storage | Every request carries `store: false`; there is no way to change it |
| Compatibility handling | None: each request is sent once, with only what the request set |
| Model listing | `GET /v1/models`, as for Chat Completions |

```rust
use svir::prelude::*;

fn local() -> Result<Client, Error> {
    // LM Studio serves the Responses API next to Chat Completions.
    Client::openai_responses("http://127.0.0.1:1234").build()
}
```

## What a request says

| | Responses API |
|---|---|
| `system(..)` | `instructions` |
| `max_tokens(n)` | `max_output_tokens`; optional. OpenAI rejects fewer than 16 with 400 |
| Parts | One `input` item per user message, its parts in order: text and text files as `input_text`, an image as `input_image` with a data URL |
| Tool results | A `function_call_output` item each; a failed one gets the `error: ` prefix, as in Chat Completions |
| Tools | Function tools only. `strict` is always sent, `false` unless the tool is strict (svir 0.2.4): left out, as before, the API makes the schema strict where it can. The built-in tools (web search, file search, a code interpreter, MCP) are not sent |
| `reasoning(effort)` | `reasoning.effort`: `Off` as `none`, every other level by its name, `Minimal` included. No `reasoning.summary` is asked for |
| `tool_choice(..)` | `"none"`, `"required"`, `{type: "function", name}`; `Auto` sends nothing |
| `response_format(..)` | `text.format`: `{type: "json_schema", name, schema}` (with `strict` only when set), or `{type: "json_object"}` for `Json` |
| `temperature(..)` | Sent as set |
| `send_reasoning(..)`, `include_usage(..)` | Not read: Responses reasoning always goes back, usage is always reported |

The conversation goes back whole with every request. What needs state on the
server is out of scope: `previous_response_id`, `conversation`, `background`,
compaction, stored prompts.

## Reasoning, and sending it back

A reasoning item is kept in `Completion::reasoning` with
`ReasoningSource::Encrypted`: its encrypted content as `signature`, its ID as
`Reasoning::id`. svir asks for no summary, since the latest models refuse
one to an organization that has not been verified, so the hosted API streams
nothing for it and its `text` is empty. A server that returns the reasoning
in the clear (LM Studio) streams it as `Event::Reasoning`, and `text` holds
it.

The answer goes back item for item: `Completion::parts` keeps the order, and
`request.assistant(done)` uses it. With nothing stored on the server, that is
how reasoning reaches the next turn, and the API asks for a call's reasoning
with its result. A tool loop needs nothing more:

```rust
use svir::prelude::*;

async fn answer(client: &Client, tools: &Tools, mut request: Request) -> Result<Completion, Error> {
    for _ in 0..8 {
        let done = client.complete(&request).await?;
        if done.calls.is_empty() {
            return Ok(done);
        }

        let results = tools.call_all(&done.calls).await;
        // The text, the reasoning items with their IDs, and the calls, as they came.
        request = request.assistant(done).tool_results(results);
    }

    Err(Error::new(ErrorKind::Unsupported).with_detail("the model kept calling tools"))
}
```

* **Never rebuild a model turn by hand** with `Message::assistant(text)`: the
  reasoning items and the call IDs are lost, and the next turn has neither.
* Responses reasoning goes back to the Responses API whatever
  `send_reasoning` says, and never to Chat Completions or the Messages API;
  their reasoning never goes to it.

## The answer

| The stream ends with | `FinishReason` |
|---|---|
| `response.completed` | `Stop`, or `ToolCalls` for an answer of calls |
| `response.completed` with a refusal | `Refusal`, with the refusal as the text |
| `response.incomplete`, `max_output_tokens` | `Length` |
| `response.incomplete`, `content_filter` | `ContentFilter` |
| `response.incomplete`, another reason | `Unsupported` |

`Usage::input` counts the whole prompt, cached tokens included, and
`cache_read` and `cache_write` say how many those were (svir 0.2.4);
`reasoning` is `output_tokens_details.reasoning_tokens`. An event type svir
does not know is skipped in both modes; an unknown output item or content part
type is `Unsupported` in strict mode and skipped in lenient mode.

## Errors

| The API says | `ErrorKind` |
|---|---|
| `response.failed`, or an `error` event, after the stream began | `Server`, or `ContextOverflow` when it says so |

Statuses map as for any server; see `errors.md`.

## Compatible servers

LM Studio serves `/v1/responses`. With Qwen3.8 it streams the reasoning in
the clear (`reasoning_text`, no encrypted content) and takes it back, so a
tool loop completes. A call's arguments arrive whole when the call is done.
An answer cut off at `max_output_tokens` ends as `completed`, so svir reports
`Stop`. It drops `text.format`: a schema request is answered in prose, where
Chat Completions on the same server holds to the schema.
