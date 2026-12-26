//! Read and edit the user's Nano provider settings, and list the models a server offers.

use crate::nano::{
    agent::config_path,
    config::{Config, bearer},
    private,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{KeyChange, Provider, REASONING_LEVELS, Secret, same_server};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use toml_edit::{DocumentMut, value};

const DEFAULT_BASE_URL: &str = "http://127.0.0.1:1234/v1";
const SETTINGS_BYTES: u64 = 16 * 1024;
const MODELS_BYTES: usize = 1024 * 1024;
/// Key files that were written here, beside the settings. A key file of the user has another name.
const KEY_FILE: &str = "nano-key-";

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
        session_minutes: config.session_minutes,
        configured: true,
        has_key: config.api_key_file.is_some(),
    })
}

pub(super) fn save(provider: &Provider, key: &KeyChange) -> Result<Provider> {
    let path = config_path(None)?;
    save_to(&path, provider, key)?;
    read_from(&path)
}

/// Change the settings shown, and keep everything else in the file as it is.
fn save_to(path: &Path, provider: &Provider, key: &KeyChange) -> Result<()> {
    let mut document = settings(path)?
        .unwrap_or_default()
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("The Nano settings file is not valid TOML"))?;
    let text = |document: &DocumentMut, name: &str| {
        let text = document.get(name).and_then(|item| item.as_str());
        text.map(str::to_owned)
    };
    let same = text(&document, "base_url").is_some_and(|url| same_server(&url, &provider.base_url));
    let old_key = text(&document, "api_key_file").map(PathBuf::from);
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

    match provider.session_minutes {
        Some(minutes) => {
            let minutes = i64::try_from(minutes).context("The time limit is too long")?;
            document["session_minutes"] = value(minutes);
        }
        None => {
            document.remove("session_minutes");
        }
    }

    let key_file = match key {
        KeyChange::Set(Secret(key)) => {
            bearer(key).context("The API key has characters a key cannot have")?;
            let file = path.with_file_name(format!(
                "{KEY_FILE}{}",
                crate::project::allocate_run_id("key", "bridge")
            ));
            let name = file
                .to_str()
                .context("The path of the settings is not text")?;
            document["api_key_file"] = value(name);
            Some((file, key.trim()))
        }
        KeyChange::Keep if same => None,
        // A key must not follow the settings to another server.
        KeyChange::Keep | KeyChange::Remove => {
            document.remove("api_key_file");
            None
        }
    };

    let text = document.to_string();
    let config = parse(&text)?;
    config.validate()?;
    // The settings name the new file, so the address and the key change in one step.
    if let Some((file, key)) = &key_file {
        replace_private(file, key.as_bytes())?;
    }

    if let Err(error) = replace_private(path, text.as_bytes()) {
        if let Some((file, _)) = &key_file {
            let _ = std::fs::remove_file(file);
        }

        return Err(error);
    }

    if let Some(old) = old_key.filter(|old| config.api_key_file.as_ref() != Some(old)) {
        discard_key(path, &old)?;
    }

    Ok(())
}

/// Delete a key that is no longer used, if it was written here.
fn discard_key(settings: &Path, key: &Path) -> Result<()> {
    let ours = key.parent() == settings.parent()
        && key
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(KEY_FILE));
    if !ours {
        return Ok(());
    }

    match std::fs::remove_file(key) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error)
            .with_context(|| format!("Saved, but cannot delete the old key in {}", key.display())),
        _ => Ok(()),
    }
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

/// `base_url` names a server that may not be saved yet, and `key` its key. The configured key goes
/// only to the configured server.
pub(super) async fn models(base_url: Option<&str>, key: Option<&Secret>) -> Result<Vec<String>> {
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
    let authorization = match key {
        Some(Secret(key)) => Some(bearer(key)?),
        None => request.authorization()?,
    };
    let with_key = authorization.is_some();
    if let Some(authorization) = authorization {
        call = call.header(reqwest::header::AUTHORIZATION, authorization);
    }

    let mut response = call
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("No answer from {}", request.base_url))?;
    if matches!(response.status().as_u16(), 401 | 403) {
        anyhow::bail!(
            "{} {}",
            request.base_url,
            if with_key {
                "did not accept the API key"
            } else {
                "asks for an API key"
            }
        );
    }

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
        assert_eq!(provider.session_minutes, None);
        provider.session_minutes = Some(90);
        save_to(&path, &provider, &KeyChange::Keep).unwrap();
        let mut saved = read_from(&path).unwrap();
        assert_eq!(
            (saved.model.as_str(), &saved.reasoning_effort),
            ("b", &None)
        );
        assert_eq!(saved.session_minutes, Some(90));
        saved.session_minutes = None;
        save_to(&path, &saved, &KeyChange::Keep).unwrap();
        assert_eq!(read_from(&path).unwrap().session_minutes, None);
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
        save_to(&path, &provider, &KeyChange::Keep).unwrap();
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
            Provider {
                session_minutes: Some(0),
                ..provider.clone()
            },
        ] {
            let key = KeyChange::Set(Secret("new-key".into()));
            assert!(save_to(&path, &broken, &key).is_err());
            assert_eq!(read_from(&path).unwrap().model, "a");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_key_stays_private_and_belongs_to_one_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nano.toml");
        let mut provider = Provider {
            base_url: "https://a.example/v1".into(),
            model: "a".into(),
            ..Provider::default()
        };
        let set = |key: &str| KeyChange::Set(Secret(key.into()));
        let keys = || {
            let files = std::fs::read_dir(dir.path()).unwrap();
            let files = files.map(|file| file.unwrap().path());
            files.filter(|file| *file != path).collect::<Vec<_>>()
        };
        let sent = || {
            let config = parse(&settings(&path).unwrap().unwrap()).unwrap();
            let header = config.authorization().unwrap();
            header.map(|header| header.to_str().unwrap().to_owned())
        };

        save_to(&path, &provider, &set(" first \n")).unwrap();
        assert!(read_from(&path).unwrap().has_key);
        assert_eq!(sent().as_deref(), Some("Bearer first"));
        assert!(private::read_only_file(&keys()[0]).is_ok());
        assert!(!std::fs::read_to_string(&path).unwrap().contains("first"));

        for bad in ["", "two words", "caf\u{e9}"] {
            let error = format!("{:#}", save_to(&path, &provider, &set(bad)).unwrap_err());
            assert!(bad.is_empty() || !error.contains(bad), "{error}");
        }
        save_to(&path, &provider, &set("second")).unwrap();
        provider.model = "b".into();
        provider.base_url = "https://a.example/v1/".into();
        save_to(&path, &provider, &KeyChange::Keep).unwrap();
        assert_eq!(sent().as_deref(), Some("Bearer second"));
        assert_eq!(keys().len(), 1);

        provider.base_url = "https://b.example/v1".into();
        save_to(&path, &provider, &KeyChange::Keep).unwrap();
        assert_eq!((sent(), keys().len()), (None, 0));
        assert!(!read_from(&path).unwrap().has_key);
    }

    #[test]
    fn a_key_file_of_the_user_is_never_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nano.toml");
        let own = dir.path().join("my-key");
        replace_private(&own, b"mine").unwrap();
        let text = format!(
            "base_url = 'https://a.example/v1'\nmodel = 'a'\napi_key_file = {}\n",
            value(own.to_str().unwrap())
        );
        for change in [KeyChange::Set(Secret("other".into())), KeyChange::Remove] {
            replace_private(&path, text.as_bytes()).unwrap();
            let provider = read_from(&path).unwrap();
            assert!(provider.has_key);
            save_to(&path, &provider, &change).unwrap();
            assert_eq!(std::fs::read(&own).unwrap(), b"mine");
            let kept = read_from(&path).unwrap().has_key;
            assert_eq!(kept, change != KeyChange::Remove);
        }
    }

    #[test]
    fn only_chat_models_are_offered() {
        let body = br#"{"data":[{"id":"qwen"},{"id":"text-embedding-x"},{"id":"bge-reranker"}]}"#;
        assert_eq!(model_ids(body).unwrap(), ["qwen"]);
        assert!(model_ids(b"<html>").is_err());
    }
}
