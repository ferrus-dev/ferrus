//! Coding-tool and host boundaries. No runtime identity comes from model arguments.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::watch;

use super::session::Record;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToolCall {
    pub provider_call_id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ToolDescriptor {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// How much of a schema an explanation repeats.
const EXPLANATION_CHARS: usize = 1024;

impl ToolDescriptor {
    /// Why the tool refused these arguments, so that the model can correct them. It says only what
    /// the schema says, and does not quote the arguments.
    pub(crate) fn explain(&self, arguments: Option<&serde_json::Value>) -> ToolError {
        let schema = &self.input_schema;
        let empty = serde_json::Map::new();
        let fields = schema["properties"].as_object().unwrap_or(&empty);
        let required = |name: &str| {
            schema["required"]
                .as_array()
                .is_some_and(|names| names.iter().any(|required| required == name))
        };

        let mut problems = Vec::new();
        if let Some(given) = arguments.and_then(|arguments| arguments.as_object()) {
            for (name, field) in fields {
                match given.get(name) {
                    None if required(name) => problems.push(format!("{name} is missing.")),
                    Some(value) if !fits(value, field) => {
                        problems.push(format!("{name} must be {}.", describe(field)));
                    }
                    _ => {}
                }
            }
            if schema["additionalProperties"] == false
                && given.keys().any(|name| !fields.contains_key(name))
            {
                problems.push("There is a field that the tool does not take.".into());
            }
            if problems.is_empty() {
                problems.push("A value is not allowed.".into());
            }
        } else {
            problems.push("The arguments are not a JSON object.".into());
        }

        let takes: Vec<_> = fields
            .iter()
            .map(|(name, field)| {
                let required = if required(name) { ", required" } else { "" };
                format!("{name} ({}{required})", describe(field))
            })
            .collect();
        problems.push(if takes.is_empty() {
            "The tool takes no arguments.".into()
        } else {
            format!("The tool takes: {}.", takes.join(", "))
        });
        ToolError::Arguments {
            message: problems.join(" ").chars().take(EXPLANATION_CHARS).collect(),
        }
    }
}

/// Whether a value has the type and the range of its schema. What is not checked here fits.
fn fits(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    let of_type = match schema["type"].as_str() {
        Some("string") => value.is_string(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("number") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        Some("array") => value.is_array(),
        Some("object") => value.is_object(),
        _ => true,
    };
    let Some(number) = value.as_f64() else {
        return of_type;
    };

    of_type
        && schema["minimum"]
            .as_f64()
            .is_none_or(|least| number >= least)
        && schema["maximum"].as_f64().is_none_or(|most| number <= most)
}

fn describe(schema: &serde_json::Value) -> String {
    let kind = schema["type"].as_str().unwrap_or("any value");
    let mut text = kind.to_owned();
    if schema["minimum"].is_number() {
        text.push_str(&format!(" from {}", schema["minimum"]));
    }
    if schema["maximum"].is_number() {
        text.push_str(&format!(" to {}", schema["maximum"]));
    }

    text
}

#[derive(Debug, Clone)]
pub(crate) struct ValidatedCall {
    pub call_id: String,
    pub provider_call_id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlannedFile {
    pub path: String,
    pub before_digest: Option<String>,
    pub after_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum EffectPlan {
    Patch { files: Vec<PlannedFile> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ToolError {
    UnknownTool,
    InvalidArguments,
    /// Fixed validation guidance, without quoting model arguments or parser errors.
    Arguments {
        message: String,
    },
    Denied,
    Failed,
    Interrupted,
    OutputLimit,
    /// Bounded native file-tool diagnostics, including per-path edit outcomes.
    Workspace(serde_json::Value),
    /// Read-only context failure; never a successful canonical fallback.
    Context(serde_json::Value),
    /// Bounded managed operation failure; SQLite remains authoritative.
    Lifecycle(serde_json::Value),
    /// Bounded diagnostic from an explicitly configured external MCP peer.
    Mcp(serde_json::Value),
}

impl ToolError {
    pub(crate) fn arguments(message: &'static str) -> Self {
        Self::Arguments {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "content", rename_all = "snake_case")]
pub(crate) enum ToolOutcome {
    Success(serde_json::Value),
    Failed(ToolError),
    /// The effect may have happened. Never automatically re-execute this call.
    Unknown(ToolError),
}

#[derive(Clone, Debug)]
pub(crate) struct Cancellation(Arc<watch::Sender<bool>>);

impl Default for Cancellation {
    fn default() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }
}

impl Cancellation {
    pub(crate) fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    pub(crate) async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

pub(crate) trait Tools {
    /// Host context maintenance is distinct from model-requested tool execution.
    async fn prepare_context(
        &mut self,
        _messages: &[super::provider::Message],
        _cancellation: &Cancellation,
    ) -> Result<Option<super::working_set::Preparation>, ToolError> {
        Ok(None)
    }

    /// A host-confirmed lifecycle handoff stops the loop before another effect.
    fn end_reason(&self) -> Option<super::session::EndReason> {
        None
    }

    fn descriptors(&self) -> Vec<ToolDescriptor>;

    /// The adapter owns schema validation; execution receives only the validated object.
    fn validate(&self, name: &str, arguments: &serde_json::Value) -> Result<(), ToolError>;

    /// Record deterministic file preconditions before a potentially partial edit.
    fn effect_plan(&self, _call: &ValidatedCall) -> Option<EffectPlan> {
        None
    }

    /// Implementations must clean up owned processes on drop and reconcile effects whose
    /// completion cannot be observed. Cancellation/deadline may drop this future.
    async fn execute(&mut self, call: &ValidatedCall, cancellation: &Cancellation) -> ToolOutcome;

    /// Settle an owned operation after its execution future was interrupted.
    /// A committed lifecycle handoff may still have a definitive result.
    async fn interrupted(&mut self) -> Option<ToolOutcome> {
        None
    }

    /// Join or stop session-owned effects before the engine records its terminal state.
    /// False means cleanup could not be confirmed; completion must remain unknown.
    async fn shutdown(&mut self) -> bool {
        true
    }
}

pub(crate) trait Host {
    /// Revalidate session authority immediately before each effect.
    async fn authorize(&mut self, call: &ValidatedCall) -> Result<(), ToolError>;

    /// Called only after a record is durable. UI delivery does not own session state.
    fn committed(&mut self, record: &Record);
}
