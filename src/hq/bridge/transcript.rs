//! Typed projection of a Nano journal for the conversation view.

use super::{
    io::{self, Output},
    provider::shown,
};
use crate::nano::{
    conversation::{Records, outcome_text},
    session::{EndReason, LimitKind, SessionEvent},
    supervisor::listed_comments,
    tools::{ToolCall, ToolError, ToolOutcome},
    wire::{self, Failure, ObservedEvents},
};
use anyhow::Result;
use ferrus::bridge::{Activity, DraftOutcome, Entry, Event, ModelChoice, Origin, TranscriptUpdate};
use std::path::PathBuf;

const ENTRY_BYTES: usize = 256 * 1024;
/// Batches read per poll: a long history loads at once, a runaway journal does not block.
const BATCHES: usize = 32;

/// The conversation on screen, and how much of its journal was sent.
pub(super) struct Shown {
    pub(super) run_id: String,
    records: Records,
    reset: bool,
    progress: Progress,
    pub(super) model: Option<ModelChoice>,
    tokens: u64,
    live: bool,
    rejected: Option<String>,
    seen_rejection: Option<String>,
    /// Why the last request failed, until it is shown. The record says only what kind of failure it was.
    failure: Option<Failure>,
    seen_failure: Option<Failure>,
    /// The last record that was read.
    sequence: u64,
}

/// What the session does now, as its records tell.
struct Progress {
    activity: Activity,
    /// The proposal without a result yet.
    draft: Option<String>,
}

impl Progress {
    fn follow(&mut self, event: &SessionEvent) -> Option<Entry> {
        if let Some(next) = activity_of(event) {
            self.activity = next;
        }

        let is_draft = |id: &String| self.draft.as_ref() == Some(id);
        match event {
            SessionEvent::ToolIntent { call_id, call, .. } if proposal(call).is_some() => {
                self.draft = Some(call_id.clone());
                self.activity = Activity::Deciding;
            }
            // The user approved it, and Ferrus saves it now.
            SessionEvent::ToolStarted { call_id } if is_draft(call_id) => {
                self.activity = Activity::Working;
            }
            SessionEvent::ToolResult { call_id, outcome } if is_draft(call_id) => {
                self.draft = None;
                return Some(Entry::DraftResult {
                    id: call_id.clone(),
                    outcome: decided(outcome),
                });
            }
            _ => {}
        }

        entry_of(event)
    }

    /// The draft on screen that waits for the user's decision.
    fn undecided(&self) -> Option<&str> {
        self.draft
            .as_deref()
            .filter(|_| self.activity == Activity::Deciding)
    }
}

impl Shown {
    pub(super) fn new(path: PathBuf, run_id: String, failure: Option<Failure>) -> Self {
        Self {
            records: Records::new(path, run_id.clone()),
            run_id,
            reset: true,
            progress: Progress {
                activity: Activity::Starting,
                draft: None,
            },
            model: None,
            tokens: 0,
            live: false,
            rejected: None,
            seen_rejection: None,
            seen_failure: failure.clone(),
            failure,
            sequence: 0,
        }
    }

    pub(super) fn observe(&mut self, observed: &ObservedEvents, output: &Output) {
        if observed.rejected_input != self.seen_rejection {
            self.seen_rejection.clone_from(&observed.rejected_input);
            self.rejected.clone_from(&observed.rejected_input);
        }

        if observed.failure != self.seen_failure {
            self.seen_failure.clone_from(&observed.failure);
            self.failure.clone_from(&observed.failure);
        }

        if let Some(wire::Event::Text { turn, text }) = &observed.latest {
            output.preview(Event::Preview {
                run_id: self.run_id.clone(),
                turn: *turn,
                text: text.clone(),
            });
        }
    }

    pub(super) fn undecided(&self) -> Option<&str> {
        self.progress.undecided()
    }

    /// `live` says whether it takes messages, `running` whether its process is alive at all.
    pub(super) fn poll(&mut self, live: bool, running: bool) -> Result<Option<TranscriptUpdate>> {
        let mut entries = Vec::new();
        let mut accepted = Vec::new();
        let (progress, model) = (&mut self.progress, &mut self.model);
        let tokens = &mut self.tokens;
        let (failure, sequence) = (&mut self.failure, &mut self.sequence);
        // What the model server said reaches the bridge before or after the record that it belongs to.
        let mut why = |read: u64| {
            let known = failure.take_if(|failure| failure.sequence <= read)?;
            Some(Entry::Failure { text: known.why })
        };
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

                if let Some(choice) = model_of(&record.event) {
                    *model = Some(choice);
                }

                entries.extend(progress.follow(&record.event));
                *sequence = record.sequence;
                entries.extend(why(record.sequence));
            })?;
            changed |= more;
            if !more {
                break;
            }
        }

        let late = why(*sequence);
        changed |= late.is_some();
        entries.extend(late);

        if !running && !matches!(self.progress.activity, Activity::Ended { .. }) {
            self.progress.activity = Activity::Ended {
                reason: "Interrupted".into(),
            };
            changed = true;
        }

        let live = live && !matches!(self.progress.activity, Activity::Ended { .. });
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
            activity: self.progress.activity.clone(),
            model: self.model.clone(),
            tokens: self.tokens,
            live,
        }))
    }
}

/// The model that the requests after this event go to.
fn model_of(event: &SessionEvent) -> Option<ModelChoice> {
    let choice = match event {
        SessionEvent::Started { provider, .. } => provider.as_ref()?.choice(),
        SessionEvent::ModelChosen { choice } => choice.clone(),
        _ => return None,
    };
    Some(shown(choice))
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
        EndReason::Interrupted => "Interrupted".into(),
        EndReason::Submitted => "Submitted for review".into(),
        EndReason::ReviewCompleted => "Review finished".into(),
        EndReason::ConsultationResponded => "Consultation answered".into(),
        EndReason::ModelFinished | EndReason::DefinitionCompleted => "Finished".into(),
        EndReason::Limit(LimitKind::Elapsed) => "Reached the session time limit".into(),
        EndReason::Limit(kind) => format!("Reached the session limit: {kind:?}"),
        EndReason::ProviderFailed => "The model server failed".into(),
        EndReason::ProviderProtocol => {
            "The model server refused a request, or sent something Nano cannot read".into()
        }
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
            text: format!(
                "The model did not answer: {}",
                io::failure(error, diagnostic.as_ref())
            ),
        },
        SessionEvent::ToolIntent { call_id, call, .. } if let Some(proposal) = proposal(call) => {
            Entry::Draft {
                id: call_id.clone(),
                text: proposal.text,
                origin: proposal.origin,
                fix_task: proposal.fix_task,
            }
        }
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

struct Proposal {
    text: String,
    /// The milestone it is for when it is a task.
    origin: Option<Origin>,
    /// The task that comes with a review.
    fix_task: Option<String>,
}

/// What a call proposes to save. Nano shows it whole: its size is limited.
fn proposal(call: &ToolCall) -> Option<Proposal> {
    let field = match call.name.as_str() {
        "create_spec" => "/markdown",
        "archive_spec" => "/input/outcome",
        "enqueue_task" => "/input/description",
        "finish_review" => "/report",
        _ => return None,
    };
    let arguments: serde_json::Value = serde_json::from_str(&call.arguments).ok()?;
    let text = |field: &str| Some(arguments.pointer(field)?.as_str()?.to_owned());
    let origin = match call.name.as_str() {
        "enqueue_task" => text("/input/spec_path").zip(text("/input/milestone_id")),
        _ => None,
    };
    let mut whole = text(field)?;
    if field == "/report"
        && let Some(comments) = listed_comments(&arguments)
    {
        whole.truncate(whole.trim_end().len());
        whole.push_str("\n\n## Comments");
        whole.push_str(&comments);
    }
    let fix_task = match call.name.as_str() {
        "finish_review" => text("/fix_task").filter(|task| !task.trim().is_empty()),
        _ => None,
    };
    Some(Proposal {
        text: whole,
        origin: origin.map(|(spec_path, milestone_id)| Origin {
            spec_path,
            milestone_id,
        }),
        fix_task,
    })
}

fn decided(outcome: &ToolOutcome) -> DraftOutcome {
    match outcome {
        ToolOutcome::Success(value) => match (value["reviewed"].as_str(), value["task_id"].as_str())
        {
            (Some(path), task_id) => DraftOutcome::Reviewed {
                path: path.to_owned(),
                task_id: task_id.map(str::to_owned),
                review_id: value["review_id"].as_str().map(str::to_owned),
            },
            (None, Some(task_id)) => DraftOutcome::Queued {
                task_id: task_id.to_owned(),
            },
            (None, None) => DraftOutcome::Saved {
                path: value["path"].as_str().unwrap_or_default().to_owned(),
            },
        },
        ToolOutcome::Failed(ToolError::Denied) => DraftOutcome::Declined,
        ToolOutcome::Failed(ToolError::Interrupted) => DraftOutcome::Undecided,
        ToolOutcome::Failed(ToolError::Arguments { message }) => DraftOutcome::Failed {
            text: message.clone(),
        },
        ToolOutcome::Failed(_) => DraftOutcome::Failed {
            text: result_text(outcome),
        },
        ToolOutcome::Unknown(_) => DraftOutcome::Failed {
            text:
                "Ferrus could not confirm that this was saved. Look at the specifications and tasks."
                    .into(),
        },
    }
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
        provider::{ProviderDiagnostic, ProviderErrorKind, Usage},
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
        let mut shown = Shown::new(path, "run-1".into(), None);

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
    fn the_reason_of_a_failure_stands_behind_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut journal = journal(&root);
        let path = root.join("nano/sessions/run-1/events.jsonl");
        let mut budget = Budget::default();
        let mut fail = || {
            let usage = Usage {
                input_tokens: 10,
                output_tokens: 10,
                ..Usage::default()
            };
            budget.model_turns += 1;
            (budget.reserved_input_tokens, budget.reserved_output_tokens) = (10, 10);
            let turn = budget.model_turns;
            let started = SessionEvent::ModelStarted { turn };
            journal.append(started, &budget).unwrap();
            (budget.reserved_input_tokens, budget.reserved_output_tokens) = (0, 0);
            budget.charge(&usage);
            let failed = SessionEvent::ModelFailed {
                retryable: true,
                usage,
                error: Some(ProviderErrorKind::RateLimited),
                diagnostic: Some(ProviderDiagnostic::Http { status: 429 }),
            };
            journal.append(failed, &budget).unwrap().sequence
        };
        let texts = |update: Option<TranscriptUpdate>| -> Vec<String> {
            let entries = update.map_or(Vec::new(), |update| update.entries);
            let text = |entry| match entry {
                Entry::Failure { text } => text,
                other => panic!("{other:?}"),
            };
            entries.into_iter().map(text).collect()
        };
        let (output, _) = Output::spawn();
        let observed = |sequence, why: &str| ObservedEvents {
            failure: Some(Failure {
                sequence,
                why: why.into(),
            }),
            ..ObservedEvents::default()
        };
        let kind = "The model did not answer: its server is busy or a limit is reached (HTTP 429)";
        let mut shown = Shown::new(path.clone(), "run-1".into(), None);

        // It is there before the record is read, or after.
        let first = fail();
        shown.observe(&observed(first, "one"), &output);
        assert_eq!(texts(shown.poll(true, true).unwrap()), [kind, "one"]);
        let second = fail();
        assert_eq!(texts(shown.poll(true, true).unwrap()), [kind]);
        let last = observed(second, "two");
        shown.observe(&last, &output);
        assert_eq!(texts(shown.poll(true, true).unwrap()), ["two"]);
        shown.observe(&last, &output);
        assert!(shown.poll(true, true).unwrap().is_none());

        // Opened again, the conversation has it in its place.
        fail();
        let mut shown = Shown::new(path, "run-1".into(), last.failure);
        let whole = texts(shown.poll(true, true).unwrap());
        assert_eq!(whole, [kind, kind, "two", kind]);
    }

    #[test]
    fn a_process_that_died_without_an_ending_is_shown_as_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let _journal = journal(&root);
        let path = root.join("nano/sessions/run-1/events.jsonl");
        let mut shown = Shown::new(path, "run-1".into(), None);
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
    fn a_draft_waits_for_the_user_and_says_what_became_of_it() {
        let mut progress = Progress {
            activity: Activity::Starting,
            draft: None,
        };
        let mut turn = |id: &str, arguments: &str, outcome: ToolOutcome| {
            let call = ToolCall {
                provider_call_id: id.into(),
                name: "create_spec".into(),
                arguments: arguments.into(),
            };
            let proposed = progress.follow(&SessionEvent::ToolIntent {
                call_id: id.into(),
                call,
                effect_plan: None,
                start_recorded: true,
            });
            let undecided = progress.undecided().map(str::to_owned);
            let settled = progress.follow(&SessionEvent::ToolResult {
                call_id: id.into(),
                outcome,
            });
            assert_eq!(progress.undecided(), None);
            (proposed, undecided, settled)
        };

        let draft = r##"{"markdown":"# Quiet hours"}"##;
        for (id, outcome, expected) in [
            (
                "call-1",
                ToolOutcome::Failed(ToolError::Denied),
                DraftOutcome::Declined,
            ),
            (
                "call-2",
                ToolOutcome::Failed(ToolError::arguments("No milestones")),
                DraftOutcome::Failed {
                    text: "No milestones".into(),
                },
            ),
            (
                "call-3",
                ToolOutcome::Success(serde_json::json!({"path":"docs/specs/a.md"})),
                DraftOutcome::Saved {
                    path: "docs/specs/a.md".into(),
                },
            ),
            (
                "call-4",
                ToolOutcome::Failed(ToolError::Interrupted),
                DraftOutcome::Undecided,
            ),
        ] {
            let id = id.to_owned();
            let (proposed, undecided, settled) = turn(&id, draft, outcome);
            assert!(matches!(proposed, Some(Entry::Draft { text, .. }) if text == "# Quiet hours"));
            assert_eq!(undecided.as_ref(), Some(&id));
            let outcome = expected;
            assert_eq!(settled, Some(Entry::DraftResult { id, outcome }));
        }

        // Nothing to decide on: the call has nothing to read.
        for arguments in ["{", "[1]", "{}"] {
            let failed = ToolOutcome::Failed(ToolError::InvalidArguments);
            let (proposed, undecided, settled) = turn("call-5", arguments, failed);
            assert!(matches!(proposed, Some(Entry::ToolCall { .. })) && undecided.is_none());
            assert!(matches!(
                settled,
                Some(Entry::ToolResult { failed: true, .. })
            ));
        }
    }

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        let text = "\u{44f}".repeat(ENTRY_BYTES);
        let cut = bounded(&text);
        assert!(cut.len() < ENTRY_BYTES + 64);
        assert!(cut.ends_with("in the journal]"));
    }
}
