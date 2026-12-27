//! Tests for limits.

use super::*;

#[tokio::test]
async fn truncated_calls_never_execute_and_continuation_can_make_progress() {
    let mut truncated = response("Partial", vec![call("discarded", 1)]);
    if let ProviderEvent::Completed { response, .. } = &mut truncated {
        response.finish = FinishReason::Length;
        response.calls[0].arguments = "{\"value\":".into();
    }

    let (_dir, mut engine) = setup(
        scripted(vec![
            truncated,
            response("", vec![call("complete", 2)]),
            response("Done", vec![]),
        ]),
        limits(),
    );
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::ModelFinished);
    assert_eq!(end.budget.model_turns, 3);
    assert_eq!(end.budget.tool_calls, 1);
    assert_eq!(*engine.tools.effects.lock().unwrap(), ["call-1"]);
    let messages = &engine.provider.requests[1].messages;
    assert!(
        matches!(&messages[1], Message::Assistant { response } if response.finish == FinishReason::Length && response.calls.is_empty() && response.text == "Partial")
    );
    assert!(
        matches!(&messages[2], Message::User { text } if text.contains("No tools from that response were executed"))
    );
    let replay = Replay::from_records(&engine.host.records).unwrap();
    assert!(replay.unknown_effects.is_empty());
    assert!(replay.checkpoint_ready());
    assert_eq!(replay.budget, end.budget);
    let first = engine
        .host
        .records
        .iter()
        .position(|record| {
            matches!(&record.event,
        SessionEvent::ModelCompleted { response, .. } if response.finish == FinishReason::Length)
        })
        .unwrap();
    assert_eq!(
        Replay::from_records(&engine.host.records[..=first])
            .unwrap()
            .messages,
        engine.provider.requests[1].messages
    );
}

#[tokio::test]
async fn repeated_truncated_responses_stop_at_no_progress_without_executing_calls() {
    let events = (0..3)
        .map(|_| {
            let mut event = response("Partial", vec![call("duplicate", 1), call("duplicate", 2)]);
            if let ProviderEvent::Completed { response, .. } = &mut event {
                response.finish = FinishReason::Length;
            }

            event
        })
        .collect();
    let (_dir, mut engine) = setup(scripted(events), limits());
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::Limit(LimitKind::NoProgress));
    assert_eq!(end.budget.model_turns, 3);
    assert_eq!(end.budget.tool_calls, 0);
    assert_eq!(end.budget.retries, 0);
    assert!(engine.tools.effects.lock().unwrap().is_empty());
    let replay = Replay::from_records(&engine.host.records).unwrap();
    assert!(replay.checkpoint_ready());
    assert_eq!(replay.budget, end.budget);
}

#[tokio::test]
async fn uncompactable_request_reports_session_token_limit() {
    let provider = scripted(vec![response("Done", vec![])]);
    let input = provider
        .estimate_input_tokens(&ModelRequest {
            messages: vec![Message::User {
                text: "Implement a fixture task".into(),
            }],
            tools: FakeTools::default().descriptors(),
            max_output_tokens: 12,
        })
        .unwrap();
    let mut bounds = limits();
    bounds.tokens = Some(input - 1);
    let (_dir, mut engine) = setup(provider, bounds);
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::Limit(LimitKind::Tokens));
    assert!(engine.provider.requests.is_empty());
}

#[tokio::test]
async fn uncompactable_request_reports_serialized_context_limit() {
    let mut bounds = limits();
    bounds.context_bytes = 64;
    let (_dir, mut engine) = setup(scripted(vec![response("Done", vec![])]), bounds);
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::Limit(LimitKind::ContextBytes));
    assert!(engine.provider.requests.is_empty());
}

#[tokio::test]
async fn interactive_user_turns_reset_loop_tracking_and_preserve_session_budgets() {
    for fail in [false, true] {
        let provider = scripted(
            (0..5)
                .flat_map(|turn| {
                    [
                        response(
                            "",
                            vec![call(&format!("{turn}-a"), 1), call(&format!("{turn}-b"), 1)],
                        ),
                        response("Request completed.", vec![]),
                    ]
                })
                .collect(),
        );
        let (_dir, base) = setup(provider, limits());
        let (sender, commands) = tokio::sync::mpsc::channel(8);
        let journal = InteractiveJournal {
            inner: base.journal,
            commands: Some(commands),
            sender,
            interactive: true,
            waits: 0,
            user_requests: 5,
            fail_input: false,
            inject_steering: false,
        };
        let mut identity = identity();
        identity.task_id = None;
        let mut engine = Engine::new(
            identity,
            limits(),
            base.provider,
            base.tools,
            base.host,
            journal,
        )
        .unwrap();
        engine.tools.fail = fail;
        let end = engine
            .run(
                SessionCommand::Start {
                    input: "Workspace constraints".into(),
                },
                &Cancellation::default(),
            )
            .await
            .unwrap();
        assert_eq!(end.reason, EndReason::Cancelled, "failed tools: {fail}");
        assert!(end.durable);
        assert_eq!(end.budget.model_turns, 10);
        assert_eq!(end.budget.tool_calls, 10);
        assert_eq!(end.budget.reported_input_tokens, 100);
        assert_eq!(end.budget.reported_output_tokens, 50);
        let records = &engine.host.records;
        assert_eq!(
            records
                .iter()
                .filter(|r| matches!(r.event, SessionEvent::UserInput { .. }))
                .count(),
            5
        );
        for (index, record) in records.iter().enumerate() {
            if matches!(record.event, SessionEvent::UserInput { .. }) {
                assert_eq!(record.budget.no_progress, 0);
                if index > 0 {
                    let before = &records[index - 1].budget;
                    assert_eq!(record.budget.model_turns, before.model_turns);
                    assert_eq!(record.budget.tool_calls, before.tool_calls);
                    assert_eq!(record.budget.tokens(), before.tokens());
                    assert_eq!(record.budget.retries, before.retries);
                }
            }
        }

        // Repetition and failures still accumulate within each individual request.
        let progress: Vec<_> = records
            .iter()
            .filter(|r| matches!(r.event, SessionEvent::ToolResult { .. }))
            .map(|r| r.budget.no_progress)
            .collect();
        assert_eq!(
            progress,
            if fail {
                vec![1, 2].repeat(5)
            } else {
                vec![0, 1].repeat(5)
            }
        );
        let replay = Replay::from_records(records).unwrap();
        assert_eq!(replay.budget, end.budget);
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_configured_time_limit_ends_a_wait_for_the_user() {
    for limit in [None, Some(60_000)] {
        let (_dir, base) = setup(scripted(vec![]), limits());
        let (_typing, commands) = tokio::sync::mpsc::channel(8);
        let (sender, _unheard) = tokio::sync::mpsc::channel(8);
        let journal = InteractiveJournal {
            inner: base.journal,
            commands: Some(commands),
            sender,
            interactive: true,
            waits: 0,
            user_requests: 0,
            fail_input: false,
            inject_steering: false,
        };
        let mut identity = identity();
        identity.task_id = None;
        let limits = Limits {
            elapsed_ms: limit,
            ..limits()
        };
        let mut engine = Engine::new(
            identity,
            limits,
            base.provider,
            base.tools,
            base.host,
            journal,
        )
        .unwrap();
        let cancellation = Cancellation::default();
        let waited = std::time::Duration::from_secs(8 * 60 * 60);
        let user = async {
            tokio::time::sleep(waited).await;
            cancellation.cancel();
        };
        let (end, ()) = tokio::join!(run(&mut engine, &cancellation), user);
        let expected = match limit {
            Some(_) => EndReason::Limit(LimitKind::Elapsed),
            None => EndReason::Cancelled,
        };
        assert_eq!(end.reason, expected);
        assert_eq!(
            end.budget.elapsed_ms >= waited.as_millis() as u64,
            limit.is_none()
        );
    }
}

#[tokio::test]
async fn without_configured_limits_only_the_work_ends_a_session() {
    // More than the turns, tool calls, and stored checkpoints once allowed by default.
    let turns = 260;
    let mut script: Vec<_> = (0..turns)
        .map(|turn| response("", vec![call("edit", turn)]))
        .collect();
    script.push(response("Done", vec![]));
    let (_dir, mut engine) = setup(scripted(script), Limits::default());
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::ModelFinished);
    assert!(end.durable);
    assert_eq!(end.budget.tool_calls, turns as u64);
}

#[tokio::test]
async fn a_model_has_several_tries_to_correct_a_call() {
    let wrong = |id: &str| {
        let mut call = call(id, 1);
        call.arguments = "{}".into();
        response("", vec![call])
    };
    let mut turns: Vec<_> = ["a", "b", "c", "d", "e"].map(wrong).into();
    turns.push(response("", vec![call("right", 1)]));
    turns.push(response("Done", vec![]));
    let (_dir, mut engine) = setup(scripted(turns), Limits::default());
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::ModelFinished);
    assert_eq!(engine.tools.effects.lock().unwrap().len(), 1);

    let answers = serde_json::to_string(&engine.provider.requests[1].messages).unwrap();
    assert!(answers.contains("value is missing."), "{answers}");
}

#[tokio::test(start_paused = true)]
async fn an_empty_answer_is_not_asked_for_again() {
    let (_dir, mut engine) = setup(
        scripted(vec![
            response("", vec![]),
            response(" ", vec![]),
            response("Done", vec![]),
        ]),
        limits(),
    );
    let began = tokio::time::Instant::now();
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::ModelFinished);
    // The server gets a moment, and a longer one the second time.
    assert!(began.elapsed() >= Duration::from_millis(250 + 500));
    let requests = &engine.provider.requests;
    for (index, request) in requests.iter().enumerate().skip(1) {
        assert_eq!(
            request.messages.len(),
            requests[0].messages.len() + 2 * index
        );
        assert!(
            matches!(request.messages.last(), Some(Message::User { text }) if text.contains("response was empty"))
        );
    }
    let replay = Replay::from_records(&engine.host.records).unwrap();
    assert_eq!(replay.budget, end.budget);
    // The journal has the words of the host too.
    assert_eq!(replay.messages[..5], requests[2].messages);

    let (_dir, mut engine) = setup(
        scripted((0..3).map(|_| response("", vec![])).collect()),
        limits(),
    );
    let end = run(&mut engine, &Cancellation::default()).await;
    assert_eq!(end.reason, EndReason::Limit(LimitKind::NoProgress));
    assert_eq!(end.budget.model_turns, 3);
}
