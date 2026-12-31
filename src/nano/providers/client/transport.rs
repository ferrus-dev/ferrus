//! Host HTTP policy and typed diagnostics below svir's protocol implementation.

use super::ProviderSettings;
use crate::{bridge::ProviderKind, nano::config::Access};
use anyhow::Result;
use futures_util::{StreamExt, stream};
use reqwest::{
    Client, Response,
    header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderValue},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use svir::{
    Error, ErrorKind,
    http::{Backend, BoxBody, HttpRequest, HttpResponse, Method},
};

/// The version of the Copilot API that this client was written for.
const COPILOT_VERSION: &str = "2026-08-01";
/// Copilot has a list of models for each program it knows. An OAuth app that it does not know gets a few old ones,
/// unless a request has this ID, which is that of any program on the Copilot SDK. `User-Agent` still names Ferrus.
const COPILOT_INTEGRATION: &str = "copilot-developer-cli";
pub(crate) const USER_AGENT: &str = concat!("Ferrus/", env!("CARGO_PKG_VERSION"));

/// Whether the next request answers the user. Copilot counts what the user asks, and not what an agent
/// asks on its way to the answer.
#[derive(Clone, Default)]
pub(super) struct Turn(Arc<AtomicBool>);

impl Turn {
    pub(super) fn set(&self, is_from_user: bool) {
        self.0.store(is_from_user, Ordering::Relaxed);
    }
}

/// The headers that Copilot wants from any client.
pub(crate) fn copilot_headers() -> [(&'static str, &'static str); 3] {
    [
        ("copilot-integration-id", COPILOT_INTEGRATION),
        ("x-github-api-version", COPILOT_VERSION),
        ("openai-intent", "conversation-edits"),
    ]
}

/// A server that is gone must be noticed at some time.
const MOST_SESSIONS: usize = 16;

pub(super) struct Transport {
    client: Client,
    event_bytes: usize,
    kind: ProviderKind,
    turn: Turn,
    /// Lets the model be asked that Copilot picked.
    session: Option<HeaderValue>,
}

#[derive(Debug, thiserror::Error)]
#[error("Unexpected provider content type")]
pub(super) struct UnexpectedContentType;

impl Transport {
    pub(super) fn new(
        settings: &ProviderSettings,
        sessions: usize,
        access: &Access,
        turn: Turn,
    ) -> Result<Self> {
        let session = access.session.as_ref().map(|token| {
            let mut value = HeaderValue::from_str(&token.0)
                .map_err(|_| anyhow::anyhow!("Copilot gave a token that cannot be sent"))?;
            value.set_sensitive(true);
            anyhow::Ok(value)
        });
        let timeout = Duration::from_millis(settings.request_timeout_ms);
        let sessions = u32::try_from(sessions.clamp(1, MOST_SESSIONS))?;
        Ok(Self {
            kind: access.kind,
            turn,
            session: session.transpose()?,
            client: Client::builder()
                .user_agent(USER_AGENT)
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .no_proxy()
                .connect_timeout(timeout.min(Duration::from_secs(10)))
                .read_timeout(timeout.saturating_mul(sessions))
                .build()
                .map_err(|_| anyhow::anyhow!("Cannot initialize nano HTTP client"))?,
            event_bytes: settings.event_bytes,
        })
    }
}

impl Backend for Transport {
    type Body = BoxBody;

    async fn send(&self, request: HttpRequest) -> Result<HttpResponse<BoxBody>, Error> {
        let method = match request.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            _ => return Err(Error::new(ErrorKind::Unsupported)),
        };
        let is_copilot = self.kind == ProviderKind::GithubCopilot;
        let mut url = request.url;
        if is_copilot {
            // Of these APIs, it has only Messages under /v1.
            for path in ["/chat/completions", "/responses"] {
                if let Some(base) = url.strip_suffix(&format!("/v1{path}")) {
                    url = format!("{base}{path}");
                    break;
                }
            }
        }

        let mut outgoing = self.client.request(method, url);
        if is_copilot {
            let is_from_user = self.turn.0.load(Ordering::Relaxed);
            let initiator = if is_from_user { "user" } else { "agent" };
            outgoing = outgoing.header("x-initiator", initiator);
            for (name, value) in copilot_headers() {
                outgoing = outgoing.header(name, value);
            }
            if let Some(session) = &self.session {
                outgoing = outgoing.header("copilot-session-token", session);
            }
        }

        for (name, value) in request.headers {
            let mut value =
                HeaderValue::from_str(&value).map_err(|_| Error::new(ErrorKind::Config))?;
            value.set_sensitive(!matches!(name.as_str(), "content-type" | "accept"));
            outgoing = outgoing.header(name, value);
        }

        if let Some(mut body) = request.body {
            let mut bytes = Vec::new();
            while let Some(chunk) = body.stream.next().await {
                bytes.extend_from_slice(&chunk?);
            }

            outgoing = outgoing.header(CONTENT_LENGTH, body.length).body(bytes);
        }

        let mut response = outgoing.send().await.map_err(transport_error)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(key, value)| {
                Some((key.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        if response.status().is_success()
            && !response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|value| {
                    value
                        .split(';')
                        .next()
                        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
                })
        {
            return Err(Error::new(ErrorKind::Unsupported)
                .with_detail("the answer is not an event stream")
                .with_source(UnexpectedContentType));
        }

        if !matches!(status, 400 | 413 | 422) {
            return Ok(HttpResponse::new(status, headers, chunks(response)));
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            if chunk.len() > self.event_bytes.saturating_sub(bytes.len()) {
                return Err(Error::new(ErrorKind::ResponseLimit).with_status(status));
            }

            bytes.extend_from_slice(&chunk);
        }

        let body: BoxBody = Box::pin(stream::iter([Ok(bytes::Bytes::from(shortened(bytes)))]));
        Ok(HttpResponse::new(status, headers, body))
    }
}

/// The body as it comes. Of an error svir waits for it only a moment, unless it needs all of it.
fn chunks(response: Response) -> BoxBody {
    Box::pin(stream::try_unfold(response, |mut response| async move {
        let chunk = response.chunk().await.map_err(transport_error)?;
        Ok(chunk.map(|chunk| (chunk, response)))
    }))
}

/// svir reads the first 64 KiB of an error. A server that repeats the prompt in its message may have the code
/// that says what is wrong behind it.
fn shortened(bytes: Vec<u8>) -> Vec<u8> {
    const WHOLE: usize = 64 * 1024;
    const MESSAGE_CHARS: usize = 8 * 1024;
    if bytes.len() <= WHOLE {
        return bytes;
    }

    let Ok(mut body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return bytes;
    };
    if let Some(serde_json::Value::String(message)) = body.pointer_mut("/error/message") {
        *message = message.chars().take(MESSAGE_CHARS).collect();
    }
    serde_json::to_vec(&body).unwrap_or(bytes)
}

fn transport_error(error: reqwest::Error) -> Error {
    // Never forward raw URLs, credentials, or headers.
    Error::new(if error.is_timeout() {
        ErrorKind::Timeout
    } else {
        ErrorKind::Transport
    })
}
