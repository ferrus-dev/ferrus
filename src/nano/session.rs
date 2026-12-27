//! Transport-neutral session protocol and persisted resource accounting.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::provider::{
    ModelChoice, ModelResponse, ProviderDiagnostic, ProviderErrorKind, ProviderSettings, Usage,
};
use super::tools::{EffectPlan, ToolCall, ToolOutcome};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionIdentity {
    pub session_id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum SessionCommand {
    Start {
        input: String,
    },
    Cancel,
    Interact,
    Steer {
        text: String,
        input_id: Option<String>,
    },
    /// Continue with another model.
    Choose(ModelChoice),
}

/// The most output one request asks for. Servers refuse more than a model can write.
pub(crate) const OUTPUT_TOKENS: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    /// Requests to the model, retries and summaries included. Without it, they are not limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_turns: Option<u64>,
    /// Input and output of all requests together. Without it, they are not limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u64>,
    pub retries: u64,
    pub no_progress: u64,
    /// How long a session may take, its waits for the user included. Without it, time is not limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    pub context_bytes: usize,
    pub response_bytes: usize,
    pub tool_output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            model_turns: None,
            tokens: None,
            tool_calls: None,
            retries: 3,
            no_progress: 8,
            elapsed_ms: None,
            context_bytes: 256 * 1024,
            response_bytes: 192 * 1024,
            tool_output_bytes: 32 * 1024,
        }
    }
}

impl Limits {
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            [
                self.model_turns,
                self.tokens,
                self.tool_calls,
                self.elapsed_ms
            ]
            .into_iter()
            .flatten()
            .all(|limit| limit > 0)
                && self.no_progress > 0
                && self.context_bytes > 0
                && self.response_bytes > 0
                && self.tool_output_bytes > 0,
            "Session limits must be positive (retries may be zero)"
        );

        Ok(())
    }

    pub(crate) fn tokens_left(&self, budget: &Budget) -> u64 {
        self.tokens
            .map_or(u64::MAX, |limit| limit.saturating_sub(budget.tokens()))
    }

    pub(crate) fn turns_left(&self, budget: &Budget) -> u64 {
        self.model_turns
            .map_or(u64::MAX, |limit| limit.saturating_sub(budget.model_turns))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LaunchEvidence {
    pub baseline_tree: String,
    pub native_context_enabled: bool,
    pub working_set_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_peer_mode: Option<GraphPeerMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_peer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_peer_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tool_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_peer_timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GraphPeerMode {
    Absent,
    Partial,
    Complete,
}

pub(crate) fn effective_settings_sha256(
    provider: &ProviderSettings,
    limits: &Limits,
    evidence: &LaunchEvidence,
) -> anyhow::Result<String> {
    #[derive(Serialize)]
    struct EffectiveSettings<'a> {
        version: u8,
        provider: &'a ProviderSettings,
        limits: &'a Limits,
        native_context_enabled: bool,
        working_set_enabled: bool,
        graph_peer_mode: GraphPeerMode,
        #[serde(skip_serializing_if = "Option::is_none")]
        graph_peer_id: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        mcp_peer_count: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        mcp_tool_count: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        graph_peer_timeout_ms: Option<u64>,
    }

    let graph_peer_mode = evidence
        .graph_peer_mode
        .ok_or_else(|| anyhow::anyhow!("Graph peer mode is missing"))?;
    let settings = EffectiveSettings {
        version: if evidence.graph_peer_timeout_ms.is_some() {
            4
        } else if evidence.mcp_peer_count.is_some() || evidence.mcp_tool_count.is_some() {
            3
        } else if evidence.graph_peer_id.is_some() {
            2
        } else {
            1
        },
        provider,
        limits,
        native_context_enabled: evidence.native_context_enabled,
        working_set_enabled: evidence.working_set_enabled,
        graph_peer_mode,
        graph_peer_id: evidence.graph_peer_id.as_deref(),
        mcp_peer_count: evidence.mcp_peer_count,
        mcp_tool_count: evidence.mcp_tool_count,
        graph_peer_timeout_ms: evidence.graph_peer_timeout_ms,
    };
    Ok(Sha256::digest(serde_json::to_vec(&settings)?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Budget {
    pub model_turns: u64,
    pub tool_calls: u64,
    pub retries: u64,
    pub no_progress: u64,
    pub elapsed_ms: u64,
    pub reported_input_tokens: u64,
    pub reported_output_tokens: u64,
    pub estimated_input_tokens: u64,
    pub estimated_output_tokens: u64,
    pub reserved_input_tokens: u64,
    pub reserved_output_tokens: u64,
}

impl Budget {
    pub(crate) fn tokens(&self) -> u64 {
        self.reported_input_tokens
            .saturating_add(self.reported_output_tokens)
            .saturating_add(self.estimated_input_tokens)
            .saturating_add(self.estimated_output_tokens)
            .saturating_add(self.reserved_input_tokens)
            .saturating_add(self.reserved_output_tokens)
    }

    pub(crate) fn charge(&mut self, usage: &Usage) {
        let (input, output) = if usage.reported {
            (
                &mut self.reported_input_tokens,
                &mut self.reported_output_tokens,
            )
        } else {
            (
                &mut self.estimated_input_tokens,
                &mut self.estimated_output_tokens,
            )
        };

        *input = input.saturating_add(usage.input_tokens);
        *output = output.saturating_add(usage.output_tokens);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitKind {
    ModelTurns,
    Tokens,
    ToolCalls,
    Retries,
    NoProgress,
    Elapsed,
    ContextBytes,
    ContextTokens,
    ResponseBytes,
    ToolOutputBytes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", content = "detail", rename_all = "snake_case")]
pub(crate) enum EndReason {
    ModelFinished,
    DefinitionCompleted,
    ReviewCompleted,
    ConsultationResponded,
    Submitted,
    TaskFailed,
    Paused,
    AuthorityLost,
    Cancelled,
    /// The process ended first, and the session had no time limit to charge for it.
    Interrupted,
    Limit(LimitKind),
    ProviderFailed,
    ProviderProtocol,
    ProviderTruncated,
    JournalFailed,
    EffectUnknown,
}

impl EndReason {
    /// These stops cannot make progress by launching another process in the same work phase.
    pub(crate) fn managed_failure_code(
        &self,
        retryable_provider_failure: bool,
    ) -> Option<&'static str> {
        match self {
            Self::ProviderProtocol if !retryable_provider_failure => Some("nano_provider_protocol"),
            Self::ProviderFailed if !retryable_provider_failure => Some("nano_provider_failed"),
            Self::ProviderTruncated => Some("nano_provider_truncated"),
            Self::Limit(LimitKind::Tokens) => Some("nano_limit_tokens"),
            Self::Limit(LimitKind::ModelTurns) => Some("nano_limit_model_turns"),
            Self::Limit(LimitKind::ToolCalls) => Some("nano_limit_tool_calls"),
            Self::Limit(LimitKind::Retries) => Some("nano_limit_retries"),
            Self::Limit(LimitKind::NoProgress) => Some("nano_limit_no_progress"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(crate) enum SessionEvent {
    Started {
        identity: SessionIdentity,
        limits: Limits,
        input: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_evidence: Option<Box<LaunchEvidence>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inherited_budget: Option<Budget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<Box<ProviderSettings>>,
    },
    ModelStarted {
        turn: u64,
    },
    UserInput {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_id: Option<String>,
    },
    /// What the host tells the model after an empty answer.
    HostMessage {
        text: String,
    },
    InputRequested,
    InteractionOpened,
    /// Requests from here on use this model instead of the one the session started with.
    ModelChosen {
        choice: ModelChoice,
    },
    CompactionStarted {
        turn: u64,
        retained_from: usize,
    },
    CompactionCompleted {
        summary: super::compaction::Summary,
        usage: Usage,
    },
    ContextPrepared {
        preparation: super::working_set::Preparation,
    },
    ContextComposed {
        composition: ContextComposition,
    },
    ModelCompleted {
        response: ModelResponse,
        usage: Usage,
    },
    ModelFailed {
        retryable: bool,
        usage: Usage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ProviderErrorKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostic: Option<ProviderDiagnostic>,
    },
    ToolIntent {
        call_id: String,
        call: ToolCall,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effect_plan: Option<EffectPlan>,
        /// Legacy records had no separate execution boundary.
        #[serde(default, skip_serializing_if = "is_false")]
        start_recorded: bool,
    },
    ToolStarted {
        call_id: String,
    },
    ToolResult {
        call_id: String,
        outcome: ToolOutcome,
    },
    Ended {
        reason: EndReason,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContextComposition {
    pub history_messages: usize,
    pub request_messages: usize,
    pub stable_prefix_messages: usize,
    pub input_tokens_estimated: u64,
    pub output_tokens_reserved: u64,
    pub context_window_tokens: u64,
    pub evicted_outputs: usize,
    pub summary_present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly_elapsed_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub version: u32,
    pub session_id: String,
    pub sequence: u64,
    pub budget: Budget,
    pub event: SessionEvent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionEnd {
    pub reason: EndReason,
    pub budget: Budget,
    /// False means the final state could not be durably recorded. Never acknowledge it as committed.
    pub durable: bool,
    /// A compaction attempt can stop its session on a retryable provider error.
    pub retryable_provider_failure: bool,
}
