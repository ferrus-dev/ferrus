//! Typed projection of a Nano journal for the conversation view.

use super::io::Output;
use crate::nano::{
    conversation::{Records, outcome_text},
    session::{EndReason, SessionEvent},
    tools::ToolOutcome,
    wire::{self, ObservedEvents},
};
use anyhow::Result;
use ferrus::bridge::{Activity, Entry, Event, TranscriptUpdate};
use std::path::PathBuf;

const ENTRY_BYTES: usize = 256 * 1024;
/// Batches read per poll: a long history loads at once, a runaway journal does not block.
const BATCHES: usize = 32;

/// The conversation on screen, and how much of its journal was sent.
pub(super) struct Shown {
    pub(super) run_id: String,
    records: Records,
    reset: bool,
    activity: Activity,
    tokens: u64,
    live: bool,
    rejected: Option<String>,
    seen_rejection: Option<String>,
}

impl Shown {
    pub(super) fn new(path: PathBuf, run_id: String) -> Self {
        Self {
            records: Records::new(path, run_id.clone()),
            run_id,
            reset: true,
            activity: Activity::Starting,
            tokens: 0,
            live: false,
            rejected: None,
            seen_rejection: None,
        }
    }

    pub(super) fn observe(&mut self, observed: &ObservedEvents, output: &Output) {
        if observed.rejected_input != self.seen_rejection {
            self.seen_rejection.clone_from(&observed.rejected_input);
            self.rejected.clone_from(&observed.rejected_input);
        }

        if let Some(wire::Event::Text { turn, text }) = &observed.latest {
            output.preview(Event::Preview {
                run_id: self.run_id.clone(),
                turn: *turn,
                text: text.clone(),
            });
        }
    }

    /// `live` says whether it takes messages, `running` whether its process is alive at all.
    pub(super) fn poll(&mut self, live: bool, running: bool) -> Result<Option<TranscriptUpdate>> {
        let mut entries = Vec::new();
        let mut accepted = Vec::new();
        let (activity, tokens) = (&mut self.activity, &mut self.tokens);
        let mut changed = self.reset;
        for _ in 0..BATCHES {
            let more = self.records.poll(|record| {
                *tokens = record.budget.tokens();
                if let SessionEvent::UserInput {
                    input_id: Some(id), ..
                } = &record.event
                {
                    accepted.push(id.clone());
                }

                if let Some(next) = activity_of(&record.event) {
                    *activity = next;
                }

                entries.extend(entry_of(&record.event));
            })?;
            changed |= more;
            if !more {
                break;
            }
        }

        if !running && !matches!(self.activity, Activity::Ended { .. }) {
            self.activity = Activity::Ended {
                reason: "Interrupted".into(),
            };
            changed = true;
        }

        let live = live && !matches!(self.activity, Activity::Ended { .. });
        changed |= live != self.live || self.rejected.is_some();
        self.live = live;
        if !changed {
            return Ok(None);
        }

        Ok(Some(TranscriptUpdate {
            run_id: self.run_id.clone(),
            reset: std::mem::take(&mut self.reset),
            entries,
            accepted,
            rejected: self.rejected.take(),
            activity: self.activity.clone(),
            tokens: self.tokens,
            live,
        }))
    }
}

fn activity_of(event: &SessionEvent) -> Option<Activity> {
    Some(match event {
        SessionEvent::Started { .. } => Activity::Starting,
        SessionEvent::ModelStarted { turn } => Activity::Generating { turn: *turn },
        SessionEvent::InputRequested => Activity::Waiting,
        SessionEvent::ToolIntent { call, .. } => Activity::Tool {
            name: call.name.clone(),
        },
        SessionEvent::ModelCompleted { .. }
        | SessionEvent::ToolResult { .. }
        | SessionEvent::UserInput { .. } => Activity::Working,
        SessionEvent::Ended { reason } => Activity::Ended {
            reason: ending(reason),
        },
        _ => return None,
    })
}

fn ending(reason: &EndReason) -> String {
    match reason {
        EndReason::Cancelled => "Stopped".into(),
        EndReason::Submitted => "Submitted for review".into(),
        EndReason::ReviewCompleted => "Review finished".into(),
        EndReason::ConsultationResponded => "Consultation answered".into(),
        EndReason::ModelFinished | EndReason::DefinitionCompleted => "Finished".into(),
        EndReason::Limit(kind) => format!("Reached the session limit: {kind:?}"),
        EndReason::ProviderFailed => "The model server failed".into(),
        EndReason::ProviderProtocol => "The model server sent something Nano cannot read".into(),
        EndReason::ProviderTruncated => "The model reached its output limit".into(),
        reason => format!("{reason:?}"),
    }
}

fn entry_of(event: &SessionEvent) -> Option<Entry> {
    Some(match event {
        SessionEvent::Started {
            identity, input, ..
        } if identity.task_id.is_some() => Entry::Task {
            text: bounded(&task_text(input)),
        },
        SessionEvent::UserInput { text, .. } => Entry::User {
            text: bounded(text),
        },
        SessionEvent::ModelCompleted { response, .. } if !response.text.trim().is_empty() => {
            Entry::Assistant {
                text: bounded(&response.text),
            }
        }
        // Without an error the session itself ended the request, and says why at its end.
        SessionEvent::ModelFailed {
            error: Some(error),
            diagnostic,
            ..
        } => Entry::Failure {
            text: match diagnostic {
                Some(diagnostic) => format!("{error:?}: {diagnostic:?}"),
                None => format!("{error:?}"),
            },
        },
        SessionEvent::ToolIntent { call_id, call, .. } => Entry::ToolCall {
            id: call_id.clone(),
            name: call.name.clone(),
            arguments: bounded(&readable(&call.arguments)),
        },
        SessionEvent::ToolResult { call_id, outcome } => Entry::ToolResult {
            id: call_id.clone(),
            failed: !matches!(outcome, ToolOutcome::Success(_)),
            text: bounded(&result_text(outcome)),
        },
        _ => return None,
    })
}

/// The model writes its arguments on one line, and not always as valid JSON.
fn readable(arguments: &str) -> String {
    serde_json::from_str::<serde_json::Value>(arguments)
        .and_then(|value| serde_json::to_string_pretty(&value))
        .unwrap_or_else(|_| arguments.to_owned())
}

/// An MCP server wraps the text it returns; everything else reads as it is.
fn result_text(outcome: &ToolOutcome) -> String {
    if let ToolOutcome::Success(serde_json::Value::String(text)) = outcome {
        return text.clone();
    }

    let wrapped = match outcome {
        ToolOutcome::Success(value) => value["content"].as_array(),
        _ => None,
    };
    wrapped
        .and_then(|blocks| {
            blocks
                .iter()
                .map(|block| block["text"].as_str())
                .collect::<Option<Vec<_>>>()
        })
        .filter(|texts| !texts.is_empty())
        .map_or_else(|| outcome_text(outcome), |texts| texts.join("\n"))
}

/// A managed run starts from structured input, with the task among its instruction documents or
/// review artifacts.
fn task_text(input: &str) -> String {
    let start = serde_json::Deserializer::from_str(input)
        .into_iter::<serde_json::Value>()
        .next()
        .and_then(Result::ok)
        .unwrap_or_default();
    let document = start["documents"]
        .as_array()
        .and_then(|documents| documents.iter().find(|document| document["kind"] == "task"));
    document.unwrap_or(&start["artifacts"]["task"])["text"]
        .as_str()
        .unwrap_or(input)
        .to_owned()
}

fn bounded(text: &str) -> String {
    if text.len() <= ENTRY_BYTES {
        return text.to_owned();
    }

    let mut end = ENTRY_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }

    format!(
        "{}\n[{} more bytes are in the journal]",
        &text[..end],
        text.len() - end
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nano::{
        journal::{FileJournal, Journal, Quotas},
        session::{Budget, Limits, SessionIdentity},
    };

    fn journal(root: &std::path::Path) -> FileJournal {
        let mut journal = FileJournal::create(root, "run-1", Quotas::default()).unwrap();
        for event in [
            SessionEvent::Started {
                identity: SessionIdentity {
                    session_id: "run-1".into(),
                    project_id: "project".into(),
                    task_id: None,
                    run_id: Some("run-1".into()),
                },
                limits: Limits::default(),
                input: "Guidance".into(),
                system_prompt: None,
                launch_evidence: None,
                inherited_budget: None,
                provider: None,
            },
            SessionEvent::InteractionOpened,
        ] {
            journal.append(event, &Budget::default()).unwrap();
        }

        journal
    }

    #[test]
    fn a_conversation_is_sent_once_and_then_only_what_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut journal = journal(&root);
        let path = root.join("nano/sessions/run-1/events.jsonl");
        let mut shown = Shown::new(path, "run-1".into());

        let first = shown.poll(true, true).unwrap().unwrap();
        assert!(first.reset && first.live && first.entries.is_empty());
        assert!(shown.poll(true, true).unwrap().is_none());

        journal
            .append(
                SessionEvent::UserInput {
                    text: "Fix the parser".into(),
                    input_id: Some("input-1".into()),
                },
                &Budget::default(),
            )
            .unwrap();
        let next = shown.poll(true, true).unwrap().unwrap();
        assert!(!next.reset);
        assert_eq!(next.accepted, ["input-1"]);
        assert_eq!(
            next.entries,
            [Entry::User {
                text: "Fix the parser".into()
            }]
        );
    }

    #[test]
    fn a_process_that_died_without_an_ending_is_shown_as_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let _journal = journal(&root);
        let path = root.join("nano/sessions/run-1/events.jsonl");
        let mut shown = Shown::new(path, "run-1".into());
        let update = shown.poll(false, false).unwrap().unwrap();
        assert!(!update.live);
        assert!(matches!(update.activity, Activity::Ended { .. }));
        assert!(shown.poll(false, false).unwrap().is_none());
    }

    #[test]
    fn a_managed_run_shows_its_task() {
        for input in [
            r#"{"documents":[{"kind":"guidance","text":"x"},{"kind":"task","text":"Do it"}]}"#,
            r#"{"artifacts":{"patch":{"text":"x"},"task":{"text":"Do it"}}}"#,
            "Do it",
        ] {
            assert_eq!(task_text(input), "Do it");
        }
    }

    #[test]
    fn the_text_of_an_mcp_result_is_unwrapped() {
        let result = |value| result_text(&ToolOutcome::Success(value));
        let text = serde_json::json!({"content":[{"type":"text","text":"Snow"}], "isError":false});
        assert_eq!(result(text), "Snow");

        let image = serde_json::json!({"content":[{"type":"image","data":"AA"}]});
        assert!(result(image).contains("image"));
        assert_eq!(result(serde_json::json!("plain")), "plain");
    }

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        let text = "\u{44f}".repeat(ENTRY_BYTES);
        let cut = bounded(&text);
        assert!(cut.len() < ENTRY_BYTES + 64);
        assert!(cut.ends_with("in the journal]"));
    }
}
