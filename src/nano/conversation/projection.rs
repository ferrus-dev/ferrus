//! Bounded presentation of durable session records, independent of host authority.

use crate::nano::{
    session::{Budget, EndReason, Record, SessionEvent},
    tools::ToolOutcome,
};
use std::collections::VecDeque;

pub(super) const DISPLAY_BYTES: usize = 8 * 1024 * 1024;
const ENTRY_BYTES: usize = 512 * 1024;
pub(super) const ENTRIES: usize = 2048;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub run_id: String,
    pub task_id: String,
    pub sequence: u64,
    pub entries: VecDeque<String>,
    pub omitted_entries: usize,
    pub status: String,
    pub budget: Budget,
    pub ended: bool,
    pub end_reason: Option<EndReason>,
    pub turn: u64,
    pub accepted_inputs: VecDeque<String>,
}

/// Strip terminal control sequences as text, and bound bytes without splitting UTF-8.
pub(crate) fn display_text(text: &str, cap: usize) -> String {
    const TRUNCATED: &str = "\n[display truncated; full content is in the journal]";
    let truncated = text.len() > cap;
    let content_cap = if truncated {
        cap.saturating_sub(TRUNCATED.len())
    } else {
        cap
    };
    let mut result = String::new();
    for ch in text.chars() {
        let ch = if ch == '\t' {
            ' '
        } else if ch.is_control() && ch != '\n' {
            '?'
        } else {
            ch
        };
        if result.len() + ch.len_utf8() > content_cap {
            break;
        }

        result.push(ch);
    }

    if truncated {
        result.push_str(&TRUNCATED[..TRUNCATED.len().min(cap.saturating_sub(result.len()))]);
    }

    result
}

/// A tool result as a person reads it: its text where it has one, otherwise its JSON.
pub(crate) fn outcome_text(outcome: &ToolOutcome) -> String {
    let mut text = match outcome {
        ToolOutcome::Success(value) => value
            .get("text")
            .and_then(|text| text.as_str())
            .map(str::to_owned)
            .or_else(|| command_text(value))
            .unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default()),
        _ => serde_json::to_string_pretty(outcome).unwrap_or_default(),
    };
    if matches!(outcome, ToolOutcome::Success(value) if value["truncated"] == true) {
        text.push_str("\n[tool output truncated; read the next page for more]");
    }

    text
}

/// What a command printed, and how it ended unless it went well.
fn command_text(value: &serde_json::Value) -> Option<String> {
    let completion = value.get("completion")?;
    let state = completion.get("state")?.as_str()?;
    let mut parts = Vec::new();
    for name in ["stdout", "stderr"] {
        let stream = &value[name];
        let printed = |part: &str| stream[part].as_str().map(|text| text.trim_end().to_owned());
        parts.extend(printed("text").or_else(|| printed("head")));
        if let Some(bytes) = stream["omitted"]["bytes"].as_u64() {
            parts.push(format!("[{bytes} bytes left out]"));
        }
        parts.extend(printed("tail"));
    }
    parts.retain(|part| !part.is_empty());

    if state != "exited" {
        parts.push(format!("[{}]", state.replace('_', " ")));
    } else if completion["success"] != true {
        let code = completion["code"].as_i64();
        parts.push(code.map_or("[killed]".into(), |code| format!("[exit code {code}]")));
    } else if parts.is_empty() {
        parts.push("[no output]".into());
    }

    Some(parts.join("\n"))
}

impl Snapshot {
    fn push(&mut self, label: &str, text: &str) {
        self.entries
            .push_back(format!("{label}: {}", display_text(text, ENTRY_BYTES)));
        while self.entries.len() > ENTRIES
            || self.entries.iter().map(String::len).sum::<usize>() > DISPLAY_BYTES
        {
            self.entries.pop_front();
            self.omitted_entries = self.omitted_entries.saturating_add(1);
        }
    }

    pub(crate) fn apply(&mut self, record: &Record) {
        self.sequence = record.sequence;
        self.budget = record.budget.clone();
        match &record.event {
            SessionEvent::Started {
                identity, input, ..
            } => {
                self.run_id = identity.session_id.clone();
                self.task_id = identity.task_id.clone().unwrap_or_default();
                self.status = "Starting".into();
                if identity.task_id.is_none() {
                    self.push(
                        "Session",
                        "Direct workspace conversation. Type a request to begin.",
                    );
                    return;
                }

                let initial = serde_json::Deserializer::from_str(input)
                    .into_iter::<serde_json::Value>()
                    .next()
                    .and_then(Result::ok);
                let task = initial
                    .as_ref()
                    .and_then(|value| value["documents"].as_array())
                    .and_then(|documents| {
                        documents
                            .iter()
                            .find(|document| document["kind"] == "task")
                            .and_then(|document| document["text"].as_str())
                    })
                    .unwrap_or(input);
                self.push("Task", task);
            }
            SessionEvent::UserInput { text, input_id } => {
                if let Some(id) = input_id {
                    self.accepted_inputs.push_back(id.clone());
                }

                while self.accepted_inputs.len() > 32 {
                    self.accepted_inputs.pop_front();
                }

                self.push("You", text);
            }
            SessionEvent::InputRequested => self.status = "Waiting for your input".into(),
            SessionEvent::ModelStarted { turn } => {
                self.turn = *turn;
                self.status = format!("Generating response (turn {turn})");
            }
            SessionEvent::ModelCompleted { response, .. } => {
                if !response.text.is_empty() {
                    self.push("Nano", &response.text);
                }

                self.status = "Processing response".into();
            }
            SessionEvent::ModelFailed { error, .. } => self.push("Provider", &format!("{error:?}")),
            SessionEvent::ToolIntent { call, .. } => {
                self.status = format!("Tool: {}", display_text(&call.name, 128));
                match call.name.as_str() {
                    "archive_spec" => self.push(
                        "Action",
                        "Archive specification; awaiting your confirmation",
                    ),
                    "finish_review" => {
                        self.push("Action", "Save review; awaiting your confirmation")
                    }
                    "create_spec" => {
                        self.push("Action", "Save specification; awaiting your confirmation")
                    }
                    "enqueue_task" => self.push("Action", "Queue task; awaiting your confirmation"),
                    _ => self.push("Tool", &format!("{} {}", call.name, call.arguments)),
                }
            }
            SessionEvent::ToolResult { outcome, .. } => {
                self.push("Result", &outcome_text(outcome));
            }
            SessionEvent::Ended { reason } => {
                self.ended = true;
                self.end_reason = Some(reason.clone());
                self.status = format!("Ended: {reason:?}");
                self.push("Session", &self.status.clone());
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_text_is_readable_and_failures_keep_their_diagnostics() {
        let mut snapshot = Snapshot::default();
        for outcome in [
            ToolOutcome::Success(
                json!({"text":"# Outcome\n\nCompleted work\u{1b}[31m","truncated":false}),
            ),
            ToolOutcome::Failed(crate::nano::tools::ToolError::Lifecycle(
                json!({"code":"archive_artifact_unavailable","message":"Task is not linked"}),
            )),
        ] {
            snapshot.apply(&Record {
                version: 1,
                session_id: "test".into(),
                sequence: 1,
                budget: Budget::default(),
                event: SessionEvent::ToolResult {
                    call_id: "read-1".into(),
                    outcome,
                },
            });
        }

        assert!(snapshot.entries[0].contains("# Outcome\n\nCompleted work"));
        assert!(!snapshot.entries[0].contains("\\n"));
        assert!(!snapshot.entries[0].contains('\u{1b}'));
        assert!(snapshot.entries[1].contains("archive_artifact_unavailable"));
        assert!(snapshot.entries[1].contains("Task is not linked"));
    }

    #[test]
    fn a_command_reads_as_what_it_printed_and_how_it_ended() {
        let text = |value| outcome_text(&ToolOutcome::Success(value));
        let exited =
            |code: i32| serde_json::json!({"state":"exited", "code":code, "success":code == 0});
        assert_eq!(
            text(
                serde_json::json!({"process_id":"p1", "completion":exited(0), "stdout":{"text":"done\n"}})
            ),
            "done"
        );
        assert_eq!(
            text(serde_json::json!({"process_id":"p1", "completion":exited(0)})),
            "[no output]"
        );
        assert_eq!(
            text(
                serde_json::json!({"process_id":"p1", "completion":exited(101),
                "stdout":{"head":"a\n", "omitted":{"handle":"h", "offset":2, "bytes":40}, "tail":"z\n"},
                "stderr":{"text":"error: no\n"}})
            ),
            "a\n[40 bytes left out]\nz\nerror: no\n[exit code 101]"
        );
        assert_eq!(
            text(serde_json::json!({"process_id":"p1", "completion":{"state":"timed_out"}})),
            "[timed out]"
        );
    }
}
