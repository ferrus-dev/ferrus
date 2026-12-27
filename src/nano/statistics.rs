//! What a session spent, and what filled its requests, counted from its journal.

use super::{
    provider::{Message, Usage},
    replay::Replay,
    session::{Record, SessionEvent},
};
use std::collections::{BTreeMap, HashMap};

/// What a part of a request is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    /// The descriptions of the tools, and the framing of the request.
    Tools,
    SystemPrompt,
    /// The task, and what the user and the host said.
    Messages,
    /// What the model said before, and its tool calls, which hold the code it wrote.
    Answers,
    Reasoning,
    /// What this tool returned.
    Results(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Statistics {
    /// Requests with an answer.
    pub requests: u64,
    /// Requests without one. What they used is not known, so nothing else counts them.
    pub failed_requests: u64,
    pub empty_answers: u64,
    /// The input of the requests that got an empty answer.
    pub empty_answer_tokens: u64,
    pub tool_calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// `None` when the server does not say.
    pub cached_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    /// The server did not report some of the tokens, and Nano's own high estimate stands for them.
    pub estimated: bool,
    pub model_ms: u64,
    pub tool_ms: u64,
    pub largest_request: u64,
    /// The context window of that request, when it is set.
    pub context_window: Option<u64>,
    /// The input tokens, divided by the size of what was sent.
    pub sources: BTreeMap<Source, u64>,
}

impl Statistics {
    pub(crate) fn add(&mut self, other: &Self) {
        for (total, more) in [
            (&mut self.requests, other.requests),
            (&mut self.failed_requests, other.failed_requests),
            (&mut self.empty_answers, other.empty_answers),
            (&mut self.empty_answer_tokens, other.empty_answer_tokens),
            (&mut self.tool_calls, other.tool_calls),
            (&mut self.input_tokens, other.input_tokens),
            (&mut self.output_tokens, other.output_tokens),
            (&mut self.model_ms, other.model_ms),
            (&mut self.tool_ms, other.tool_ms),
        ] {
            *total = total.saturating_add(more);
        }

        add_known(&mut self.cached_tokens, other.cached_tokens);
        add_known(&mut self.reasoning_tokens, other.reasoning_tokens);
        self.estimated |= other.estimated;
        if other.largest_request > self.largest_request {
            self.largest_request = other.largest_request;
            self.context_window = other.context_window;
        }

        for (source, tokens) in &other.sources {
            *self.sources.entry(source.clone()).or_default() += tokens;
        }
    }

    fn charge(&mut self, usage: &Usage, window: Option<u64>) {
        self.requests += 1;
        self.input_tokens += usage.input_tokens;
        self.output_tokens += usage.output_tokens;
        self.estimated |= !usage.reported;
        add_known(&mut self.cached_tokens, usage.cached_input_tokens);
        add_known(&mut self.reasoning_tokens, usage.reasoning_tokens);
        if usage.input_tokens > self.largest_request {
            self.largest_request = usage.input_tokens;
            self.context_window = window;
        }
    }
}

fn add_known(total: &mut Option<u64>, more: Option<u64>) {
    if let Some(more) = more {
        *total = Some(total.unwrap_or_default().saturating_add(more));
    }
}

/// Follows a journal record by record.
#[derive(Default)]
pub(crate) struct Counter {
    pub(crate) statistics: Statistics,
    /// The messages so far. Each request sends all of them again.
    history: Sizes,
    /// The request that is to be answered.
    request: BTreeMap<Source, u64>,
    window: Option<u64>,
    model_began: u64,
    tool_began: Option<u64>,
}

impl Counter {
    /// `replay` is the session after this record.
    pub(crate) fn count(&mut self, record: &Record, replay: &Replay) {
        let now = record.budget.elapsed_ms;
        let total = &mut self.statistics;
        match &record.event {
            SessionEvent::ContextComposed { composition } => {
                self.history.extend(&replay.messages);
                let shortened = replay.projection.as_ref().and_then(|projection| {
                    let mut sizes = Sizes::default();
                    sizes.extend(&projection.apply(&replay.messages).ok()?);
                    Some(sizes)
                });
                let sent = shortened.as_ref().unwrap_or(&self.history);
                self.request.clone_from(&sent.sources);
                // The estimate is the size of the whole request, so the rest is what is not a
                // message.
                let rest = composition.input_tokens_estimated.saturating_sub(sent.wire);
                self.request.insert(Source::Tools, rest);
                let window = composition.context_window_tokens;
                self.window = (window != u64::MAX).then_some(window);
            }
            SessionEvent::ModelStarted { .. } | SessionEvent::CompactionStarted { .. } => {
                self.model_began = now;
            }
            SessionEvent::ModelCompleted { usage, .. }
            | SessionEvent::CompactionCompleted { usage, .. } => {
                total.model_ms += now.saturating_sub(self.model_began);
                total.charge(usage, self.window);
                divide(usage.input_tokens, &self.request, &mut total.sources);
                if let SessionEvent::ModelCompleted { response, .. } = &record.event
                    && response.is_empty()
                {
                    total.empty_answers += 1;
                    total.empty_answer_tokens += usage.input_tokens;
                }
            }
            SessionEvent::ModelFailed { .. } => {
                total.model_ms += now.saturating_sub(self.model_began);
                total.failed_requests += 1;
            }
            SessionEvent::ToolStarted { .. } => self.tool_began = Some(now),
            SessionEvent::ToolResult { .. } => {
                total.tool_calls += 1;
                if let Some(began) = self.tool_began.take() {
                    total.tool_ms += now.saturating_sub(began);
                }
            }
            _ => {}
        }
    }
}

/// Share out the tokens of one request by the size of its parts.
fn divide(tokens: u64, parts: &BTreeMap<Source, u64>, sources: &mut BTreeMap<Source, u64>) {
    let whole: u64 = parts.values().sum();
    for (source, size) in parts {
        let share = u128::from(tokens) * u128::from(*size) / u128::from(whole.max(1));
        *sources.entry(source.clone()).or_default() += u64::try_from(share).unwrap_or(u64::MAX);
    }
}

/// How long messages are, by what they are.
#[derive(Default)]
struct Sizes {
    measured: usize,
    sources: BTreeMap<Source, u64>,
    /// Their length in a request, where quotes and line breaks are escaped.
    wire: u64,
    /// The tools of the calls that wait for a result.
    tools: HashMap<String, String>,
}

impl Sizes {
    /// Measure the messages that were added since the last time.
    fn extend(&mut self, messages: &[Message]) {
        for message in messages.iter().skip(self.measured) {
            match message {
                Message::System { text } => self.add(Source::SystemPrompt, text),
                Message::User { text } => self.add(Source::Messages, text),
                Message::Assistant { response } => {
                    self.add(Source::Answers, &response.text);
                    for call in &response.calls {
                        self.add(Source::Answers, &call.name);
                        self.add(Source::Answers, &call.arguments);
                        let id = call.provider_call_id.clone();
                        self.tools.insert(id, call.name.clone());
                    }

                    if let Some(reasoning) = &response.continuation {
                        self.add(Source::Reasoning, &reasoning.to_string());
                    }
                }
                Message::Tool {
                    provider_call_id,
                    outcome,
                } => {
                    let tool = self.tools.remove(provider_call_id).unwrap_or_default();
                    let text = serde_json::to_string(outcome).unwrap_or_default();
                    self.add(Source::Results(tool), &text);
                }
            }
        }
        self.measured = messages.len();
    }

    fn add(&mut self, source: Source, text: &str) {
        if text.is_empty() {
            return;
        }

        *self.sources.entry(source).or_default() += text.len() as u64;
        let escaped = serde_json::to_string(text).map_or(text.len(), |text| text.len());
        self.wire += escaped as u64;
    }
}

#[cfg(test)]
#[path = "statistics_tests.rs"]
mod tests;
