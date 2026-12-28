//! What a model gets back of its own answers.
//!
//! Chat Completions has the reasoning as one text. The other APIs sign or encrypt it in blocks, which go
//! back as they came. Claude also ties each block to everything before it, and refuses the request if that
//! has changed. Nano shortens the history of a long session, so a block is kept with a digest of the
//! request that it answered, and goes back only behind the same messages. Another model never gets it.

use super::failure;
use crate::nano::{
    config::Api,
    provider::{
        FinishReason, Message, ModelRequest, ModelResponse, ProviderError, ProviderErrorKind,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use svir::{Completion, Part, Reasoning, ReasoningSource};

/// The key of [`Blocks`] in the continuation of an answer.
const BLOCKS: &str = "blocks";

/// The reasoning of an answer, for an API that wants it back in blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Blocks {
    origin: Origin,
    /// Of the request it answers.
    prefix: String,
    reasoning: Vec<Reasoning>,
    /// The order of the blocks, unless it is the usual one: reasoning, text, calls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    order: Vec<Place>,
}

/// The model of an answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    pub api: Api,
    pub provider: Option<String>,
    pub model: String,
}

/// Where a block of an answer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Place {
    Reasoning(usize),
    /// So many bytes of the text.
    Text(usize),
    Call(usize),
}

/// The digest of a conversation, message by message, as a model gets it.
pub(super) struct Prefix(Sha256);

impl Prefix {
    pub(super) fn new(request: &ModelRequest) -> Result<Self, ProviderError> {
        let mut prefix = Self(Sha256::new());
        prefix.add(&request.tools)?;
        Ok(prefix)
    }

    pub(super) fn add(&mut self, part: &impl Serialize) -> Result<(), ProviderError> {
        let bytes = serde_json::to_vec(part).map_err(|_| failure(ProviderErrorKind::Protocol))?;
        // With its length, two parts are never the same as one.
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(&bytes);
        Ok(())
    }

    pub(super) fn digest(&self) -> String {
        let digest = self.0.clone().finalize();
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

/// What the journal keeps to continue after this answer.
pub(super) fn keep(
    done: &Completion,
    origin: &Origin,
    prefix: &str,
) -> Result<Option<serde_json::Value>, ProviderError> {
    if done.reasoning.is_empty() {
        return Ok(None);
    }

    if origin.api == Api::Chat {
        let mut fields = serde_json::Map::new();
        for part in &done.reasoning {
            let key = match part.source {
                ReasoningSource::Reasoning => "reasoning",
                ReasoningSource::ReasoningContent => "reasoning_content",
                _ => return Err(failure(ProviderErrorKind::Unsupported)),
            };
            fields.insert(key.into(), part.text.clone().into());
        }
        return Ok(Some(fields.into()));
    }

    let blocks = Blocks {
        origin: origin.clone(),
        prefix: prefix.to_owned(),
        reasoning: done.reasoning.clone(),
        order: order(done),
    };
    let blocks = serde_json::to_value(blocks).map_err(|_| failure(ProviderErrorKind::Protocol))?;
    let kept = serde_json::Map::from_iter([(BLOCKS.to_owned(), blocks)]);
    Ok(Some(kept.into()))
}

fn order(done: &Completion) -> Vec<Place> {
    let (mut reasoning, mut call) = (0, 0);
    let mut order = Vec::new();
    for part in &done.parts {
        order.push(match part {
            Part::Reasoning(_) => {
                reasoning += 1;
                Place::Reasoning(reasoning - 1)
            }
            Part::ToolCall(_) => {
                call += 1;
                Place::Call(call - 1)
            }
            Part::Text(text) => Place::Text(text.len()),
            _ => return Vec::new(),
        });
    }
    let rank = |place: &Place| match place {
        Place::Reasoning(_) => 0,
        Place::Text(_) => 1,
        Place::Call(_) => 2,
    };
    if order.is_sorted_by_key(rank) {
        order.clear();
    }
    order
}

/// An answer on its way back to the model.
pub(super) fn replay(
    response: ModelResponse,
    origin: &Origin,
    prefix: &mut Prefix,
) -> Result<Completion, ProviderError> {
    let mut done = Completion::new(match response.finish {
        FinishReason::Stop => svir::FinishReason::Stop,
        FinishReason::ToolCalls => svir::FinishReason::ToolCalls,
        FinishReason::Length => svir::FinishReason::Length,
    });
    let digest = prefix.digest();
    prefix.add(&(&response.text, &response.calls))?;
    done.text = response.text;
    if response.finish != FinishReason::Length {
        done.calls = response
            .calls
            .into_iter()
            .map(|call| svir::ToolCall::new(call.provider_call_id, call.name, call.arguments))
            .collect();
    }

    let fields = match response.continuation {
        Some(serde_json::Value::Object(fields)) => fields,
        Some(_) => return Err(failure(ProviderErrorKind::Unsupported)),
        None => serde_json::Map::new(),
    };
    for (key, value) in fields {
        let source = match key.as_str() {
            BLOCKS => {
                let blocks: Blocks = serde_json::from_value(value)
                    .map_err(|_| failure(ProviderErrorKind::Unsupported))?;
                if blocks.fits(origin, &digest) {
                    prefix.add(&blocks.reasoning)?;
                    blocks.put_into(&mut done);
                }
                continue;
            }
            "reasoning" => ReasoningSource::Reasoning,
            "reasoning_content" => ReasoningSource::ReasoningContent,
            _ => return Err(failure(ProviderErrorKind::Unsupported)),
        };
        // The conversation may have begun with a model of another API.
        if origin.api == Api::Chat {
            let text = value.as_str();
            let text = text.ok_or_else(|| failure(ProviderErrorKind::Unsupported))?;
            done.reasoning.push(Reasoning::new(source, text));
        }
    }

    // An answer that was all reasoning has nothing left without it, and Claude takes no empty message.
    if origin.api == Api::Messages
        && done.text.trim().is_empty()
        && done.calls.is_empty()
        && done.reasoning.is_empty()
    {
        done.text = "(There was no answer.)".into();
    }
    Ok(done)
}

impl Blocks {
    fn fits(&self, origin: &Origin, prefix: &str) -> bool {
        // A block that was cut off has no signature yet.
        let is_whole = self.reasoning.iter().all(|part| part.signature.is_some());
        self.origin == *origin && (origin.api != Api::Messages || is_whole && self.prefix == prefix)
    }

    fn put_into(self, done: &mut Completion) {
        let mut parts = Vec::with_capacity(self.order.len());
        let mut rest = done.text.as_str();
        for place in &self.order {
            parts.push(match place {
                Place::Reasoning(index) => self.reasoning.get(*index).cloned().map(Part::from),
                Place::Call(index) => done.calls.get(*index).cloned().map(Part::from),
                Place::Text(length) => rest.split_at_checked(*length).map(|(text, after)| {
                    rest = after;
                    Part::from(text)
                }),
            });
        }
        // If the answer is not the one it was, the usual order says all that there is.
        let parts: Option<Vec<_>> = parts.into_iter().collect();
        done.parts = parts.filter(|_| rest.is_empty()).unwrap_or_default();
        done.reasoning = self.reasoning;
    }
}

/// Whether the user speaks, and not a tool.
pub(super) fn is_from_user(messages: &[Message]) -> bool {
    matches!(messages.last(), Some(Message::User { .. }))
}
