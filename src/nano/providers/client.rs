//! svir adapter for the APIs of all providers; Nano retains its durable provider contracts.

pub(crate) mod auto;
pub(super) mod history;
pub(crate) mod transport;

use crate::{
    bridge::{ProviderKind, Secret},
    nano::{
        config::{Api, Config, Others},
        provider::*,
        tools::ToolCall,
    },
};
use anyhow::Result;
use auto::Auto;
use history::Origin;
use svir::{Event, Request, anthropic::messages, openai::chat, openai::responses};
use transport::Turn;

pub(crate) struct ModelClient {
    client: svir::Client<transport::Transport>,
    settings: ProviderSettings,
    /// The model that is asked. It is another one than in the settings after Copilot picked it.
    model: String,
    api: Api,
    auto: Option<Auto>,
    /// Who the next request comes from.
    turn: Turn,
    active: Option<svir::EventStream<transport::Transport>>,
    /// The digest of the request that the active stream answers.
    prefix: String,
    sessions: usize,
    /// The other models that the user can change to.
    others: Option<Others>,
    /// There are no settings for the one that was chosen.
    is_lost: bool,
    /// To take it out of what the server says.
    key: Option<Secret>,
}

impl ModelClient {
    pub(crate) fn new(config: Config) -> Result<Self> {
        Self::shared(config, 1)
    }

    /// For a server that several sessions use. One that answers a request at a time says nothing to the
    /// others meanwhile, so each waits as long as all of them may take.
    pub(crate) fn shared(config: Config, sessions: usize) -> Result<Self> {
        let authorization = config.authorization()?;
        Self::build(&config, authorization.as_ref(), sessions)
    }

    fn build(
        config: &Config,
        authorization: Option<&reqwest::header::HeaderValue>,
        sessions: usize,
    ) -> Result<Self> {
        let (_, mut settings) = config.validate()?;
        // Record the exact decimal svir's f32 encoder sends in the existing f64
        // journal field. Old records remain readable and are never rewritten.
        settings.temperature = settings
            .temperature
            .map(|value| -> Result<f64> {
                Ok(serde_json::from_str(&serde_json::to_string(
                    &(value as f32),
                )?)?)
            })
            .transpose()?;
        let turn = Turn::default();
        let kind = config.access.kind;
        let transport =
            transport::Transport::new(&settings, sessions, &config.access, turn.clone())?;
        let api = config.access.api;
        let url = &settings.base_url;
        let builder = match api {
            Api::Chat => svir::Client::openai(url),
            Api::Responses => svir::Client::openai_responses(url),
            Api::Messages => svir::Client::anthropic().base_url(url),
        };
        let mut builder = builder
            .http(transport)
            .lean_retry(false)
            .think(svir::Think::Keep)
            .limits(limits(&settings))
            .include_usage(settings.include_usage)
            // Transport retains per-read timeouts; Engine owns the total deadline.
            .no_idle_timeout();
        if let Some(window) = settings.context_tokens {
            builder = builder.context_tokens(window);
        }
        if kind != ProviderKind::Server {
            // These services add to their answers at any time.
            builder = builder.lenient();
        }

        let mut secret = None;
        if let Some(header) = authorization {
            let key = header
                .to_str()
                .ok()
                .and_then(|value| value.strip_prefix("Bearer "))
                .ok_or_else(|| anyhow::anyhow!("Invalid provider credential"))?;
            builder = builder.api_key(key);
            secret = Some(Secret(key.into()));
        }

        Ok(Self {
            client: builder
                .build()
                .map_err(|_| anyhow::anyhow!("Cannot initialize nano provider client"))?,
            model: settings.model.clone(),
            settings,
            api,
            auto: Auto::of(config),
            turn,
            active: None,
            prefix: String::new(),
            sessions,
            others: config.access.others.clone(),
            is_lost: false,
            key: secret,
        })
    }

    fn origin(&self) -> Origin {
        Origin {
            api: self.api,
            provider: self.settings.provider.clone(),
            model: self.model.clone(),
        }
    }

    /// Have Copilot pick the model if it should and has not yet.
    async fn pick(&mut self, messages: &[Message]) -> Result<(), ProviderError> {
        let Some(auto) = self.auto.as_mut().filter(|auto| !auto.has_model()) else {
            return Ok(());
        };
        let config = auto.pick(messages).await?;
        let picked = Self::shared(config, self.sessions)
            .map_err(|_| failure(ProviderErrorKind::Protocol))?;
        self.client = picked.client;
        self.model = picked.model;
        self.api = picked.api;
        self.turn = picked.turn;
        self.key = picked.key;
        Ok(())
    }

    fn refused(&self, error: svir::Error) -> ProviderError {
        let mut error = map_error(error);
        if let Some(Secret(key)) = &self.key {
            error.said = error.said.map(|said| said.without(key));
        }
        error
    }

    /// The request, and the digest of its messages.
    fn request(&self, request: ModelRequest) -> Result<(Request, String), ProviderError> {
        let origin = self.origin();
        let mut prefix = history::Prefix::new(&request)?;
        let output = request
            .max_output_tokens
            .min(self.settings.max_output_tokens.unwrap_or(u64::MAX));
        if output == 0 {
            return Err(failure(ProviderErrorKind::ContextOverflow));
        }

        let mut encoded = Request::new(&self.model)
            .max_tokens(output)
            .include_usage(self.settings.include_usage)
            .send_reasoning(true)
            // Only Claude has to be asked for it. The tools and the system prompt have a mark of their own, since
            // the messages change when Nano shortens an old result.
            .cache_system(svir::Cache::Short)
            .cache(svir::Cache::Short);
        if let Some(value) = self.settings.temperature {
            encoded = encoded.temperature(value as f32);
        }

        if let Some(value) = self.settings.reasoning_effort {
            encoded = encoded.reasoning(match value {
                ReasoningEffort::None => svir::Effort::Off,
                // Claude has no such level.
                ReasoningEffort::Minimal if self.api == Api::Messages => svir::Effort::Low,
                ReasoningEffort::Minimal => svir::Effort::Minimal,
                ReasoningEffort::Low => svir::Effort::Low,
                ReasoningEffort::Medium => svir::Effort::Medium,
                ReasoningEffort::High => svir::Effort::High,
                ReasoningEffort::XHigh => svir::Effort::XHigh,
                ReasoningEffort::Max => svir::Effort::Max,
            });
        }

        let last_answer = request
            .messages
            .iter()
            .rposition(|message| matches!(message, Message::Assistant { .. }));
        for (index, message) in request.messages.into_iter().enumerate() {
            if Some(index) == last_answer
                && let Some(end) = encoded.messages.last_mut()
            {
                // Here the request before this one ended. Claude looks for what it cached only 20 blocks back
                // from a mark, and an answer with many calls has more of them.
                end.cache = Some(svir::Cache::Short);
            }

            if !matches!(message, Message::Assistant { .. }) {
                prefix.add(&message)?;
            }

            encoded = match message {
                Message::System { text } if index == 0 => encoded.system(text),
                Message::System { .. } => return Err(failure(ProviderErrorKind::Unsupported)),
                Message::User { text } => encoded.user(text),
                Message::Assistant { response } => {
                    encoded.assistant(history::replay(response, &origin, &mut prefix)?)
                }
                Message::Tool {
                    provider_call_id,
                    outcome,
                } => encoded.tool_result(
                    provider_call_id,
                    // Keep Nano's success/failed/unknown JSON envelope unchanged.
                    serde_json::to_string(&outcome)
                        .map_err(|_| failure(ProviderErrorKind::Protocol))?,
                ),
            };
        }

        for tool in request.tools {
            encoded = encoded
                .tool(svir::Tool::new(tool.name, tool.description).schema(tool.input_schema));
        }

        Ok((encoded, prefix.digest()))
    }

    /// The body that the client sends, which fails if it cannot fit into this window.
    fn encode(
        &self,
        request: &Request,
        window: Option<u64>,
    ) -> Result<svir::body::Body, ProviderError> {
        let window = window.unwrap_or(u64::MAX);
        match self.api {
            Api::Chat => chat::Encoder::new().context_tokens(window).encode(request),
            Api::Responses => {
                let encoder = responses::Encoder::new();
                encoder.context_tokens(window).encode(request)
            }
            Api::Messages => {
                let encoder = messages::Encoder::new();
                encoder.context_tokens(window).encode(request)
            }
        }
        .map_err(map_error)
    }

    #[cfg(test)]
    pub(crate) fn body(&self, request: ModelRequest) -> Result<Vec<u8>, ProviderError> {
        let (request, _) = self.request(request)?;
        self.encode(&request, self.settings.context_tokens)?
            .into_bytes()
            .map(|b| b.to_vec())
            .map_err(map_error)
    }
}

impl Provider for ModelClient {
    fn settings(&self) -> Option<ProviderSettings> {
        let mut settings = self.settings.clone();
        // A journal can be read by anyone who has the file. The address of a provider of a project is in the
        // encrypted file only, and its ID leads there.
        if settings.provider.is_some() {
            settings.base_url.clear();
        }
        Some(settings)
    }

    fn choose(&mut self, choice: ModelChoice) {
        // Another model may have another provider, key, and API.
        if let Some(Others(find)) = &self.others {
            match find(&choice).and_then(|config| Self::shared(config, self.sessions)) {
                Ok(other) => *self = other,
                // The next request says so.
                Err(_) => self.is_lost = true,
            }
        }

        self.model.clone_from(&choice.model);
        self.settings.provider = choice.provider;
        self.settings.model = choice.model;
        self.settings.reasoning_effort = choice.reasoning_effort;
    }

    /// The size of the whole request. The statistics take what is not a message of it for the tools.
    fn estimate_input_tokens(&self, request: &ModelRequest) -> Result<u64, ProviderError> {
        let (request, _) = self.request(request.clone())?;
        self.encode(&request, None).map(|body| body.len())
    }

    fn cancel(&mut self) {
        self.active = None;
    }

    async fn start(&mut self, request: ModelRequest) -> Result<(), ProviderError> {
        self.active = None;
        if self.is_lost {
            return Err(failure(ProviderErrorKind::Authentication));
        }

        self.pick(&request.messages).await?;
        self.turn.set(history::is_from_user(&request.messages));
        let (request, prefix) = self.request(request)?;
        self.prefix = prefix;
        let stream = self.client.stream(request).await;
        let stream = stream.map_err(|error| self.refused(error));
        if let Err(error) = &stream
            && !error.retryable
            && error.diagnostic.is_some()
            && let Some(auto) = &mut self.auto
        {
            // The token may have ended early.
            auto.forget();
        }
        self.active = Some(stream?);
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Option<ProviderEvent>, ProviderError> {
        // Own the stream in this future: dropping an interrupted read closes it.
        let Some(mut active) = self.active.take() else {
            return Ok(None);
        };
        loop {
            let Some(event) = active.next().await else {
                return Ok(None);
            };
            let event = event.map_err(|error| {
                self.refused(error)
                    .with_diagnostic(ProviderDiagnostic::EventStream)
            })?;
            if let Some(event) = event_to_provider(event, &self.origin(), &self.prefix)? {
                if !matches!(event, ProviderEvent::Completed { .. }) {
                    self.active = Some(active);
                }

                return Ok(Some(event));
            }

            // Reasoning is retained as continuation, not displayed. Ready
            // fragments must not starve cancellation while it is assembled.
            tokio::task::yield_now().await;
        }
    }
}

pub(super) fn limits(settings: &ProviderSettings) -> svir::Limits {
    svir::Limits::default()
        .wire_bytes(settings.wire_bytes)
        .event_bytes(settings.event_bytes)
        .tool_calls(settings.max_tool_calls)
}

pub(super) fn event_to_provider(
    event: Event,
    origin: &Origin,
    prefix: &str,
) -> Result<Option<ProviderEvent>, ProviderError> {
    Ok(Some(match event {
        Event::Text(text) => ProviderEvent::TextDelta(text),
        Event::ToolCallDelta(call) if call.arguments.is_empty() => return Ok(None),
        Event::ToolCallDelta(call) => ProviderEvent::ArgumentsDelta(call.arguments),
        Event::Reasoning(_) => return Ok(None),
        Event::Completed(mut done) => {
            if done.finish == svir::FinishReason::Refusal {
                // What it says is the answer. Its calls do not count.
                done.finish = svir::FinishReason::Stop;
                done.calls.clear();
                if done.text.trim().is_empty() {
                    done.text = "The model refused to answer.".into();
                }
            }

            let continuation = history::keep(&done, origin, prefix)?;
            let finish = match done.finish {
                svir::FinishReason::Stop => FinishReason::Stop,
                svir::FinishReason::ToolCalls => FinishReason::ToolCalls,
                svir::FinishReason::Length => FinishReason::Length,
                _ => {
                    return Err(failure(ProviderErrorKind::Unsupported)
                        .with_diagnostic(ProviderDiagnostic::EventStream));
                }
            };
            let calls = if finish == FinishReason::Length {
                // Raw audit calls in the existing Nano journal. Engine/replay
                // exclude every Length call from execution and future history.
                done.cut_calls
                    .into_iter()
                    .map(|call| ToolCall {
                        provider_call_id: call.id.unwrap_or_default(),
                        name: call.name.unwrap_or_default(),
                        arguments: call.arguments,
                    })
                    .collect()
            } else {
                done.calls
                    .into_iter()
                    .map(|call| ToolCall {
                        provider_call_id: call.id,
                        name: call.name,
                        arguments: call.arguments,
                    })
                    .collect()
            };
            ProviderEvent::Completed {
                response: ModelResponse {
                    finish,
                    text: done.text,
                    calls,
                    continuation,
                },
                usage: done.usage.map(|usage| Usage {
                    input_tokens: usage.input,
                    output_tokens: usage.output,
                    reported: true,
                    cached_input_tokens: usage.cache_read,
                    reasoning_tokens: usage.reasoning,
                }),
            }
        }
        _ => return Err(failure(ProviderErrorKind::Unsupported)),
    }))
}

pub(super) fn failure(kind: ProviderErrorKind) -> ProviderError {
    let retryable = matches!(
        kind,
        ProviderErrorKind::Transport
            | ProviderErrorKind::Timeout
            | ProviderErrorKind::RateLimited
            | ProviderErrorKind::TruncatedStream
    );
    ProviderError::new(kind, retryable)
}

pub(super) fn map_error(error: svir::Error) -> ProviderError {
    use std::error::Error;
    let kind = match error.kind() {
        svir::ErrorKind::Transport => ProviderErrorKind::Transport,
        svir::ErrorKind::Timeout => ProviderErrorKind::Timeout,
        svir::ErrorKind::RateLimited => ProviderErrorKind::RateLimited,
        svir::ErrorKind::TruncatedStream => ProviderErrorKind::TruncatedStream,
        svir::ErrorKind::Authentication => ProviderErrorKind::Authentication,
        svir::ErrorKind::ContextOverflow => ProviderErrorKind::ContextOverflow,
        svir::ErrorKind::Protocol | svir::ErrorKind::Server => ProviderErrorKind::Protocol,
        svir::ErrorKind::ResponseLimit => ProviderErrorKind::ResponseLimit,
        _ => ProviderErrorKind::Unsupported,
    };
    let mut out = failure(kind);
    // The server knows better than its status: a limit of the spending does not pass with the next request.
    out.retryable = error.is_retryable();
    out.said = error
        .server_message()
        .and_then(|text| Said::new(text, error.request_id()));
    if error.status().is_none() {
        out.detail = error.detail().map(str::to_owned);
    }
    out.retry_after_ms = error
        .retry_after()
        .map_or(0, |delay| delay.as_millis().min(30_000) as u64);
    out.diagnostic = if error
        .source()
        .is_some_and(|source| source.is::<transport::UnexpectedContentType>())
    {
        Some(ProviderDiagnostic::UnexpectedContentType)
    } else {
        error
            .status()
            .map(|status| ProviderDiagnostic::Http { status })
    };
    out
}
