//! Tests for the statistics of a session.

use super::*;
use crate::nano::{
    provider::{FinishReason, ModelResponse},
    session::{Budget, ContextComposition},
    tools::{ToolCall, ToolOutcome},
};
use serde_json::json;

/// A session whose messages are set by hand. The journal checks itself elsewhere.
#[derive(Default)]
struct Session {
    counter: Counter,
    replay: Replay,
    elapsed_ms: u64,
}

impl Session {
    fn record(&mut self, event: SessionEvent) {
        let budget = Budget {
            elapsed_ms: self.elapsed_ms,
            ..Budget::default()
        };
        let record = Record {
            version: 1,
            session_id: "r-1".into(),
            sequence: 1,
            budget,
            event,
        };
        self.counter.count(&record, &self.replay);
    }

    fn ask(&mut self, estimate: u64, window: u64) {
        self.record(SessionEvent::ContextComposed {
            composition: ContextComposition {
                history_messages: self.replay.messages.len(),
                request_messages: self.replay.messages.len(),
                stable_prefix_messages: 0,
                input_tokens_estimated: estimate,
                output_tokens_reserved: 1,
                context_window_tokens: window,
                evicted_outputs: 0,
                summary_present: false,
                assembly_elapsed_ms: None,
            },
        });
        self.record(SessionEvent::ModelStarted { turn: 1 });
        self.elapsed_ms += 1_000;
    }

    fn answer(&mut self, text: &str, calls: Vec<ToolCall>, usage: Usage) {
        let response = ModelResponse {
            finish: FinishReason::Stop,
            text: text.into(),
            calls,
            continuation: None,
        };
        self.replay.messages.extend(response.messages());
        self.record(SessionEvent::ModelCompleted { response, usage });
    }
}

fn used(input_tokens: u64, output_tokens: u64) -> Usage {
    Usage {
        input_tokens,
        output_tokens,
        reported: true,
        ..Usage::default()
    }
}

#[test]
fn tokens_are_divided_by_what_filled_each_request() {
    let mut session = Session::default();
    let text = |length: usize| "x".repeat(length);
    session.replay.messages = vec![
        Message::System { text: text(100) },
        Message::User { text: text(300) },
    ];
    // Two texts in quotes are 404 bytes, and the other 600 are the tools.
    session.ask(1_004, u64::MAX);
    let call = ToolCall {
        provider_call_id: "one".into(),
        name: "exec".into(),
        arguments: text(196),
    };
    session.answer("", vec![call], used(500, 20));
    let sources = &session.counter.statistics.sources;
    assert_eq!(sources[&Source::Tools], 300);
    assert_eq!(sources[&Source::SystemPrompt], 50);
    assert_eq!(sources[&Source::Messages], 150);
    assert_eq!(sources.len(), 3);

    session.record(SessionEvent::ToolStarted {
        call_id: "call-1".into(),
    });
    session.elapsed_ms += 2_500;
    let outcome = ToolOutcome::Success(json!(text(1_000)));
    session.replay.messages.push(Message::Tool {
        provider_call_id: "one".into(),
        outcome: outcome.clone(),
    });
    session.record(SessionEvent::ToolResult {
        call_id: "call-1".into(),
        outcome,
    });
    session.ask(4_000, 9_000);
    let details = Usage {
        cached_input_tokens: Some(400),
        reasoning_tokens: Some(7),
        ..used(1_500, 30)
    };
    session.answer("Done", Vec::new(), details);

    let total = &session.counter.statistics;
    assert_eq!((total.requests, total.tool_calls), (2, 1));
    assert_eq!((total.input_tokens, total.output_tokens), (2_000, 50));
    assert_eq!(
        (total.cached_tokens, total.reasoning_tokens),
        (Some(400), Some(7))
    );
    assert_eq!((total.model_ms, total.tool_ms), (2_000, 2_500));
    assert_eq!(
        (total.largest_request, total.context_window),
        (1_500, Some(9_000))
    );
    assert!(!total.estimated);
    let results = total.sources[&Source::Results("exec".into())];
    assert!(results > total.sources[&Source::Answers]);
    // Rounding loses less than a token for each source of a request.
    let divided: u64 = total.sources.values().sum();
    assert!((1_990..=2_000).contains(&divided), "{divided}");
}

#[test]
fn failures_empty_answers_and_estimates_are_told_apart() {
    let mut session = Session::default();
    session.replay.messages = vec![Message::User { text: "Go".into() }];
    session.ask(100, u64::MAX);
    session.record(SessionEvent::ModelFailed {
        retryable: true,
        usage: Usage {
            input_tokens: 100,
            output_tokens: 65_536,
            ..Usage::default()
        },
        error: None,
        diagnostic: None,
    });
    assert_eq!(session.counter.statistics.failed_requests, 1);
    assert_eq!(session.counter.statistics.output_tokens, 0);

    session.ask(100, u64::MAX);
    session.answer(" ", Vec::new(), used(40, 0));
    session.ask(100, u64::MAX);
    let estimate = Usage {
        reported: false,
        ..used(100, 9)
    };
    session.answer("Done", Vec::new(), estimate);
    let first = session.counter.statistics;
    assert_eq!((first.requests, first.empty_answers), (2, 1));
    assert_eq!(first.empty_answer_tokens, 40);
    assert!(first.estimated && first.cached_tokens.is_none());

    let mut both = Statistics {
        largest_request: 200,
        context_window: Some(1_000),
        cached_tokens: Some(5),
        ..Statistics::default()
    };
    both.add(&first);
    assert_eq!((both.requests, both.failed_requests), (2, 1));
    assert_eq!(
        (both.largest_request, both.context_window),
        (200, Some(1_000))
    );
    assert_eq!(both.cached_tokens, Some(5));
    assert_eq!(both.sources, first.sources);
}
