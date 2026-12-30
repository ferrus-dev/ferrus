//! A proposal for a text that the user can change: one short request to the model of the Supervisor, without
//! tools. It is not a session, so it has no journal, and nothing is saved.

use crate::nano::{
    agent::{Role, config_path, load_config},
    provider::{
        FinishReason, Message, ModelChoice, ModelRequest, Provider, ProviderError,
        ProviderErrorKind, ProviderEvent, ReasoningEffort,
    },
    providers::client::ModelClient,
};
use anyhow::{Context, Result, bail};
use std::time::Duration;

/// Thinking is asked to be off. A server that thinks anyway needs room for it.
const OUTPUT_TOKENS: u64 = 8_000;
const TIMEOUT: Duration = Duration::from_secs(180);
const ATTEMPTS: usize = 2;

/// Have the model write `what`, such as "checks". `read` takes its answer or says what is wrong with it, and the
/// model may correct that once.
pub(super) async fn ask(
    what: &str,
    prompt: &str,
    request: &str,
    read: impl Fn(&str) -> Result<String>,
) -> Result<String> {
    match tokio::time::timeout(TIMEOUT, answer(what, prompt, request, read)).await {
        Ok(text) => text,
        Err(_) => bail!("The model did not answer in {} seconds", TIMEOUT.as_secs()),
    }
}

async fn answer(
    what: &str,
    prompt: &str,
    request: &str,
    read: impl Fn(&str) -> Result<String>,
) -> Result<String> {
    let config = load_config(&config_path(None)?, Role::Supervisor, None)
        .context("Set up the model in Settings first")?;
    let own = ModelChoice {
        provider: config.access.id.clone(),
        model: config.model.clone(),
        reasoning_effort: config.reasoning_effort,
    };
    let mut provider = ModelClient::new(config)?;
    let mut quick = true;
    let mut correction = String::new();
    let mut attempt = 0;
    loop {
        provider.choose(ModelChoice {
            reasoning_effort: if quick {
                Some(ReasoningEffort::None)
            } else {
                own.reasoning_effort
            },
            ..own.clone()
        });
        let text = match complete(&mut provider, prompt, format!("{request}{correction}")).await {
            Ok(text) => text,
            // Not every server lets a model answer without thinking.
            Err(error) if quick && may_be_the_effort(&error) => {
                quick = false;
                continue;
            }
            Err(error) => bail!("The model did not answer: {}", words(&error)),
        };
        match read(written_in(&text)) {
            Ok(text) => return Ok(text),
            Err(error) => {
                attempt += 1;
                if attempt == ATTEMPTS {
                    bail!("The model did not write {what} that can be used: {error}");
                }
                correction =
                    format!("\n\nYour last answer was refused:\n{text}\n\nThe reason: {error}");
            }
        }
    }
}

async fn complete(
    provider: &mut ModelClient,
    prompt: &str,
    request: String,
) -> Result<String, ProviderError> {
    provider
        .start(ModelRequest {
            messages: vec![
                Message::System {
                    text: prompt.into(),
                },
                Message::User { text: request },
            ],
            tools: Vec::new(),
            max_output_tokens: OUTPUT_TOKENS,
        })
        .await?;
    while let Some(event) = provider.next_event().await? {
        if let ProviderEvent::Completed { response, .. } = event {
            return match response.finish {
                FinishReason::Length => {
                    Err(ProviderError::new(ProviderErrorKind::ResponseLimit, false))
                }
                _ => Ok(response.text),
            };
        }
    }
    Err(ProviderError::new(
        ProviderErrorKind::TruncatedStream,
        false,
    ))
}

fn may_be_the_effort(error: &ProviderError) -> bool {
    use ProviderErrorKind::*;
    !matches!(
        error.kind,
        Transport | Timeout | RateLimited | Authentication
    )
}

fn words(error: &ProviderError) -> &'static str {
    match error.kind {
        ProviderErrorKind::Transport => "its server cannot be reached",
        ProviderErrorKind::Timeout => "its server took too long",
        ProviderErrorKind::RateLimited => "its server is busy, try again later",
        ProviderErrorKind::Authentication => "its server did not accept the API key",
        ProviderErrorKind::ResponseLimit => "its answer was too long",
        ProviderErrorKind::TruncatedStream => "its answer broke off",
        ProviderErrorKind::ContextOverflow => "the request is too long for it",
        ProviderErrorKind::Protocol | ProviderErrorKind::Unsupported => {
            "its server refused the request"
        }
    }
}

/// Models put a text in a fence, and some leave their thoughts above it.
fn written_in(text: &str) -> &str {
    let text = text.rsplit_once("</think>").map_or(text, |(_, text)| text);
    let Some((_, fenced)) = text.split_once("```") else {
        return text.trim();
    };
    let fenced = fenced.split_once('\n').map_or(fenced, |(_, text)| text);
    fenced.split("```").next().unwrap_or(fenced).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_with_or_without_a_fence() {
        let table = "# Rust\n[checks]\ncommands = [\"cargo test\"]";
        for answer in [
            table.to_owned(),
            format!("Here you are:\n```toml\n{table}\n```\nRun them often."),
            format!("<think>```\nHm\n```</think>\n{table}\n"),
        ] {
            assert_eq!(written_in(&answer), table);
        }
    }
}
