//! Explicit, host-local provider configuration. No global client or credential environment.

use super::{
    private,
    provider::{ModelChoice, ProviderSettings, ReasoningEffort, valid_model},
    session::Limits,
};
use crate::bridge::{ProviderKind, Secret};
use anyhow::{Context, Result, ensure};
use reqwest::{Url, header::HeaderValue};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub base_url: String,
    pub model: String,
    pub api_key_file: Option<PathBuf>,
    /// Explicit owner-only stdio MCP configuration. Never sent to the provider.
    #[cfg(feature = "nano-mcp")]
    pub mcp_config_file: Option<PathBuf>,
    pub context_tokens: Option<u64>,
    /// Optional per-response ceiling; otherwise the engine selects a budgeted cap.
    pub max_output_tokens: Option<u64>,
    /// Cumulative input/output allowance for a work phase, not the context window. Omit for no limit.
    pub session_tokens: Option<u64>,
    /// How many requests a work phase may make. Omit for no limit.
    pub session_requests: Option<u64>,
    /// How many minutes a session may take, its waits for the user included. Omit for no limit.
    pub session_minutes: Option<u64>,
    pub temperature: Option<f64>,
    pub reasoning_effort: Option<ReasoningEffort>,
    /// What the Supervisor uses in place of `model` and `reasoning_effort`.
    pub supervisor: Option<ModelChoice>,
    #[serde(default = "default_timeout")]
    pub request_timeout_ms: u64,
    #[serde(default = "default_wire")]
    pub wire_bytes: usize,
    #[serde(default = "default_event")]
    pub event_bytes: usize,
    #[serde(default = "default_calls")]
    pub max_tool_calls: usize,
    #[serde(default = "default_usage")]
    pub include_usage: bool,
    /// Evaluation ablations; neither changes provider credentials or model settings.
    #[serde(default = "default_enabled")]
    pub native_context_enabled: bool,
    #[serde(default = "default_enabled")]
    pub working_set_enabled: bool,
    /// What the project says about the provider. A settings file names a plain server.
    #[serde(skip)]
    pub access: Access,
}

/// How a provider of a project is reached.
#[derive(Debug, Clone, Default)]
pub(crate) struct Access {
    /// The provider in the file of the project.
    pub id: Option<String>,
    pub kind: ProviderKind,
    pub api: Api,
    pub key: Option<Secret>,
    pub others: Option<Others>,
    /// The APIs of the models that Copilot may pick on its own.
    pub apis: Vec<(String, Api)>,
    /// What Copilot gave for the model that it picked.
    pub session: Option<Secret>,
}

/// Finds the settings for another model of the project, when a session changes to it.
#[derive(Clone)]
pub(crate) struct Others(pub Arc<Find>);

type Find = dyn Fn(&ModelChoice) -> Result<Config> + Send + Sync;

impl std::fmt::Debug for Others {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Others")
    }
}

/// The protocol of a model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Api {
    /// Chat Completions of OpenAI, which most servers have.
    #[default]
    Chat,
    /// Responses of OpenAI.
    Responses,
    /// Messages of Anthropic.
    Messages,
}

impl Api {
    /// The API of a model of Copilot whose list does not say it.
    pub(crate) fn of_copilot(model: &str) -> Self {
        let version = model.strip_prefix("gpt-").and_then(|rest| {
            let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
            digits.parse::<u32>().ok()
        });
        let is_new_gpt =
            version.is_some_and(|version| version >= 5) && !model.starts_with("gpt-5-mini");
        if is_new_gpt || model.starts_with("grok-") || model.starts_with("mai-code-") {
            Self::Responses
        } else {
            Self::Chat
        }
    }

    /// As the journal has it.
    fn name(self) -> &'static str {
        match self {
            Self::Chat => "openai_chat_completions_v1",
            Self::Responses => "openai_responses_v1",
            Self::Messages => "anthropic_messages_v1",
        }
    }
}

/// The longest credential file.
const KEY_BYTES: usize = 4096;

/// Thirty days: enough for any session, and far from overflowing a deadline.
const MAX_SESSION_MINUTES: u64 = 30 * 24 * 60;

fn default_enabled() -> bool {
    true
}

fn default_timeout() -> u64 {
    120_000
}

/// Each piece of a streamed answer comes in an envelope many times its size.
fn default_wire() -> usize {
    64 * 1024 * 1024
}

fn default_event() -> usize {
    256 * 1024
}

fn default_calls() -> usize {
    64
}

fn default_usage() -> bool {
    true
}

impl Config {
    /// Only an address and a model, and the defaults for the rest.
    #[cfg(feature = "bridge")]
    pub(crate) fn new(base_url: &str, model: &str) -> Result<Self> {
        let mut table = toml::Table::new();
        table.insert("base_url".into(), base_url.trim().into());
        table.insert("model".into(), model.into());
        table.try_into().context("The settings are not valid")
    }

    /// The limits of a session with these settings.
    pub(crate) fn limits(&self) -> Limits {
        Limits {
            tokens: self.session_tokens,
            model_turns: self.session_requests,
            elapsed_ms: self
                .session_minutes
                .map(|minutes| minutes.saturating_mul(60_000)),
            ..Limits::default()
        }
    }

    /// The native launcher calls this explicitly; normal Ferrus config never reads it.
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let bytes = read_private(path, 16 * 1024)?;
        let text = std::str::from_utf8(&bytes).context("Nano settings must be UTF-8")?;
        // TOML diagnostics may quote unknown secret-bearing fields: do not return them.
        toml::from_str(text).map_err(|_| anyhow::anyhow!("Invalid nano provider settings"))
    }

    pub(crate) fn validate(&self) -> Result<(Url, ProviderSettings)> {
        let mut base =
            Url::parse(&self.base_url).map_err(|_| anyhow::anyhow!("Invalid provider URL"))?;

        ensure!(
            base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none()
                && base.host_str().is_some(),
            "Provider URL must not contain credentials, query, or fragment"
        );

        let local = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            base.scheme() == "https" || (base.scheme() == "http" && local),
            "Provider requires HTTPS or loopback HTTP"
        );

        let path = base.path().trim_end_matches('/');
        ensure!(
            path == "/v1" || path.is_empty() && self.access.kind != ProviderKind::Server,
            "This adapter requires a /v1 base URL"
        );

        ensure!(
            valid_model(&self.model) && self.supervisor.as_ref().is_none_or(ModelChoice::is_valid),
            "Invalid model identifier"
        );

        ensure!(
            self.context_tokens
                .is_none_or(|window| (2..=16_777_216).contains(&window))
                && self.max_output_tokens.is_none_or(|output| {
                    output > 0 && self.context_tokens.is_none_or(|window| output < window)
                }),
            "Invalid provider context/output limits"
        );

        ensure!(
            self.temperature
                .is_none_or(|value| value.is_finite() && (0.0..=2.0).contains(&value)),
            "Invalid temperature"
        );

        ensure!(
            self.session_tokens.is_none_or(|limit| limit > 0),
            "Invalid session token budget"
        );

        ensure!(
            self.session_requests.is_none_or(|limit| limit > 0),
            "Invalid session request limit"
        );

        ensure!(
            self.session_minutes
                .is_none_or(|minutes| (1..=MAX_SESSION_MINUTES).contains(&minutes)),
            "Invalid session time limit"
        );

        ensure!(
            (1..=3_600_000).contains(&self.request_timeout_ms)
                && (1024..=64 * 1024 * 1024).contains(&self.wire_bytes)
                && (256..=1024 * 1024).contains(&self.event_bytes)
                && self.event_bytes <= self.wire_bytes
                && (1..=256).contains(&self.max_tool_calls),
            "Invalid provider transport limits"
        );

        base.set_path("/v1");

        let settings = ProviderSettings {
            api: self.access.api.name().into(),
            provider: self.access.id.clone(),
            base_url: base.to_string(),
            model: self.model.clone(),
            context_tokens: self.context_tokens,
            max_output_tokens: self.max_output_tokens,
            temperature: self.temperature,
            reasoning_effort: self.reasoning_effort,
            request_timeout_ms: self.request_timeout_ms,
            wire_bytes: self.wire_bytes,
            event_bytes: self.event_bytes,
            max_tool_calls: self.max_tool_calls,
            include_usage: self.include_usage,
        };

        base.set_path("/v1/chat/completions");

        Ok((base, settings))
    }

    pub(crate) fn authorization(&self) -> Result<Option<HeaderValue>> {
        if let Some(Secret(key)) = &self.access.key {
            return bearer(key).map(Some);
        }

        let Some(path) = &self.api_key_file else {
            return Ok(None);
        };

        ensure!(
            path.is_absolute(),
            "Credential file must be an absolute host-local path"
        );

        let bytes = read_private(path, KEY_BYTES)?;
        let key = std::str::from_utf8(&bytes)
            .map_err(|_| anyhow::anyhow!("Invalid provider credential"))?;
        bearer(key).map(Some)
    }
}

/// The header that carries an API key. Errors never quote the key.
pub(crate) fn bearer(key: &str) -> Result<HeaderValue> {
    let key = key.trim();
    ensure!(
        !key.is_empty() && key.len() <= KEY_BYTES && key.bytes().all(|b| b.is_ascii_graphic()),
        "Invalid provider credential"
    );

    let mut header = HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| anyhow::anyhow!("Invalid provider credential"))?;
    header.set_sensitive(true);
    Ok(header)
}

fn read_private(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = private::read_only_file(path)
        .map_err(|_| anyhow::anyhow!("Nano host file must exist and be owner-only"))?;

    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot read nano host file"))?;

    ensure!(bytes.len() <= limit, "Nano host file exceeds size limit");
    Ok(bytes)
}
