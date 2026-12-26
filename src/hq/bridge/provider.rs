//! Read and edit the user's Nano provider settings, and list the models a server offers.

use crate::nano::{agent::config_path, config::Config, private};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Provider, REASONING_LEVELS};
use std::{
    io::{Read, Write},
    path::Path,
    time::Duration,
};
use toml_edit::{DocumentMut, value};

const DEFAULT_BASE_URL: &str = "http://127.0.0.1:1234/v1";
const SETTINGS_BYTES: u64 = 16 * 1024;
const MODELS_BYTES: usize = 1024 * 1024;

pub(super) fn read() -> Result<Provider> {
    read_from(&config_path(None)?)
}

fn read_from(path: &Path) -> Result<Provider> {
    let Some(text) = settings(path)? else {
        return Ok(Provider {
            base_url: DEFAULT_BASE_URL.into(),
            ..Provider::default()
        });
    };
    let config = parse(&text)?;
    Ok(Provider {
        base_url: config.base_url,
        model: config.model,
        reasoning_effort: config
            .reasoning_effort
            .and_then(|effort| serde_json::to_value(effort).ok())
            .and_then(|effort| effort.as_str().map(str::to_owned)),
        configured: true,
    })
}

pub(super) fn save(provider: &Provider) -> Result<Provider> {
    let path = config_path(None)?;
    save_to(&path, provider)?;
    read_from(&path)
}

/// Change the three settings shown, and keep everything else in the file as it is.
fn save_to(path: &Path, provider: &Provider) -> Result<()> {
    let mut document = settings(path)?
        .unwrap_or_default()
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("The Nano settings file is not valid TOML"))?;
    document["base_url"] = value(provider.base_url.trim());
    document["model"] = value(provider.model.trim());
    match provider.reasoning_effort.as_deref() {
        Some(effort) => {
            ensure!(
                REASONING_LEVELS.contains(&effort),
                "Unknown reasoning level"
            );
            document["reasoning_effort"] = value(effort);
        }
        None => {
            document.remove("reasoning_effort");
        }
    }

    let text = document.to_string();
    parse(&text)?.validate()?;
    replace_private(path, text.as_bytes())
}

fn settings(path: &Path) -> Result<Option<String>> {
    if !path.try_exists()? {
        return Ok(None);
    }

    let mut text = String::new();
    private::read_only_file(path)
        .with_context(|| format!("{} must be readable only by you", path.display()))?
        .take(SETTINGS_BYTES)
        .read_to_string(&mut text)
        .context("Cannot read the Nano settings")?;
    Ok(Some(text))
}

/// The file may hold secrets in fields it does not know, so its text stays out of errors.
fn parse(text: &str) -> Result<Config> {
    toml::from_str(text).map_err(|_| anyhow::anyhow!("The Nano settings are not valid"))
}

/// Write an owner-only file whole, so a failure leaves the previous one in place.
pub(super) fn replace_private(path: &Path, contents: &[u8]) -> Result<()> {
    let directory = path.parent().context("The file has no directory")?;
    std::fs::create_dir_all(directory)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("The file has no name")?;
    let temporary = directory.join(format!(
        ".{name}.{}",
        crate::project::allocate_run_id("write", "bridge")
    ));
    let written = (|| -> Result<()> {
        let mut file = private::file(&temporary, true)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        private::rename(&temporary, path)?;
        Ok(private::sync_directory(directory)?)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }

    written.with_context(|| format!("Cannot write {}", path.display()))
}

/// `base_url` names a server that may not be saved yet. The configured key goes only to the
/// configured server.
pub(super) async fn models(base_url: Option<&str>) -> Result<Vec<String>> {
    let path = config_path(None)?;
    let configured = settings(&path)?.map(|text| parse(&text)).transpose()?;
    let mut request = match (base_url, configured) {
        (Some(url), Some(config)) if same_server(url, &config.base_url) => config,
        (None, Some(config)) => config,
        (Some(url), _) => parse(&format!("base_url = {}\nmodel = \"-\"", value(url.trim())))?,
        (None, None) => anyhow::bail!("No model provider is configured"),
    };
    request.base_url = request.base_url.trim().to_owned();
    if request.model.trim().is_empty() {
        request.model = "-".into();
    }

    let (mut url, _) = request.validate()?;
    url.set_path("/v1/models");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut call = client.get(url);
    if let Some(authorization) = request.authorization()? {
        call = call.header(reqwest::header::AUTHORIZATION, authorization);
    }

    let mut response = call
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("No answer from {}", request.base_url))?;
    ensure!(
        response.status().is_success(),
        "{} answered {}",
        request.base_url,
        response.status()
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= MODELS_BYTES,
            "The model list is too long"
        );
        body.extend_from_slice(&chunk);
    }

    model_ids(&body)
}

fn same_server(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

fn model_ids(body: &[u8]) -> Result<Vec<String>> {
    #[derive(serde::Deserialize)]
    struct Models {
        data: Vec<Model>,
    }

    #[derive(serde::Deserialize)]
    struct Model {
        id: String,
    }

    let models: Models = serde_json::from_slice(body).context("Not a model list")?;
    Ok(models
        .data
        .into_iter()
        .map(|model| model.id)
        .filter(|id| {
            let id = id.to_ascii_lowercase();
            !id.contains("embed") && !id.contains("rerank")
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_keeps_the_settings_it_does_not_show_and_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nano.toml");
        let initial = read_from(&path).unwrap();
        assert!(!initial.configured);
        assert_eq!(initial.base_url, DEFAULT_BASE_URL);

        let text = "# mine\nbase_url = 'http://127.0.0.1:1234/v1'\nmodel = 'a'\ntemperature = 0.7\nreasoning_effort = 'low'\n";
        replace_private(&path, text.as_bytes()).unwrap();
        let mut provider = read_from(&path).unwrap();
        assert_eq!(provider.reasoning_effort.as_deref(), Some("low"));

        provider.model = " b ".into();
        provider.reasoning_effort = None;
        save_to(&path, &provider).unwrap();
        let saved = read_from(&path).unwrap();
        assert_eq!((saved.model.as_str(), saved.reasoning_effort), ("b", None));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("# mine") && written.contains("temperature = 0.7"));
        assert!(private::read_only_file(&path).is_ok());
    }

    #[test]
    fn invalid_settings_never_replace_valid_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nano.toml");
        let provider = Provider {
            base_url: DEFAULT_BASE_URL.into(),
            model: "a".into(),
            ..Provider::default()
        };
        save_to(&path, &provider).unwrap();
        for broken in [
            Provider {
                base_url: "http://example.com/v1".into(),
                ..provider.clone()
            },
            Provider {
                model: " ".into(),
                ..provider.clone()
            },
            Provider {
                reasoning_effort: Some("lots".into()),
                ..provider.clone()
            },
        ] {
            assert!(save_to(&path, &broken).is_err());
            assert_eq!(read_from(&path).unwrap().model, "a");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_chat_models_are_offered() {
        let body = br#"{"data":[{"id":"qwen"},{"id":"text-embedding-x"},{"id":"bge-reranker"}]}"#;
        assert_eq!(model_ids(body).unwrap(), ["qwen"]);
        assert!(model_ids(b"<html>").is_err());
    }
}
