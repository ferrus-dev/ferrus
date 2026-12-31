//! Tests for the APIs of the services: their addresses, headers, and what goes back to them.

use super::*;
use crate::{
    bridge::{ProviderKind, Secret},
    nano::config::{Access, Api, Others},
};
use client::auto::AUTO;
use std::sync::Arc;

/// The stream of an API that names each event.
fn events(events: &[Value]) -> String {
    let event = |event: &Value| {
        let name = event["type"].as_str().unwrap();
        format!("event: {name}\ndata: {event}\n\n")
    };
    events.iter().map(event).collect()
}

/// What Claude sends for these blocks.
fn claude(blocks: &[(Value, Value)], stop: &str) -> String {
    let usage = json!({ "input_tokens": 5, "cache_read_input_tokens": 90, "output_tokens": 1 });
    let mut all = vec![json!({ "type": "message_start", "message": { "usage": usage } })];
    for (index, (start, deltas)) in blocks.iter().enumerate() {
        let start =
            json!({ "type": "content_block_start", "index": index, "content_block": start });
        all.push(start);
        for delta in deltas.as_array().unwrap() {
            all.push(json!({ "type": "content_block_delta", "index": index, "delta": delta }));
        }
        all.push(json!({ "type": "content_block_stop", "index": index }));
    }
    let usage = json!({ "output_tokens": 7 });
    all.push(json!({ "type": "message_delta", "delta": { "stop_reason": stop }, "usage": usage }));
    all.push(json!({ "type": "message_stop" }));
    events(&all)
}

fn thinking(signature: &str) -> (Value, Value) {
    let deltas = json!([
        { "type": "thinking_delta", "thinking": "Let me see." },
        { "type": "signature_delta", "signature": signature },
    ]);
    let start = json!({ "type": "thinking", "thinking": "", "signature": "" });
    (start, deltas)
}

fn looks_up(signature: &str) -> String {
    let call = json!({ "type": "tool_use", "id": "call-1", "name": "lookup", "input": {} });
    let input = json!([{ "type": "input_json_delta", "partial_json": "{\"value\":1}" }]);
    claude(&[thinking(signature), (call, input)], "tool_use")
}

fn says(text: &str) -> String {
    let start = json!({ "type": "text", "text": "" });
    let deltas = json!([{ "type": "text_delta", "text": text }]);
    claude(&[(start, deltas)], "end_turn")
}

fn service(url: &str, kind: ProviderKind, api: Api) -> Config {
    let mut config = config(url.trim_end_matches("/v1"));
    config.access = Access {
        id: Some("fixture".into()),
        kind,
        api,
        key: Some(Secret("fixture-key".into())),
        ..Access::default()
    };
    config
}

async fn answer(client: &mut ModelClient, request: ModelRequest) -> (ModelResponse, Usage) {
    client.start(request).await.unwrap();
    loop {
        match client.next_event().await.unwrap().unwrap() {
            ProviderEvent::Completed { response, usage } => return (response, usage.unwrap()),
            _ => continue,
        }
    }
}

/// The request after an answer that called the tool.
fn after(mut request: ModelRequest, response: ModelResponse, result: u64) -> ModelRequest {
    let call = response.calls[0].provider_call_id.clone();
    request.messages.push(Message::Assistant { response });
    request.messages.push(Message::Tool {
        provider_call_id: call,
        outcome: ToolOutcome::Success(json!({ "answer": result })),
    });
    request
}

fn has_thinking(body: &Value, message: usize) -> bool {
    let blocks = body["messages"][message]["content"].as_array().unwrap();
    blocks.iter().any(|block| block["type"] == "thinking")
}

#[tokio::test]
async fn claude_gets_its_thinking_back_only_behind_the_same_messages() {
    let answers = [
        looks_up("first"),
        looks_up("second"),
        says("42"),
        says("42"),
    ];
    let (url, server) = server(answers.iter().map(|wire| Reply::stream(wire)).collect()).await;
    let config = service(&url, ProviderKind::Anthropic, Api::Messages);
    let mut client = ModelClient::new(config).unwrap();
    let (first, usage) = answer(&mut client, request()).await;
    assert_eq!(first.finish, FinishReason::ToolCalls);
    assert_eq!(usage.cached_input_tokens, Some(90));
    let one = after(request(), first, 1);
    let (second, _) = answer(&mut client, one.clone()).await;
    let two = after(one, second, 2);
    answer(&mut client, two.clone()).await;

    // Nano shortens an old result, and all that was thought after it is of another history.
    let mut short = two.clone();
    let Message::Tool { outcome, .. } = &mut short.messages[2] else {
        panic!("not a result");
    };
    *outcome = ToolOutcome::Success(json!("shortened"));
    answer(&mut client, short).await;

    let seen = server.await.unwrap();
    let (headers, body) = &seen[0];
    let headers = headers.to_ascii_lowercase();
    assert!(headers.starts_with("post /v1/messages "), "{headers}");
    assert!(headers.contains("authorization: bearer fixture-key"));
    assert!(!headers.contains("x-initiator"));
    assert_eq!(body["max_tokens"], 4096);
    assert!(body["temperature"].is_null());
    assert!(body.to_string().contains("cache_control"));
    let sent = |request: usize, message: usize| has_thinking(&seen[request].1, message);
    assert!(sent(1, 1));
    assert!(sent(2, 1) && sent(2, 3));
    assert!(sent(3, 1) && !sent(3, 3));
    let block = &seen[1].1["messages"][1]["content"][0];
    assert_eq!(block["signature"], "first");
    assert_eq!(block["thinking"], "Let me see.");

    // Neither another model nor another API gets it.
    let choice = ModelChoice {
        provider: Some("fixture".into()),
        model: "other".into(),
        reasoning_effort: Some(ReasoningEffort::Minimal),
    };
    client.choose(choice);
    let body: Value = serde_json::from_slice(&client.body(two.clone()).unwrap()).unwrap();
    assert!(!has_thinking(&body, 1) && !has_thinking(&body, 3));
    for api in [Api::Chat, Api::Responses] {
        let client = ModelClient::new(service(&url, ProviderKind::Openai, api)).unwrap();
        let body = String::from_utf8(client.body(two.clone()).unwrap()).unwrap();
        assert!(!body.contains("Let me see") && body.contains("call-1"));
    }
}

#[test]
fn claude_caches_the_instructions_and_finds_the_end_of_the_last_request() {
    let config = service(
        "http://127.0.0.1:1/v1",
        ProviderKind::Anthropic,
        Api::Messages,
    );
    let client = ModelClient::new(config).unwrap();
    let marked = |request: &ModelRequest| {
        let body = client.body(request.clone()).unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert!(body["system"].to_string().contains("cache_control"));
        assert!(body["cache_control"].is_object());
        // The API takes four at most.
        assert!(body.to_string().matches("cache_control").count() <= 4);
        let messages = body["messages"].as_array().unwrap().iter().enumerate();
        let marked = messages.filter(|(_, message)| message.to_string().contains("cache_control"));
        marked.map(|(index, _)| index).collect::<Vec<_>>()
    };
    let mut request = request();
    let text = "Answer in one word.".into();
    request.messages.insert(0, Message::System { text });
    assert!(marked(&request).is_empty());

    let calls = |count: usize| ModelResponse {
        finish: FinishReason::ToolCalls,
        text: String::new(),
        calls: (0..count)
            .map(|index| ToolCall {
                provider_call_id: format!("call-{index}"),
                name: "lookup".into(),
                arguments: "{}".into(),
            })
            .collect(),
        continuation: None,
    };
    let result = |index: usize| Message::Tool {
        provider_call_id: format!("call-{index}"),
        outcome: ToolOutcome::Success(json!(index)),
    };
    // The question of the user, where the first request ended.
    let response = calls(12);
    request.messages.push(Message::Assistant { response });
    request.messages.extend((0..12).map(result));
    assert_eq!(marked(&request), [0]);
    // The results, where the second one did.
    let response = calls(1);
    request.messages.push(Message::Assistant { response });
    request.messages.push(result(0));
    assert_eq!(marked(&request), [2]);
}

#[tokio::test]
async fn a_refusal_is_an_answer() {
    let (url, server) = server(vec![Reply::stream(&claude(&[], "refusal"))]).await;
    let config = service(&url, ProviderKind::Anthropic, Api::Messages);
    let mut client = ModelClient::new(config).unwrap();
    let (response, _) = answer(&mut client, request()).await;
    assert_eq!(response.finish, FinishReason::Stop);
    assert!(response.text.contains("refused"));
    server.await.unwrap();

    // Without any text or thinking there still has to be a message.
    let mut request = request();
    let response = ModelResponse {
        text: String::new(),
        ..response
    };
    request.messages.push(Message::Assistant { response });
    request.messages.push(Message::User {
        text: "Go on".into(),
    });
    let body: Value = serde_json::from_slice(&client.body(request).unwrap()).unwrap();
    let blocks = body["messages"][1]["content"].to_string();
    assert!(blocks.contains("There was no answer"), "{blocks}");
}

#[tokio::test]
async fn openai_gets_its_encrypted_reasoning_back() {
    let reasoning = json!({
        "id": "rs_1", "type": "reasoning", "encrypted_content": "fixture-sealed",
        "summary": [{ "type": "summary_text", "text": "Look it up" }],
    });
    let call = |status: &str, arguments: &str| {
        json!({
            "id": "fc_1", "type": "function_call", "status": status, "call_id": "call-1",
            "name": "lookup", "arguments": arguments,
        })
    };
    let done = call("completed", "{\"value\":1}");
    let usage = json!({
        "input_tokens": 95, "input_tokens_details": { "cached_tokens": 90 },
        "output_tokens": 7, "output_tokens_details": { "reasoning_tokens": 3 },
        "total_tokens": 102,
    });
    let output = json!([reasoning, done]);
    let completed = json!({ "status": "completed", "output": output, "usage": usage });
    let wire = events(&[
        json!({ "type": "response.created", "response": { "status": "in_progress" } }),
        json!({ "type": "response.output_item.added", "output_index": 0, "item": reasoning }),
        json!({ "type": "response.output_item.done", "output_index": 0, "item": reasoning }),
        json!({ "type": "response.output_item.added", "output_index": 1, "item": call("in_progress", "") }),
        json!({
            "type": "response.function_call_arguments.delta", "item_id": "fc_1",
            "output_index": 1, "delta": "{\"value\":1}",
        }),
        json!({
            "type": "response.function_call_arguments.done", "item_id": "fc_1",
            "output_index": 1, "arguments": "{\"value\":1}",
        }),
        json!({ "type": "response.output_item.done", "output_index": 1, "item": done }),
        json!({ "type": "response.completed", "response": completed }),
    ]);
    let (url, server) = server(vec![Reply::stream(&wire), Reply::stream(&wire)]).await;
    let config = service(&url, ProviderKind::Openai, Api::Responses);
    let mut client = ModelClient::new(config).unwrap();
    let (first, usage) = answer(&mut client, request()).await;
    assert_eq!(usage.cached_input_tokens, Some(90));
    assert_eq!(usage.reasoning_tokens, Some(3));
    let next = after(request(), first, 1);
    answer(&mut client, next).await;

    let seen = server.await.unwrap();
    assert!(seen[0].0.starts_with("POST /v1/responses "));
    let body = &seen[1].1;
    assert_eq!(body["store"], false);
    let items = body["input"].as_array().unwrap();
    let sealed = items.iter().find(|item| item["type"] == "reasoning");
    assert_eq!(sealed.unwrap()["encrypted_content"], "fixture-sealed");
}

#[tokio::test]
async fn copilot_has_its_own_paths_and_learns_who_asks() {
    for (api, path, wire) in [
        (Api::Chat, "/chat/completions", TOOLS.to_owned()),
        (Api::Messages, "/v1/messages", looks_up("first")),
    ] {
        let (url, server) = server(vec![Reply::stream(&wire), Reply::stream(&wire)]).await;
        let config = service(&url, ProviderKind::GithubCopilot, api);
        let mut client = ModelClient::new(config).unwrap();
        client.start(request()).await.unwrap();
        let response = loop {
            if let ProviderEvent::Completed { response, .. } =
                client.next_event().await.unwrap().unwrap()
            {
                break response;
            }
        };
        client.start(after(request(), response, 1)).await.unwrap();
        client.cancel();

        let seen = server.await.unwrap();
        for ((headers, _), who) in seen.iter().zip(["user", "agent"]) {
            let headers = headers.to_ascii_lowercase();
            assert!(headers.starts_with(&format!("post {path} ")), "{headers}");
            for header in [
                &format!("x-initiator: {who}"),
                "copilot-integration-id: copilot-developer-cli",
                "x-github-api-version: 2026-08-01",
                "openai-intent: conversation-edits",
                "user-agent: ferrus/",
                "authorization: bearer fixture-key",
            ] {
                assert!(headers.contains(header), "{header} is not in {headers}");
            }
        }
    }
}

#[tokio::test]
async fn copilot_picks_the_model_of_auto() {
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let pick = |model: &str, token: &str, seconds: u64| {
        let pick = json!({
            "session_token": token, "expires_at": now + seconds,
            "selected_model": { "id": model, "name": "Picked" },
        });
        Reply {
            headers: "Content-Type: application/json\r\n",
            ..Reply::stream(&pick.to_string())
        }
    };
    let (url, server) = server(vec![
        pick("claude", "session-1", 3600),
        Reply::stream(&looks_up("first")),
        Reply::stream(&says("42")),
        // This one ends before the next request.
        Reply::failure(403, "expired"),
        pick("gpt-4o", "session-2", 60),
        Reply::stream(TOOLS),
        Reply::failure(429, "slow"),
    ])
    .await;
    let mut config = service(&url, ProviderKind::GithubCopilot, Api::Chat);
    config.model = AUTO.into();
    config.access.apis = vec![("claude".into(), Api::Messages)];
    let mut client = ModelClient::new(config).unwrap();
    let (first, _) = answer(&mut client, request()).await;
    let next = after(request(), first, 1);
    answer(&mut client, next.clone()).await;
    // The journal has what the user chose.
    assert_eq!(client.settings().unwrap().model, AUTO);
    let refused = client.start(next.clone()).await.unwrap_err();
    assert_eq!(refused.kind, ProviderErrorKind::Authentication);
    client.start(next.clone()).await.unwrap();
    client.cancel();
    let limited = client.start(next).await.unwrap_err();
    assert_eq!(limited.kind, ProviderErrorKind::RateLimited);
    assert!(limited.retryable);

    let seen = server.await.unwrap();
    let seen: Vec<_> = seen
        .iter()
        .map(|(headers, body)| (headers.to_ascii_lowercase(), body))
        .collect();
    let asked = [
        "/auto",
        "/v1/messages",
        "/v1/messages",
        "/v1/messages",
        "/auto",
        "/chat/completions",
        "/auto",
    ];
    for ((headers, _), path) in seen.iter().zip(asked) {
        assert!(headers.starts_with(&format!("post {path} ")), "{headers}");
        assert!(headers.contains("authorization: bearer fixture-key"));
        assert!(headers.contains("x-github-api-version: 2026-08-01"));
        assert!(headers.contains("copilot-integration-id: copilot-developer-cli"));
        assert_eq!(headers.contains("copilot-session-token"), path != "/auto");
    }
    assert!(!seen[0].1["prompt"].as_str().unwrap().is_empty());
    assert_eq!(seen[1].1["model"], "claude");
    assert!(seen[1].0.contains("copilot-session-token: session-1"));
    assert!(has_thinking(seen[2].1, 1));
    assert_eq!(seen[5].1["model"], "gpt-4o");
    assert!(seen[5].0.contains("copilot-session-token: session-2"));
    assert!(!seen[5].1.to_string().contains("Let me see"));
}

#[tokio::test]
async fn a_session_goes_on_with_a_model_of_another_provider() {
    let (local, local_server) = server(vec![Reply::stream(TOOLS)]).await;
    let (hosted, hosted_server) = server(vec![Reply::stream(&says("42"))]).await;
    let mut config = config(&local);
    config.access.id = Some("local".into());
    let find = move |choice: &ModelChoice| {
        anyhow::ensure!(choice.provider.as_deref() == Some("fixture"), "gone");
        let mut config = service(&hosted, ProviderKind::Anthropic, Api::Messages);
        config.model.clone_from(&choice.model);
        config.max_output_tokens = Some(1000);
        config.access.others = None;
        Ok(config)
    };
    config.access.others = Some(Others(Arc::new(find)));
    let mut client = ModelClient::new(config).unwrap();
    let (first, _) = {
        client.start(request()).await.unwrap();
        loop {
            if let ProviderEvent::Completed { response, usage } =
                client.next_event().await.unwrap().unwrap()
            {
                break (response, usage);
            }
        }
    };
    let next = after(request(), first, 1);
    client.choose(ModelChoice {
        provider: Some("fixture".into()),
        model: "claude".into(),
        reasoning_effort: None,
    });
    let settings = client.settings().unwrap();
    assert_eq!(settings.provider.as_deref(), Some("fixture"));
    assert_eq!(settings.model, "claude");
    assert_eq!(settings.base_url, "");
    let (response, _) = answer(&mut client, next).await;
    assert_eq!(response.text, "42");
    assert!(!local_server.await.unwrap()[0].0.contains("fixture-key"));
    let seen = hosted_server.await.unwrap();
    assert_eq!(seen[0].1["model"], "claude");
    assert_eq!(seen[0].1["max_tokens"], 1000);
}

#[tokio::test]
async fn a_model_that_is_gone_is_not_asked() {
    let mut config = config("http://127.0.0.1:9/v1");
    let find = |_: &ModelChoice| anyhow::bail!("gone");
    config.access.others = Some(Others(Arc::new(find)));
    let mut client = ModelClient::new(config).unwrap();
    client.choose(ModelChoice {
        provider: Some("gone".into()),
        model: "claude".into(),
        reasoning_effort: None,
    });
    let error = client.start(request()).await.unwrap_err();
    assert_eq!(error.kind, ProviderErrorKind::Authentication);
}
