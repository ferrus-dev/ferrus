use super::*;
use crate::nano::{
    provider::{FinishReason, ModelResponse},
    tools::{ToolCall, ToolError},
};

/// A result that is worth a quarter of what has to go at once.
const LARGE: usize = LEAST_BYTES / 4 + 512;

fn answer(calls: &[(&str, &str)]) -> Message {
    Message::Assistant {
        response: ModelResponse {
            finish: FinishReason::ToolCalls,
            text: String::new(),
            calls: calls
                .iter()
                .map(|(id, name)| ToolCall {
                    provider_call_id: (*id).into(),
                    name: (*name).into(),
                    arguments: "{}".into(),
                })
                .collect(),
            continuation: None,
        },
    }
}

fn result(id: &str, value: Value) -> Message {
    Message::Tool {
        provider_call_id: id.into(),
        outcome: ToolOutcome::Success(value),
    }
}

fn text(length: usize) -> Value {
    json!({"text":"x".repeat(length)})
}

fn output(process: &str, length: usize) -> Value {
    json!({
        "process_id":process, "completion":{"state":"exited","code":1,"success":false},
        "output_complete":true, "stdout":{"text":"x".repeat(length)}
    })
}

/// A session with one call in each answer. The results are the messages 2, 4, 6, and so on.
fn session(calls: &[(&str, Value)]) -> Vec<Message> {
    let mut messages = vec![Message::User {
        text: "The task".into(),
    }];
    for (index, (tool, value)) in calls.iter().enumerate() {
        let id = format!("call-{index}");
        messages.push(answer(&[(&id, tool)]));
        messages.push(result(&id, value.clone()));
    }
    messages
}

fn sent(messages: &[Message], end: usize) -> Vec<Message> {
    let mut sent = messages.to_vec();
    fold(messages, end, &mut sent).unwrap();
    sent
}

fn value(message: &Message) -> &Value {
    match message {
        Message::Tool {
            outcome: ToolOutcome::Success(value),
            ..
        } => value,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_latest_results_stay_and_older_ones_go_together() {
    let reads = |count| session(&vec![("read_file", text(LARGE)); count]);
    // Five stay, and the three before them are not worth it yet.
    for count in 0..=8 {
        assert_eq!(next(&reads(count), 0, 0, false), 0, "{count}");
    }

    let messages = reads(9);
    let end = next(&messages, 0, 0, false);
    let sent = sent(&messages, end);
    assert_eq!(count(&messages, end), 4);
    for (index, message) in messages.iter().enumerate() {
        let is_old = matches!(index, 2 | 4 | 6 | 8);
        assert_eq!(sent[index] != *message, is_old, "{index}");
    }
    assert_eq!(
        value(&sent[2]),
        &json!({"kind":"old_result", "note":"Removed to save room. Call read_file again if you need it."})
    );

    // Until there is enough again, a request begins as the last one did.
    let more = reads(12);
    assert_eq!(next(&more, end, 0, false), end);
    let folded = super::tests::sent(&more, end);
    assert_eq!(folded[..messages.len()], sent[..]);
    assert!(next(&reads(13), end, 0, false) > end);
}

#[test]
fn a_request_that_does_not_fit_waits_for_nothing() {
    let messages = session(&vec![("exec", output("p1", 2048)); 7]);
    assert_eq!(next(&messages, 0, 0, false), 0);
    let end = next(&messages, 0, 0, true);
    assert_eq!(count(&messages, end), 2);
    // Nothing is left that would make room.
    assert_eq!(next(&messages, end, 0, true), end);
}

#[test]
fn what_the_model_has_not_seen_stays() {
    let names: Vec<_> = (0..12).map(|index| format!("call-{index}")).collect();
    let calls: Vec<_> = names.iter().map(|id| (id.as_str(), "read_file")).collect();
    let mut messages = vec![
        Message::User {
            text: "The task".into(),
        },
        answer(&calls),
    ];
    messages.extend(names.iter().map(|id| result(id, text(LARGE))));
    for at_once in [false, true] {
        assert_eq!(count(&messages, next(&messages, 0, 0, at_once)), 0);
    }

    messages.push(answer(&[]));
    assert_eq!(count(&messages, next(&messages, 0, 0, false)), 7);
}

#[test]
fn messages_in_a_summary_do_not_count() {
    let messages = session(&vec![("read_file", text(LARGE)); 12]);
    assert!(next(&messages, 0, 0, false) > 0);
    // Three of the seven old ones are left, and they are not worth it.
    assert_eq!(next(&messages, 0, 9, false), 0);
}

#[test]
fn only_what_can_be_read_again_goes() {
    let mut calls = vec![
        ("exec", output("p1", LARGE)),
        ("read_process", output("p2", LARGE)),
        ("read_output", text(LARGE)),
        ("search_text", text(LARGE)),
        ("repository_fallback", text(LARGE)),
        // What a session is about, what may have an effect, and what is short.
        ("read_spec_changes", text(LARGE)),
        ("read_artifact", text(LARGE)),
        ("definition_context", text(LARGE)),
        ("load_instructions", text(LARGE)),
        ("check", text(LARGE)),
        ("mcp_server_tool", text(LARGE)),
        ("read_file", text(64)),
    ];
    calls.extend(vec![("read_file", text(64)); KEEP]);
    let mut messages = session(&calls);
    let error = Message::Tool {
        provider_call_id: "failed".into(),
        outcome: ToolOutcome::Failed(ToolError::arguments("No such file.")),
    };
    messages.splice(1..1, [answer(&[("failed", "read_file")]), error]);
    let end = next(&messages, 0, 0, false);
    let sent = sent(&messages, end);
    let changed: Vec<_> = (0..messages.len())
        .filter(|index| sent[*index] != messages[*index])
        .collect();
    assert_eq!(changed, [4, 6, 8, 10, 12]);
}

#[test]
fn an_old_command_says_how_it_ended_and_where_its_output_is() {
    let messages = session(&vec![("exec", output("session-1-p4", LARGE)); 12]);
    let sent = sent(&messages, next(&messages, 0, 0, false));
    let folded = value(&sent[2]);
    assert_eq!(
        folded["completion"],
        json!({"state":"exited","code":1,"success":false})
    );
    assert_eq!(folded["stdout"], json!({"handle":"session-1-p4-stdout"}));
    // It wrote nothing there.
    assert!(folded.get("stderr").is_none());
    assert!(serde_json::to_vec(folded).unwrap().len() < SHORT);
}

#[test]
fn a_folded_result_is_the_same_whatever_the_host_says_of_it() {
    let messages = session(&vec![("read_file", text(LARGE)); 9]);
    let end = next(&messages, 0, 0, false);
    let mut replaced = messages.clone();
    replaced[2] = result("call-0", json!({"kind":"evidence_unavailable"}));
    replaced[18] = result("call-8", json!({"kind":"evidence_unavailable"}));
    let late = replaced[18].clone();
    fold(&messages, end, &mut replaced).unwrap();
    assert_eq!(replaced[2], sent(&messages, end)[2]);
    assert_eq!(replaced[18], late);
    assert!(fold(&messages, messages.len() + 1, &mut replaced).is_err());
}
