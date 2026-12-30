//! The requests for a suggestion.
//!
//! A model that fills in the middle takes `/v1/completions`, which svir does not speak, so this
//! request is made here. A chat model is asked with the client of Nano.

use super::text::{Gap, INSTRUCTIONS, Marks, message};
use crate::nano::{
    config::Config,
    provider::{
        Message, ModelChoice, ModelRequest, Provider, ProviderError, ProviderErrorKind,
        ProviderEvent, ReasoningEffort,
    },
    providers::client::ModelClient,
};
use anyhow::{Context, Result, bail};
use ferrus::bridge::{ProviderKind, SuggestionWay};
use reqwest::{
    Client, StatusCode,
    header::{self, HeaderValue},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

const OUTPUT_TOKENS: u64 = 200;
const ANSWER_BYTES: usize = 256 * 1024;
const CONNECT: Duration = Duration::from_secs(5);
/// For a question that a server on this computer answers at once.
const QUICK: Duration = Duration::from_secs(1);

/// How a server and its model take the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// The prompt has the marks that the model was taught.
    Marks(Marks),
    /// The server sets them, around `suffix`.
    Suffix,
    Chat {
        /// Without thinking first. Not every server lets a model do so.
        is_quick: bool,
    },
}

/// The server, the model, and the choice of the user.
type Asked = (String, String, SuggestionWay);

#[derive(Clone)]
pub(super) struct Asker {
    client: Client,
    /// What has worked.
    known: Arc<Mutex<HashMap<Asked, Ask>>>,
}

/// Why there is no answer.
enum Problem {
    /// The server does not take this kind of question. Another one may do.
    Refused(String),
    Other(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Problem {
    fn from(error: E) -> Self {
        Self::Other(error.into())
    }
}

impl Asker {
    pub(super) fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT)
            .build()
            .context("Cannot set up HTTP")?;
        Ok(Self {
            client,
            known: Arc::default(),
        })
    }

    /// What fits into the gap, and how the model was asked.
    pub(super) async fn ask(
        &self,
        config: Config,
        way: SuggestionWay,
        path: &str,
        gap: Gap<'_>,
    ) -> Result<(String, SuggestionWay)> {
        let authorization = config.authorization()?;
        let key = (config.base_url.clone(), config.model.clone(), way);
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let learned = known().get(&key).copied();
        let mut asks = match learned {
            Some(ask) => vec![ask],
            None => self.asks(&config, way).await,
        }
        .into_iter();
        let mut next = asks.next();
        while let Some(ask) = next {
            next = asks.next();
            let answer = match ask {
                Ask::Chat { is_quick } => {
                    chat(&config, authorization.is_some(), is_quick, path, gap).await
                }
                Ask::Marks(_) | Ask::Suffix => self.fill(&config, &authorization, ask, gap).await,
            };
            match answer {
                Ok(answer) => {
                    known().insert(key, ask);
                    return Ok(match ask {
                        Ask::Chat { .. } => (gap.fit(gap.insertion(&answer)), SuggestionWay::Chat),
                        _ => (gap.fit(&answer), SuggestionWay::Middle),
                    });
                }
                Err(Problem::Refused(_)) if next.is_some() => {}
                Err(Problem::Refused(why)) => {
                    // It may have been another model of the same name before.
                    known().remove(&key);
                    bail!(why);
                }
                Err(Problem::Other(error)) => return Err(error),
            }
        }
        bail!("There is no way to ask this model")
    }

    /// The best way first.
    async fn asks(&self, config: &Config, way: SuggestionWay) -> Vec<Ask> {
        let chat = [Ask::Chat { is_quick: true }, Ask::Chat { is_quick: false }];
        let marks = Marks::of(&config.model);
        // The services have no completions without a chat.
        let is_service = config.access.kind != ProviderKind::Server;
        if is_service || way == SuggestionWay::Chat || way == SuggestionWay::Auto && marks.is_none()
        {
            return chat.into();
        }

        let mut asks = vec![Ask::Suffix];
        if let Some(marks) = marks {
            // Ollama puts a prompt into the frame of a chat, and the marks with it.
            let first = usize::from(self.is_ollama(config).await);
            asks.insert(first, Ask::Marks(marks));
        }
        if way == SuggestionWay::Auto {
            asks.extend(chat);
        }
        asks
    }

    async fn is_ollama(&self, config: &Config) -> bool {
        #[derive(Deserialize)]
        struct Ollama {
            #[serde(rename = "version")]
            _version: String,
        }

        let Ok((mut url, _)) = config.validate() else {
            return false;
        };
        url.set_path("/api/version");
        let answer = async {
            let answer = self.client.get(url).timeout(QUICK).send().await?;
            answer.json::<Ollama>().await
        };
        answer.await.is_ok()
    }

    async fn fill(
        &self,
        config: &Config,
        authorization: &Option<HeaderValue>,
        ask: Ask,
        gap: Gap<'_>,
    ) -> Result<String, Problem> {
        let mut body = json!({
            "model": config.model,
            "prompt": gap.before,
            "max_tokens": OUTPUT_TOKENS,
            "temperature": 0,
            "stream": true,
        });
        match ask {
            Ask::Marks(marks) => {
                body["prompt"] = marks.prompt(gap).into();
                body["stop"] = marks.stops().into();
            }
            _ => body["suffix"] = gap.after.into(),
        }
        let (mut url, _) = config.validate()?;
        url.set_path("/v1/completions");
        let mut request = self.client.post(url).json(&body);
        if let Some(authorization) = authorization {
            request = request.header(header::AUTHORIZATION, authorization.clone());
        }

        let unreachable = |_| anyhow::anyhow!("No answer from {}", config.base_url);
        let mut answer = request.send().await.map_err(unreachable)?;
        let status = answer.status();
        if !status.is_success() {
            return Err(problem(config, authorization.is_some(), status));
        }

        let kind = answer.headers().get(header::CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
        let is_stream = kind.starts_with("text/event-stream");
        let mut read = 0;
        let mut rest = Vec::new();
        let mut text = String::new();
        while let Some(chunk) = answer.chunk().await.map_err(unreachable)? {
            read += chunk.len();
            if read > ANSWER_BYTES {
                return Err(anyhow::anyhow!("The answer of the model is too long").into());
            }

            rest.extend_from_slice(&chunk);
            while let Some(end) = rest.iter().position(|byte| *byte == b'\n' && is_stream) {
                let line: Vec<_> = rest.drain(..=end).collect();
                let Some(event) = line.strip_prefix(b"data:") else {
                    continue;
                };
                if event.trim_ascii() == b"[DONE]" {
                    return Ok(text);
                }
                text.push_str(&piece(event)?);
            }
            // The model stops when the connection is closed.
            if gap.has_enough(&text) {
                return Ok(text);
            }
        }
        // Some servers send it as a whole.
        if !is_stream {
            text = piece(&rest)?;
        }
        Ok(text)
    }
}

/// The text in a part of the answer, or in all of it.
fn piece(json: &[u8]) -> Result<String> {
    #[derive(Deserialize)]
    struct Piece {
        choices: Vec<Choice>,
    }

    #[derive(Deserialize)]
    struct Choice {
        text: Option<String>,
    }

    let piece: Piece = serde_json::from_slice(json)
        .map_err(|_| anyhow::anyhow!("The server did not answer with a completion"))?;
    let first = piece.choices.into_iter().next();
    Ok(first.and_then(|choice| choice.text).unwrap_or_default())
}

fn problem(config: &Config, has_key: bool, status: StatusCode) -> Problem {
    let url = &config.base_url;
    match status.as_u16() {
        401 | 403 if has_key => anyhow::anyhow!("{url} did not accept the API key").into(),
        401 | 403 => anyhow::anyhow!("{url} asks for an API key").into(),
        429 | 502..=504 => anyhow::anyhow!("{url} is busy, it answered {status}").into(),
        _ => Problem::Refused(format!("{url} answered {status}")),
    }
}

async fn chat(
    config: &Config,
    has_key: bool,
    is_quick: bool,
    path: &str,
    gap: Gap<'_>,
) -> Result<String, Problem> {
    let mut provider = ModelClient::new(config.clone())?;
    provider.choose(ModelChoice {
        provider: config.access.id.clone(),
        model: config.model.clone(),
        reasoning_effort: is_quick.then_some(ReasoningEffort::None),
    });
    let request = ModelRequest {
        messages: vec![
            Message::System {
                text: INSTRUCTIONS.into(),
            },
            Message::User {
                text: message(path, gap),
            },
        ],
        tools: Vec::new(),
        max_output_tokens: OUTPUT_TOKENS,
    };
    let refused = |error| refusal(config, has_key, &error);
    provider.start(request).await.map_err(refused)?;
    while let Some(event) = provider.next_event().await.map_err(refused)? {
        if let ProviderEvent::Completed { response, .. } = event {
            return Ok(response.text);
        }
    }
    Err(anyhow::anyhow!("The answer of the model broke off").into())
}

fn refusal(config: &Config, has_key: bool, error: &ProviderError) -> Problem {
    use ProviderErrorKind::*;
    let url = &config.base_url;
    match error.kind {
        Transport | Timeout => anyhow::anyhow!("No answer from {url}").into(),
        TruncatedStream | ResponseLimit => {
            anyhow::anyhow!("The answer of the model broke off").into()
        }
        RateLimited => problem(config, has_key, StatusCode::TOO_MANY_REQUESTS),
        Authentication => problem(config, has_key, StatusCode::UNAUTHORIZED),
        ContextOverflow | Protocol | Unsupported => {
            let why = error.why().map(|why| format!(". {why}"));
            Problem::Refused(format!(
                "{url} refused the request{}",
                why.unwrap_or_default()
            ))
        }
    }
}
