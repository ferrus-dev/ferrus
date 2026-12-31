//! The providers of this project, the models it uses, and the settings of Nano before it has any.

pub(super) mod catalog;
pub(super) mod github;

use super::suggestions;
use crate::nano::{
    accounts::{self, Account, Accounts, Listed},
    config::{Config, bearer},
    private, provider as nano,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{
    KeyChange, ModelChoice, ModelSettings, Provider, ProviderKind, Roles, Secret, USER_SERVER,
    same_server,
};
use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

const SETTINGS_BYTES: u64 = 16 * 1024;
/// Held from reading the file to writing it.
fn writing() -> MutexGuard<'static, ()> {
    static WRITING: Mutex<()> = Mutex::new(());
    WRITING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Do this away from the loop of the bridge: the Keychain may ask the user first.
pub(super) async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

/// What the project has, and whether that is saved. Until then it goes by the settings of the user.
pub(super) fn load(data_dir: &Path) -> Result<(Accounts, bool)> {
    match accounts::load(&accounts::file(data_dir))? {
        Some(accounts) => Ok((accounts, true)),
        None => {
            let host = accounts::host_file()?.map(|path| of_host(&path));
            Ok((host.transpose()?.unwrap_or_default(), false))
        }
    }
}

pub(super) fn change<T>(
    data_dir: &Path,
    change: impl FnOnce(&mut Accounts) -> Result<T>,
) -> Result<T> {
    let _writing = writing();
    let (mut accounts, _) = load(data_dir)?;
    let done = change(&mut accounts)?;
    accounts::save(&accounts::file(data_dir), &accounts)?;
    Ok(done)
}

fn of_host(path: &Path) -> Result<Accounts> {
    let mut accounts = Accounts::default();
    if let Some(text) = settings(path)? {
        let config = parse(&text)?;
        let choice = |own: nano::ModelChoice| nano::ModelChoice {
            provider: Some(USER_SERVER.into()),
            ..own
        };
        accounts.executor = Some(choice(nano::ModelChoice {
            provider: None,
            model: config.model.trim().to_owned(),
            reasoning_effort: config.reasoning_effort,
        }));
        accounts.supervisor = config.supervisor.clone().map(choice);
        accounts.session_minutes = config.session_minutes;
        accounts.session_tokens = config.session_tokens;
        accounts.session_requests = config.session_requests;
        accounts.providers.push(server_of(USER_SERVER, &config));
    }
    suggestions::add_host(path, &mut accounts)?;
    Ok(accounts)
}

/// The server that settings outside of the project name, with its key.
pub(super) fn server_of(id: &str, config: &Config) -> Account {
    // Without a key that can be read the server says what is missing.
    let key = config.authorization().ok().flatten();
    let key = key.as_ref().and_then(|header| header.to_str().ok());
    let key = key.and_then(|header| header.strip_prefix("Bearer "));
    Account {
        id: id.into(),
        kind: ProviderKind::Server,
        name: usual_name(ProviderKind::Server, &config.base_url),
        base_url: config.base_url.trim().to_owned(),
        key: key.map(|key| Secret(key.to_owned())),
        endpoint: None,
        models: Vec::new(),
    }
}

fn usual_name(kind: ProviderKind, base_url: &str) -> String {
    let url = reqwest::Url::parse(base_url).ok();
    let host = url.as_ref().and_then(|url| url.host_str());
    let port = url.as_ref().and_then(|url| url.port());
    match (kind, host, port) {
        // These are the ports they start with.
        (ProviderKind::Server, Some(_), Some(1234)) => "LM Studio".into(),
        (ProviderKind::Server, Some(_), Some(11434)) => "Ollama".into(),
        (ProviderKind::Server, Some(host), Some(port)) => format!("{host}:{port}"),
        (ProviderKind::Server, Some(host), None) => host.to_owned(),
        _ => kind.name().to_owned(),
    }
}

/// For the frontend. No key leaves the bridge.
fn show(accounts: &Accounts, is_saved: bool, problems: &HashMap<String, String>) -> ModelSettings {
    let provider = |account: &Account| Provider {
        id: account.id.clone(),
        kind: account.kind,
        name: account.name.clone(),
        base_url: account.base_url.clone(),
        endpoint: account.endpoint.clone(),
        has_key: account.key.is_some(),
        models: account
            .models
            .iter()
            .filter(|listed| !listed.is_hidden)
            .map(|listed| listed.shown.clone())
            .collect(),
        problem: problems.get(&account.id).cloned(),
    };
    ModelSettings {
        providers: accounts.providers.iter().map(provider).collect(),
        roles: Roles {
            executor: accounts.executor.clone().map(shown).unwrap_or_default(),
            supervisor: accounts.supervisor.clone().map(shown),
            session_minutes: accounts.session_minutes,
            session_tokens: accounts.session_tokens,
            session_requests: accounts.session_requests,
        },
        suggestions: accounts.suggestions.clone(),
        saved: is_saved,
    }
}

pub(super) fn read(data_dir: &Path) -> Result<ModelSettings> {
    let (accounts, is_saved) = load(data_dir)?;
    Ok(show(&accounts, is_saved, &HashMap::new()))
}

/// A choice of Nano, for the frontend.
pub(super) fn shown(choice: nano::ModelChoice) -> ModelChoice {
    ModelChoice {
        provider: choice.provider.unwrap_or_default(),
        model: choice.model,
        reasoning_effort: choice
            .reasoning_effort
            .and_then(|effort| serde_json::to_value(effort).ok())
            .and_then(|effort| effort.as_str().map(str::to_owned)),
    }
}

/// A choice of the user, for Nano.
pub(super) fn chosen(choice: &ModelChoice) -> Result<nano::ModelChoice> {
    let effort = choice.reasoning_effort.as_deref();
    let provider = choice.provider.trim();
    let choice = nano::ModelChoice {
        provider: (!provider.is_empty()).then(|| provider.to_owned()),
        model: choice.model.trim().to_owned(),
        reasoning_effort: effort
            .map(|effort| serde_json::from_value(effort.into()))
            .transpose()
            .map_err(|_| anyhow::anyhow!("Unknown reasoning level"))?,
    };
    ensure!(choice.is_valid(), "Choose a model");
    Ok(choice)
}

/// Add a provider, or change the one with its ID. The result is its ID.
pub(super) fn save(data_dir: &Path, provider: &Provider, key: &KeyChange) -> Result<String> {
    change(data_dir, |accounts| put(accounts, provider, key))
}

fn put(accounts: &mut Accounts, provider: &Provider, key: &KeyChange) -> Result<String> {
    let base_url = address(provider.kind, &provider.base_url)?;
    let last = accounts.account(&provider.id).cloned();
    ensure!(
        last.is_some() || provider.id.is_empty(),
        "This provider is gone. Add it again."
    );
    let last = last.unwrap_or_default();
    let is_same = last.kind == provider.kind && same_server(&last.base_url, &base_url);
    let new_key = match key {
        KeyChange::Set(Secret(key)) => {
            bearer(key).context("The API key has characters a key cannot have")?;
            Some(Secret(key.trim().to_owned()))
        }
        // A key must not follow the settings to another server.
        KeyChange::Keep if is_same => last.key.clone(),
        KeyChange::Keep | KeyChange::Remove => None,
    };
    ensure!(
        new_key.is_some() || !provider.kind.needs_key(),
        "{} needs a key",
        provider.kind.name()
    );
    let name = provider.name.trim();
    ensure!(
        name.len() <= 100 && !name.chars().any(char::is_control),
        "The name is too long"
    );
    // What it said before was for its key.
    let is_known = is_same && new_key == last.key;
    let account = Account {
        id: match last.id.as_str() {
            "" => crate::project::allocate_run_id("provider", "bridge"),
            id => id.to_owned(),
        },
        kind: provider.kind,
        name: match name {
            "" => usual_name(provider.kind, &base_url),
            name => name.to_owned(),
        },
        endpoint: last.endpoint.filter(|_| is_known),
        models: if is_known { last.models } else { Vec::new() },
        base_url,
        key: new_key,
    };
    let id = account.id.clone();
    match accounts.providers.iter_mut().find(|known| known.id == id) {
        Some(known) => *known = account,
        None => accounts.providers.push(account),
    }
    Ok(id)
}

/// The address as it is saved. People write the one of a server with and without its `/v1`.
fn address(kind: ProviderKind, base_url: &str) -> Result<String> {
    let mut base_url = base_url.trim().trim_end_matches('/').to_owned();
    if base_url.is_empty() {
        ensure!(
            kind != ProviderKind::Server,
            "Enter the address of the server"
        );
        return Ok(base_url);
    }

    let path = reqwest::Url::parse(&base_url).map(|url| url.path().to_owned());
    if kind == ProviderKind::Server && path.is_ok_and(|path| path == "/") {
        base_url.push_str("/v1");
    }
    let mut config = Config::new(&base_url, "-")?;
    config.access.kind = kind;
    config.validate()?;
    Ok(base_url)
}

/// The account that the user has signed in to. The result is its ID.
pub(super) fn save_sign_in(data_dir: &Path, provider: Provider, token: Secret) -> Result<String> {
    change(data_dir, |accounts| {
        // One that was removed in the meantime is a new one.
        let known = accounts.account(&provider.id);
        let provider = Provider {
            id: known.map(|known| known.id.clone()).unwrap_or_default(),
            kind: ProviderKind::GithubCopilot,
            base_url: String::new(),
            ..provider
        };
        put(accounts, &provider, &KeyChange::Set(token))
    })
}

pub(super) fn remove(data_dir: &Path, id: &str) -> Result<()> {
    change(data_dir, |accounts| {
        let uses = |choice: &Option<nano::ModelChoice>| {
            let provider = choice.as_ref().and_then(|own| own.provider.as_deref());
            provider == Some(id)
        };
        let suggests = accounts.suggestions.enabled && accounts.suggestions.provider == id;
        for (is_used, by) in [
            (uses(&accounts.executor), "The Executor"),
            (uses(&accounts.supervisor), "The Supervisor"),
            (suggests, "The editor"),
        ] {
            // Without any other provider there is nothing to choose instead.
            ensure!(
                !is_used || accounts.providers.len() == 1,
                "{by} uses a model of it. Choose another one first."
            );
        }

        accounts.providers.retain(|account| account.id != id);
        if accounts.providers.is_empty() {
            accounts.executor = None;
            accounts.supervisor = None;
        }
        if accounts.suggestions.provider == id {
            accounts.suggestions = Default::default();
        }
        Ok(())
    })
}

pub(super) fn save_roles(data_dir: &Path, roles: &Roles) -> Result<()> {
    change(data_dir, |accounts| {
        let known = |choice: &ModelChoice, role: &'static str| {
            let choice = chosen(choice).context(role)?;
            let id = choice.provider.as_deref().unwrap_or_default();
            let account = accounts.account(id);
            account.with_context(|| format!("{role}: its provider is gone"))?;
            anyhow::Ok(choice)
        };
        let executor = known(&roles.executor, "Executor")?;
        let supervisor = roles.supervisor.as_ref();
        let supervisor = supervisor.map(|own| known(own, "Supervisor")).transpose()?;
        for limit in [
            roles.session_minutes,
            roles.session_tokens,
            roles.session_requests,
        ] {
            ensure!(limit != Some(0), "A limit must be more than nothing");
        }

        accounts.executor = Some(executor.clone());
        accounts.supervisor = supervisor;
        accounts.session_minutes = roles.session_minutes;
        accounts.session_tokens = roles.session_tokens;
        accounts.session_requests = roles.session_requests;
        let mut config = accounts.config(&executor, Path::new("/"))?;
        config.access.others = None;
        config.validate().map(|_| ())
    })
}

/// Ask one provider for its models, or all at once. Who does not answer keeps the ones it had.
pub(super) async fn list(data_dir: &Path, only: Option<String>) -> Result<ModelSettings> {
    let place = data_dir.to_path_buf();
    let (accounts, _) = apart(move || load(&place)).await?;
    let asked = accounts.providers.into_iter();
    let asked = asked.filter(|account| only.as_ref().is_none_or(|id| *id == account.id));
    let answers = asked.map(|account| async {
        let catalog = catalog::list(&account).await;
        (account, catalog)
    });
    let answers = futures_util::future::join_all(answers).await;
    let place = data_dir.to_path_buf();
    apart(move || {
        let _writing = writing();
        let (mut accounts, is_saved) = load(&place)?;
        let mut problems = HashMap::new();
        let mut is_new = false;
        for (asked, answer) in answers {
            // It may have been changed in the meantime.
            let account = accounts.providers.iter_mut().find(|account| {
                account.id == asked.id
                    && account.base_url == asked.base_url
                    && account.key == asked.key
            });
            match (account, answer) {
                (Some(account), Ok(catalog)) => {
                    is_new |=
                        account.models != catalog.models || account.endpoint != catalog.endpoint;
                    account.models = catalog.models;
                    account.endpoint = catalog.endpoint;
                }
                (Some(_), Err(problem)) => {
                    problems.insert(asked.id, format!("{problem:#}"));
                }
                (None, _) => {}
            }
        }
        // A project that goes by the settings of the user stays so until the user changes something.
        if is_new && is_saved {
            accounts::save(&accounts::file(&place), &accounts)?;
        }
        Ok(show(&accounts, is_saved, &problems))
    })
    .await
}

/// The models of an account, to be saved with it.
type Models = Vec<Listed>;

pub(super) fn settings(path: &Path) -> Result<Option<String>> {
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
pub(super) fn parse(text: &str) -> Result<Config> {
    toml::from_str(text).map_err(|_| anyhow::anyhow!("The Nano settings are not valid"))
}

#[cfg(test)]
mod tests;
