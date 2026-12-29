//! Old results leave the requests of a session. The journal keeps them, and the model can read them again.
//!
//! Every request sends the whole history, so a result is paid for as often as there are requests after it.
//! After some more reading, a line that says how to get it again does as well.

use super::{
    commands::output_handle, compaction::retrievable, provider::Message, tools::ToolOutcome,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

/// So many of the latest results always stay whole.
const KEEP: usize = 5;
/// A server reads anew all that follows the first change. Results are folded together for that reason, and
/// only when so many bytes go.
const LEAST_BYTES: usize = 32 * 1024;
/// A shorter result is hardly longer than what would stand for it.
const SHORT: usize = 512;

/// A result that the model can get again without any effect.
struct Readable<'a> {
    message: usize,
    tool: &'a str,
    value: &'a Value,
}

impl Readable<'_> {
    /// What stands for the result. It depends on nothing but the result, so it stays the same in every request.
    fn folded(&self) -> Option<Value> {
        if serde_json::to_vec(self.value).ok()?.len() <= SHORT {
            return None;
        }

        if !is_command(self.tool) {
            let note = format!(
                "Removed to save room. Call {} again if you need it.",
                self.tool
            );
            return Some(json!({"kind":"old_result", "note":note}));
        }

        let process = self.value["process_id"].as_str()?;
        let mut folded = json!({
            "kind":"old_result", "process_id":process, "completion":self.value["completion"],
            "note":"Removed to save room. read_output returns the output with its handle, and does not run the command again."
        });
        for stream in ["stdout", "stderr"] {
            if self.value.get(stream).is_some() {
                folded[stream] = json!({"handle":output_handle(process, stream)});
            }
        }
        Some(folded)
    }

    /// How many bytes go when the result is folded.
    fn gain(&self) -> usize {
        let size = |value: &Value| serde_json::to_vec(value).map_or(0, |bytes| bytes.len());
        self.folded()
            .map_or(0, |folded| size(self.value).saturating_sub(size(&folded)))
    }
}

/// Whether the output of a command is the result. It is on the disk, so nothing has to run again.
fn is_command(tool: &str) -> bool {
    matches!(tool, "exec" | "read_process")
}

/// Files, output, and what a search found. Not what a session is about, such as the changes under review,
/// the artifacts of a task, templates, and instructions, and nothing of a tool that may have an effect.
fn is_readable(tool: &str) -> bool {
    is_command(tool) || tool == "read_output" || retrievable(tool)
}

/// The results that could be folded, in their order.
fn readable(messages: &[Message]) -> Vec<Readable<'_>> {
    let mut tools = HashMap::new();
    let mut results = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        match message {
            Message::Assistant { response } => {
                for call in &response.calls {
                    tools.insert(call.provider_call_id.as_str(), call.name.as_str());
                }
            }
            Message::Tool {
                provider_call_id,
                outcome,
            } => {
                // An error stays: it says what not to try again.
                if let Some(tool) = tools.remove(provider_call_id.as_str())
                    && is_readable(tool)
                    && let ToolOutcome::Success(value) = outcome
                {
                    results.push(Readable {
                        message: index,
                        tool,
                        value,
                    });
                }
            }
            Message::System { .. } | Message::User { .. } => {}
        }
    }

    results
}

/// The message before which results are folded in the next request, when it was `folded` in the last one.
/// The messages before `summarized` are not sent in any case. `at_once` is for a request that does not fit.
pub(crate) fn next(messages: &[Message], folded: usize, summarized: usize, at_once: bool) -> usize {
    // The model has not seen what came after its last answer.
    let is_answer = |message: &Message| matches!(message, Message::Assistant { .. });
    let Some(seen) = messages.iter().rposition(is_answer) else {
        return folded;
    };
    let results = readable(messages);
    let Some(kept) = results.len().checked_sub(KEEP).map(|first| &results[first]) else {
        return folded;
    };
    let next = kept.message.min(seen);
    let gain: usize = results
        .iter()
        .filter(|result| (folded.max(summarized)..next).contains(&result.message))
        .map(Readable::gain)
        .sum();
    if gain >= if at_once { 1 } else { LEAST_BYTES } {
        next
    } else {
        folded
    }
}

/// Fold the results before the message `end`. `sent` has the same messages as `messages`, where the host may
/// have replaced some results already. A folded one no longer changes with them.
pub(crate) fn fold(messages: &[Message], end: usize, sent: &mut [Message]) -> Result<()> {
    ensure!(
        end <= messages.len() && messages.len() <= sent.len(),
        "Folded results are behind the end of the history"
    );
    for result in readable(&messages[..end]) {
        if let Some(folded) = result.folded()
            && let Message::Tool { outcome, .. } = &mut sent[result.message]
        {
            *outcome = ToolOutcome::Success(folded);
        }
    }

    Ok(())
}

/// How many results are folded before the message `end`.
pub(crate) fn count(messages: &[Message], end: usize) -> usize {
    readable(&messages[..end.min(messages.len())])
        .iter()
        .filter(|result| result.folded().is_some())
        .count()
}

#[cfg(test)]
#[path = "folding_tests.rs"]
mod tests;
