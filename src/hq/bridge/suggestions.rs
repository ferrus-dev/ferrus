//! A model suggests what follows at the cursor of an editor.
//!
//! It is one of the models of the project. The settings are read for each question, since the user may
//! have changed them.

mod ask;
mod text;

use super::provider::{self, apart, settings};
use crate::{
    git,
    nano::{
        accounts::{self, Accounts},
        config::Config,
        provider::ModelChoice,
        vault,
    },
};
use anyhow::{Context, Result, ensure};
use ask::Asker;
use ferrus::bridge::{
    AFTER_BYTES, Answer, BEFORE_BYTES, ProviderKind, Suggesting, SuggestionSettings, SuggestionWay,
    TriedSuggestion, same_server,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use text::Gap;
use tokio::sync::oneshot;

/// Beside the settings of Nano, from the time when all projects had the same model for it.
const HOST_FILE: &str = "suggestions.toml";
/// Who waits longer has written it already.
const PATIENCE: Duration = Duration::from_secs(20);
/// The server may load the model first.
const TRIAL_PATIENCE: Duration = Duration::from_secs(120);
const EXAMPLE: Gap = Gap {
    before: "def area(width, height):\n    \"\"\"The area of a rectangle.\"\"\"\n    return ",
    after: "\n\n\nprint(area(2, 3))\n",
};

/// What a project without settings of its own takes from the file of the user.
pub(super) fn add_host(nano: &Path, accounts: &mut Accounts) -> Result<()> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Kept {
        enabled: bool,
        /// None is the server of Nano.
        base_url: Option<String>,
        model: String,
        way: SuggestionWay,
        api_key_file: Option<PathBuf>,
    }

    let Some(text) = settings(&nano.with_file_name(HOST_FILE))? else {
        return Ok(());
    };
    // Nothing in it is worth more than the rest of the settings.
    let kept: Kept = toml::from_str(&text).unwrap_or_default();
    let known = accounts.providers.first();
    let own = kept.base_url.as_deref().filter(|own| {
        let is_known = known.is_some_and(|known| same_server(&known.base_url, own));
        !is_known
    });
    let provider = match own {
        Some(own) => {
            let config = Config {
                api_key_file: kept.api_key_file,
                ..Config::new(own, "-")?
            };
            let account = provider::server_of("suggestions", &config);
            let id = account.id.clone();
            accounts.providers.push(account);
            id
        }
        None => match known {
            Some(known) => known.id.clone(),
            None => return Ok(()),
        },
    };
    accounts.suggestions = SuggestionSettings {
        enabled: kept.enabled,
        provider,
        model: kept.model,
        way: kept.way,
    };
    Ok(())
}

/// Settings that cannot be read turn suggestions off. The page of the settings says what is wrong.
pub(super) fn state(data_dir: &Path) -> Option<Suggesting> {
    // This runs all the time, and must not make the Keychain ask the user.
    if accounts::file(data_dir).exists() && !vault::is_ready() {
        return None;
    }

    let (accounts, _) = provider::load(data_dir).ok()?;
    let own = Some(&accounts.suggestions).filter(|own| own.enabled)?;
    let nano = [&accounts.executor, &accounts.supervisor];
    let is_nanos = nano
        .into_iter()
        .flatten()
        .any(|choice| choice.provider.as_ref() == Some(&own.provider));
    // A service on the internet answers all at once.
    let is_server = accounts
        .account(&own.provider)
        .is_some_and(|account| account.kind == ProviderKind::Server);
    Some(Suggesting {
        shares_server: is_nanos && is_server,
    })
}

fn config(accounts: &Accounts, own: &SuggestionSettings) -> Result<Config> {
    let account = accounts
        .account(&own.provider)
        .context("Choose a model for suggestions first")?;
    let mut config = account.config(&ModelChoice {
        provider: Some(own.provider.clone()),
        model: own.model.trim().to_owned(),
        reasoning_effort: None,
    })?;
    if account.kind == ProviderKind::Server {
        config.temperature = Some(0.);
    }
    config.validate()?;
    Ok(config)
}

pub(super) fn save(data_dir: &Path, shown: &SuggestionSettings) -> Result<()> {
    provider::change(data_dir, |accounts| {
        let own = SuggestionSettings {
            model: shown.model.trim().to_owned(),
            ..shown.clone()
        };
        if own.enabled {
            config(accounts, &own)?;
        }
        accounts.suggestions = own;
        Ok(())
    })
}

pub(super) async fn try_out(
    data_dir: PathBuf,
    shown: SuggestionSettings,
) -> Result<TriedSuggestion> {
    let way = shown.way;
    let config = apart(move || config(&provider::load(&data_dir)?.0, &shown)).await?;
    let asker = Asker::new()?;
    let start = Instant::now();
    let asked = asker.ask(config, way, "area.py", EXAMPLE);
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
    data_dir: PathBuf,
    asker: Result<Asker, String>,
    /// The last question ends when this is dropped.
    last: Option<oneshot::Sender<()>>,
}

impl Suggestions {
    pub(super) fn new(root: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            root,
            data_dir,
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
        let data_dir = self.data_dir.clone();
        async move {
            let asker = asker.map_err(anyhow::Error::msg)?;
            let text = tokio::select! {
                // Nobody waits any more. What it was doing is dropped, its connection as well.
                _ = ended => String::new(),
                text = in_time(PATIENCE, suggest(asker, root, data_dir, path, before, after)) => text?,
            };
            Ok(Answer::Suggestion { text })
        }
    }
}

async fn suggest(
    asker: Asker,
    root: PathBuf,
    data_dir: PathBuf,
    path: String,
    before: String,
    after: String,
) -> Result<String> {
    let (accounts, _) = apart(move || provider::load(&data_dir)).await?;
    let own = &accounts.suggestions;
    if !own.enabled {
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

    let config = config(&accounts, own)?;
    let (before, after) = (text::plain(&before), text::plain(&after));
    let gap = Gap {
        before: &before,
        after: &after,
    };
    let (text, _) = asker.ask(config, own.way, &path, gap).await?;
    Ok(text)
}

/// Whether Git would take the file. What it ignores may be secret, and is no part of the project.
fn is_shared(root: &Path, path: &str) -> Result<bool> {
    let list = ["--literal-pathspecs", "ls-files", "-z", "--cached"];
    let others = ["--others", "--exclude-standard", "--", path];
    let (succeeded, listed) = git::run(root, &[&list[..], &others].concat(), &[])?;
    Ok(succeeded && !listed.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nano::{accounts::Account, private};

    #[test]
    fn a_project_without_settings_takes_those_of_the_user() {
        let directory = tempfile::tempdir().unwrap();
        let nano = directory.path().join("nano.toml");
        let write = |name: &str, text: &str| {
            private::replace(&directory.path().join(name), text.as_bytes()).unwrap();
        };
        let nanos = || Accounts {
            providers: vec![Account {
                id: "server".into(),
                base_url: "http://127.0.0.1:1234/v1".into(),
                ..Account::default()
            }],
            ..Accounts::default()
        };
        let read = || {
            let mut accounts = nanos();
            add_host(&nano, &mut accounts).unwrap();
            accounts
        };
        assert_eq!(read(), nanos());

        write(HOST_FILE, "enabled = true\nmodel = 'small'");
        let shared = read();
        assert_eq!(shared.providers.len(), 1);
        assert_eq!(shared.suggestions.provider, "server");
        assert!(shared.suggestions.enabled);

        write("key", "fixture-key");
        let key = directory.path().join("key");
        write(
            HOST_FILE,
            &format!(
                "enabled = true\nmodel = 'small'\nbase_url = 'http://127.0.0.1:9/v1'\napi_key_file = {:?}",
                key.to_str().unwrap()
            ),
        );
        let own = read();
        assert_eq!(own.providers.len(), 2);
        assert_eq!(own.suggestions.provider, own.providers[1].id);
        assert_eq!(own.providers[1].name, "127.0.0.1:9");
        assert_eq!(own.providers[1].key.as_ref().unwrap().0, "fixture-key");
        let config = config(&own, &own.suggestions).unwrap();
        assert_eq!(
            (config.model.as_str(), config.temperature),
            ("small", Some(0.))
        );

        write(HOST_FILE, "not toml");
        assert!(!read().suggestions.enabled);
    }
}
