//! A model suggests what follows at the cursor of an editor.
//!
//! Its settings are for all projects of this computer, in a file beside those of Nano. They are read
//! for each question, since the bridge of another project may have changed them.

mod ask;
mod text;

use super::provider::{self, replace_private, settings};
use crate::{
    git,
    nano::{
        agent::config_path,
        config::{Config, bearer},
    },
};
use anyhow::{Context, Result, ensure};
use ask::Asker;
use ferrus::bridge::{
    AFTER_BYTES, Answer, BEFORE_BYTES, KeyChange, Secret, Suggesting, SuggestionSettings,
    SuggestionWay, TriedSuggestion, same_server,
};
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use text::Gap;
use tokio::sync::oneshot;

const FILE: &str = "suggestions.toml";
/// Who waits longer has written it already.
const PATIENCE: Duration = Duration::from_secs(20);
/// The server may load the model first.
const TRIAL_PATIENCE: Duration = Duration::from_secs(120);
const EXAMPLE: Gap = Gap {
    before: "def area(width, height):\n    \"\"\"The area of a rectangle.\"\"\"\n    return ",
    after: "\n\n\nprint(area(2, 3))\n",
};

/// What the file has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    model: String,
    way: SuggestionWay,
    /// Only for a server of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key_file: Option<PathBuf>,
}

impl Kept {
    /// For the frontend.
    fn shown(&self) -> SuggestionSettings {
        SuggestionSettings {
            enabled: self.enabled,
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            way: self.way,
            has_key: self.api_key_file.is_some(),
        }
    }

    /// The server and the model.
    fn config(&self, nano: &Path) -> Result<Config> {
        let server = match &self.base_url {
            Some(url) => Config {
                api_key_file: self.api_key_file.clone(),
                ..provider::server(url)?
            },
            None => {
                let nano = settings(nano)?.context(
                    "Set up the model server of Nano first, or give suggestions one of their own",
                )?;
                let nano = provider::parse(&nano)?;
                // The rest of its settings is for sessions.
                Config {
                    api_key_file: nano.api_key_file.clone(),
                    ..provider::server(&nano.base_url)?
                }
            }
        };
        let config = Config {
            model: self.model.clone(),
            temperature: Some(0.),
            ..server
        };
        config.validate()?;
        Ok(config)
    }
}

fn load(nano: &Path) -> Result<Kept> {
    let text = settings(&nano.with_file_name(FILE)).context("The settings for suggestions")?;
    toml::from_str(&text.unwrap_or_default())
        .map_err(|_| anyhow::anyhow!("The settings for suggestions are not valid"))
}

pub(super) fn read() -> Result<SuggestionSettings> {
    Ok(load(&config_path(None)?)?.shown())
}

/// Settings that cannot be read turn suggestions off. The page of the settings says what is wrong.
pub(super) fn state() -> Option<Suggesting> {
    let nano = config_path(None).ok()?;
    let kept = load(&nano).ok().filter(|kept| kept.enabled)?;
    let shares_server = match &kept.base_url {
        None => true,
        Some(own) => {
            let nano = settings(&nano).ok().flatten();
            let nano = nano.and_then(|text| provider::parse(&text).ok());
            nano.is_some_and(|nano| same_server(own, &nano.base_url))
        }
    };
    Some(Suggesting { shares_server })
}

/// The server that suggestions have of their own, with its key, if it is this one.
pub(super) fn own_server(base_url: &str) -> Result<Option<Config>> {
    let kept = load(&config_path(None)?).unwrap_or_default();
    let is_own = |own: &String| same_server(own, base_url);
    if !kept.base_url.as_ref().is_some_and(is_own) {
        return Ok(None);
    }

    Ok(Some(Config {
        api_key_file: kept.api_key_file,
        ..provider::server(base_url)?
    }))
}

pub(super) fn save(shown: &SuggestionSettings, key: &KeyChange) -> Result<SuggestionSettings> {
    Ok(save_beside(&config_path(None)?, shown, key)?.shown())
}

fn save_beside(nano: &Path, shown: &SuggestionSettings, key: &KeyChange) -> Result<Kept> {
    let path = nano.with_file_name(FILE);
    // What cannot be read is replaced: nothing in it is worth more than settings that work.
    let last = load(nano).unwrap_or_default();
    let mut kept = with_key(&last, shown, key);
    let new_key = match key {
        KeyChange::Set(Secret(key)) if kept.base_url.is_some() => {
            let file = provider::new_key_file(&path, key)?;
            kept.api_key_file = Some(file.clone());
            Some((file, key.trim()))
        }
        _ => None,
    };
    if kept.enabled {
        kept.config(nano)?;
    }

    // The settings name the new file, so the address and the key change in one step.
    if let Some((file, key)) = &new_key {
        replace_private(file, key.as_bytes())?;
    }

    if let Err(error) = replace_private(&path, toml::to_string(&kept)?.as_bytes()) {
        if let Some((file, _)) = &new_key {
            let _ = std::fs::remove_file(file);
        }

        return Err(error);
    }

    if let Some(old) = &last.api_key_file
        && kept.api_key_file.as_ref() != Some(old)
    {
        provider::discard_key(&path, old)?;
    }

    Ok(kept)
}

/// The settings of a form. A saved key stays only for its own server.
fn with_key(last: &Kept, shown: &SuggestionSettings, key: &KeyChange) -> Kept {
    let base_url = shown.base_url.as_deref().map(str::trim);
    let base_url = base_url.filter(|url| !url.is_empty());
    let is_same =
        matches!((&last.base_url, base_url), (Some(old), Some(new)) if same_server(old, new));
    let keeps = is_same && *key == KeyChange::Keep;
    Kept {
        enabled: shown.enabled,
        base_url: base_url.map(str::to_owned),
        model: shown.model.trim().to_owned(),
        way: shown.way,
        api_key_file: last.api_key_file.clone().filter(|_| keeps),
    }
}

pub(super) async fn try_out(
    shown: &SuggestionSettings,
    key: &KeyChange,
) -> Result<TriedSuggestion> {
    let nano = config_path(None)?;
    let kept = with_key(&load(&nano).unwrap_or_default(), shown, key);
    let config = kept.config(&nano)?;
    let mut authorization = config.authorization()?;
    if let KeyChange::Set(Secret(key)) = key
        && kept.base_url.is_some()
    {
        authorization = Some(bearer(key).context("The API key has characters a key cannot have")?);
    }

    let asker = Asker::new()?;
    let start = Instant::now();
    let asked = asker.ask(config, authorization, kept.way, "area.py", EXAMPLE);
    let (text, way) = in_time(TRIAL_PATIENCE, asked).await?;
    Ok(TriedSuggestion {
        text,
        way,
        millis: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

async fn in_time<T>(patience: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    let answer = tokio::time::timeout(patience, work).await;
    answer.unwrap_or_else(|_| {
        let seconds = patience.as_secs();
        anyhow::bail!("The model did not answer in {seconds} seconds")
    })
}

pub(super) struct Suggestions {
    root: PathBuf,
    asker: Result<Asker, String>,
    /// The last question ends when this is dropped.
    last: Option<oneshot::Sender<()>>,
}

impl Suggestions {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            asker: Asker::new().map_err(|error| format!("{error:#}")),
            last: None,
        }
    }

    pub(super) fn stop(&mut self) {
        self.last = None;
    }

    pub(super) fn suggest(
        &mut self,
        path: String,
        before: String,
        after: String,
    ) -> impl Future<Output = Result<Answer>> + Send + use<> {
        let (last, ended) = oneshot::channel();
        self.last = Some(last);
        let (root, asker) = (self.root.clone(), self.asker.clone());
        async move {
            let asker = asker.map_err(anyhow::Error::msg)?;
            let text = tokio::select! {
                // Nobody waits any more. What it was doing is dropped, its connection as well.
                _ = ended => String::new(),
                text = in_time(PATIENCE, suggest(asker, root, path, before, after)) => text?,
            };
            Ok(Answer::Suggestion { text })
        }
    }
}

async fn suggest(
    asker: Asker,
    root: PathBuf,
    path: String,
    before: String,
    after: String,
) -> Result<String> {
    let nano = config_path(None)?;
    let kept = load(&nano)?;
    if !kept.enabled {
        return Ok(String::new());
    }

    ensure!(
        before.len() <= BEFORE_BYTES && after.len() <= AFTER_BYTES,
        "The text around the cursor is too long"
    );
    let file = path.clone();
    if !tokio::task::spawn_blocking(move || is_shared(&root, &file)).await?? {
        return Ok(String::new());
    }

    let config = kept.config(&nano)?;
    let authorization = config.authorization()?;
    let (before, after) = (text::plain(&before), text::plain(&after));
    let gap = Gap {
        before: &before,
        after: &after,
    };
    let (text, _) = asker
        .ask(config, authorization, kept.way, &path, gap)
        .await?;
    Ok(text)
}

/// Whether Git would take the file. What it ignores may be secret, and is no part of the project.
fn is_shared(root: &Path, path: &str) -> Result<bool> {
    let list = ["--literal-pathspecs", "ls-files", "-z", "--cached"];
    let others = ["--others", "--exclude-standard", "--", path];
    let (succeeded, listed) = git::run(root, &[&list[..], &others].concat(), &[])?;
    Ok(succeeded && !listed.is_empty())
}

/// What an authorization header is, for the requests of [`ask`].
type Authorization = Option<HeaderValue>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nano::private;

    fn shown(base_url: Option<&str>, enabled: bool) -> SuggestionSettings {
        SuggestionSettings {
            enabled,
            base_url: base_url.map(str::to_owned),
            model: " small ".into(),
            ..SuggestionSettings::default()
        }
    }

    #[test]
    fn a_key_belongs_to_a_server_of_its_own() {
        let directory = tempfile::tempdir().unwrap();
        let nano = directory.path().join("nano.toml");
        assert_eq!(load(&nano).unwrap(), Kept::default());
        let set = || KeyChange::Set(Secret("fixture-key".into()));
        let keys = || {
            let files = std::fs::read_dir(directory.path()).unwrap();
            let files = files.map(|file| file.unwrap().file_name().into_string().unwrap());
            files.filter(|name| name.starts_with("nano-key-")).count()
        };

        let own = shown(Some("https://a.example/v1"), true);
        let kept = save_beside(&nano, &own, &set()).unwrap();
        assert_eq!(kept.model, "small");
        assert!(kept.shown().has_key && keys() == 1);
        assert!(private::read_only_file(&nano.with_file_name(FILE)).is_ok());
        let config = kept.config(&nano).unwrap();
        let header = config.authorization().unwrap().unwrap();
        assert_eq!(header.to_str().unwrap(), "Bearer fixture-key");

        // Turning it off keeps the key, and another server does not get it.
        let kept = save_beside(
            &nano,
            &shown(own.base_url.as_deref(), false),
            &KeyChange::Keep,
        );
        assert!(kept.unwrap().shown().has_key);
        let other = shown(Some("https://b.example/v1"), true);
        let kept = save_beside(&nano, &other, &KeyChange::Keep).unwrap();
        assert!(!kept.shown().has_key && keys() == 0);
        // Nano has its own.
        let kept = save_beside(&nano, &shown(Some(" "), false), &set()).unwrap();
        assert_eq!((kept.base_url, kept.api_key_file, keys()), (None, None, 0));
    }

    #[test]
    fn suggestions_that_cannot_work_are_not_turned_on() {
        let directory = tempfile::tempdir().unwrap();
        let nano = directory.path().join("nano.toml");
        let save = |shown: &SuggestionSettings| save_beside(&nano, shown, &KeyChange::Keep);
        let problem = format!("{:#}", save(&shown(None, true)).unwrap_err());
        assert!(
            problem.contains("Set up the model server of Nano"),
            "{problem}"
        );
        assert!(save(&shown(Some("http://a.example/v1"), true)).is_err());
        let nameless = SuggestionSettings {
            model: " ".into(),
            ..shown(Some("https://a.example/v1"), true)
        };
        assert!(save(&nameless).is_err());
        assert_eq!(load(&nano).unwrap(), Kept::default());

        // The server of Nano comes with its key, and without its other settings.
        let text = "base_url = 'http://127.0.0.1:1/v1'\nmodel = 'big'\nreasoning_effort = 'high'\nmax_output_tokens = 9\n";
        replace_private(&nano, text.as_bytes()).unwrap();
        let config = save(&shown(None, true)).unwrap().config(&nano).unwrap();
        assert_eq!(config.base_url, "http://127.0.0.1:1/v1");
        assert_eq!(
            (config.model.as_str(), config.max_output_tokens),
            ("small", None)
        );
        assert!(config.reasoning_effort.is_none());
    }

    #[test]
    fn a_file_that_git_ignores_is_not_shared() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for name in ["a.rs", ".env", "*.rs"] {
            std::fs::write(root.join(name), "text").unwrap();
        }
        assert!(!is_shared(root, "a.rs").unwrap());
        git::output(root, &["init", "--quiet"]).unwrap();
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        assert!(is_shared(root, "a.rs").unwrap());
        for path in [".env", "../a.rs", "gone.rs", ""] {
            assert!(!is_shared(root, path).unwrap(), "{path}");
        }
    }
}
