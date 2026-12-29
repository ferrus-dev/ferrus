//! The model "Auto" of GitHub Copilot. Copilot picks a model for the session, and gives it a token without
//! which some plans cannot use that model.

use super::{failure, transport};
use crate::{
    bridge::{ProviderKind, Secret},
    nano::{
        config::{Api, Config},
        provider::{Message, ProviderDiagnostic, ProviderError, ProviderErrorKind},
    },
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use std::time::{Duration, SystemTime};

/// Its ID in the list of models. Copilot itself does not list it.
pub(crate) const AUTO: &str = "auto";
const PATIENCE: Duration = Duration::from_secs(10);
/// Copilot is asked again before the token ends in the middle of an answer.
const MARGIN: Duration = Duration::from_secs(5 * 60);
const ANSWER_BYTES: usize = 1024 * 1024;
/// How much of the message Copilot gets to pick a model by.
const PROMPT_CHARS: usize = 8000;

pub(super) struct Auto {
    config: Config,
    /// When the model has to be picked again.
    ends: Option<SystemTime>,
}

#[derive(Deserialize)]
struct Pick {
    session_token: String,
    /// In seconds since 1970.
    expires_at: u64,
    selected_model: Model,
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

impl Auto {
    /// Only for a model that is still to be picked.
    pub(super) fn of(config: &Config) -> Option<Self> {
        let is_auto = config.access.kind == ProviderKind::GithubCopilot && config.model == AUTO;
        is_auto.then(|| Self {
            config: config.clone(),
            ends: None,
        })
    }

    pub(super) fn has_model(&self) -> bool {
        self.ends.is_some_and(|ends| SystemTime::now() < ends)
    }

    pub(super) fn forget(&mut self) {
        self.ends = None;
    }

    /// The settings for the model that Copilot picks for these messages.
    pub(super) async fn pick(&mut self, messages: &[Message]) -> Result<Config, ProviderError> {
        let prompt = messages.iter().rev().find_map(|message| match message {
            Message::User { text } => Some(text.chars().take(PROMPT_CHARS).collect::<String>()),
            _ => None,
        });
        let pick = self.ask(&prompt.unwrap_or_default()).await?;
        let ends = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(pick.expires_at));
        let mut config = self.config.clone();
        config.model = pick.selected_model.id;
        if config.model == AUTO {
            return Err(failure(ProviderErrorKind::Protocol));
        }

        let mut known = config.access.apis.iter();
        let known = known.find(|(id, _)| *id == config.model);
        config.access.api = known.map_or_else(|| Api::of_copilot(&config.model), |(_, api)| *api);
        config.access.session = Some(Secret(pick.session_token));
        self.ends = ends.and_then(|ends| ends.checked_sub(MARGIN));
        Ok(config)
    }

    async fn ask(&self, prompt: &str) -> Result<Pick, ProviderError> {
        let config = |_| failure(ProviderErrorKind::Authentication);
        let (mut url, _) = self.config.validate().map_err(config)?;
        url.set_path("/auto");
        let key = self.config.authorization().map_err(config)?;
        let key = key.ok_or_else(|| failure(ProviderErrorKind::Authentication))?;
        let unreachable = |error: reqwest::Error| {
            failure(if error.is_timeout() {
                ProviderErrorKind::Timeout
            } else {
                ProviderErrorKind::Transport
            })
        };
        let client = reqwest::Client::builder()
            .user_agent(transport::USER_AGENT)
            .timeout(PATIENCE)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(unreachable)?;
        let mut request = client
            .post(url)
            .header(AUTHORIZATION, key)
            .header(CONTENT_TYPE, "application/json")
            .body(serde_json::json!({ "prompt": prompt }).to_string());
        for (name, value) in transport::copilot_headers() {
            request = request.header(name, value);
        }

        let mut response = request.send().await.map_err(unreachable)?;
        let status = response.status();
        if !status.is_success() {
            let kind = match status.as_u16() {
                401 | 403 => ProviderErrorKind::Authentication,
                429 => ProviderErrorKind::RateLimited,
                500.. => ProviderErrorKind::Transport,
                _ => ProviderErrorKind::Unsupported,
            };
            let status = status.as_u16();
            return Err(failure(kind).with_diagnostic(ProviderDiagnostic::Http { status }));
        }

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > ANSWER_BYTES {
                return Err(failure(ProviderErrorKind::ResponseLimit));
            }
            body.extend_from_slice(&chunk);
        }
        // The reason could quote the token.
        serde_json::from_slice(&body).map_err(|_| failure(ProviderErrorKind::Protocol))
    }
}
