//! The providers of a project, and which of their models it uses.
//!
//! They are in one encrypted file of the project. A session gets the path of the file in place of the
//! settings of `~/.ferrus/nano.toml`, and takes from there what belongs to its model.

use super::{
    agent::{self, Role},
    config::{Access, Api, Config, Others},
    provider::ModelChoice,
    vault,
};
use crate::bridge::{Model, ProviderKind, Secret, SuggestionSettings, same_server};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const FILE: &str = "models.sealed";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Accounts {
    pub providers: Vec<Account>,
    pub executor: Option<ModelChoice>,
    /// What the Supervisor uses in place of the Executor's.
    pub supervisor: Option<ModelChoice>,
    pub suggestions: SuggestionSettings,
    pub session_minutes: Option<u64>,
    pub session_tokens: Option<u64>,
    pub session_requests: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Account {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    /// Empty is the usual one of its kind.
    pub base_url: String,
    pub key: Option<Secret>,
    /// Where it answers this key, if the provider says so. Copilot has an address for each plan.
    pub endpoint: Option<String>,
    /// What it listed last.
    pub models: Vec<Listed>,
}

/// A model, and what a session has to know of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Listed {
    #[serde(flatten)]
    pub shown: Model,
    /// The API that has it, where a provider has several.
    pub api: Option<Api>,
    /// The longest answer it gives.
    pub output_tokens: Option<u64>,
    /// The user does not get to choose it. Copilot may pick it on its own.
    #[serde(default)]
    pub is_hidden: bool,
}

/// The file in the data directory of a project.
pub(crate) fn file(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

pub(crate) fn is_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == FILE)
}

pub(crate) fn load(path: &Path) -> Result<Option<Accounts>> {
    let text = vault::open(path).context("Cannot open the providers of this project")?;
    text.map(|text| {
        // The reason could quote a key.
        serde_json::from_slice(&text)
            .map_err(|_| anyhow::anyhow!("The providers of this project are not valid"))
    })
    .transpose()
}

pub(crate) fn save(path: &Path, accounts: &Accounts) -> Result<()> {
    vault::save(path, &serde_json::to_vec(accounts)?)
        .context("Cannot save the providers of this project")
}

/// The settings of a session of this role.
pub(crate) fn config_of(path: &Path, role: Role) -> Result<Config> {
    let accounts = saved(path)?;
    let own = accounts.supervisor.as_ref();
    let choice = own
        .filter(|_| role == Role::Supervisor)
        .or(accounts.executor.as_ref())
        .context("Choose a model in Settings first")?;
    accounts.config(choice, path)
}

/// The settings of a session that goes on with this model.
pub(crate) fn config_for(path: &Path, choice: &ModelChoice) -> Result<Config> {
    saved(path)?.config(choice, path)
}

fn saved(path: &Path) -> Result<Accounts> {
    load(path)?.context("This project has no providers")
}

impl Accounts {
    pub(crate) fn account(&self, id: &str) -> Option<&Account> {
        self.providers.iter().find(|account| account.id == id)
    }

    pub(crate) fn config(&self, choice: &ModelChoice, file: &Path) -> Result<Config> {
        let id = choice.provider.as_deref().unwrap_or_default();
        let account = self
            .account(id)
            .with_context(|| format!("The provider of {} is gone", choice.model))?;
        let mut config = account.config(choice)?;
        config.session_minutes = self.session_minutes;
        config.session_tokens = self.session_tokens;
        config.session_requests = self.session_requests;
        let file = file.to_path_buf();
        config.access.others = Some(Others(Arc::new(move |choice| config_for(&file, choice))));
        Ok(config)
    }
}

impl Account {
    /// The settings for one of its models. What the file of the user says about sessions applies here
    /// too. What it says about its own server applies to that server only.
    pub(crate) fn config(&self, choice: &ModelChoice) -> Result<Config> {
        let base_url = match self.base_url.trim() {
            "" => self
                .endpoint
                .as_deref()
                .or(usual_url(self.kind))
                .context("The server has no address")?,
            url => url,
        };
        let host = host()?;
        let is_same = |host: &Config| {
            self.kind == ProviderKind::Server && same_server(&host.base_url, base_url)
        };
        let mut config = match host {
            Some(host) if is_same(&host) => host,
            Some(host) => Config {
                context_tokens: None,
                max_output_tokens: None,
                temperature: None,
                ..host
            },
            None => Config::new(base_url, &choice.model)?,
        };
        let listed = self
            .models
            .iter()
            .find(|listed| listed.shown.id == choice.model);
        config.base_url = base_url.to_owned();
        config.model.clone_from(&choice.model);
        config.reasoning_effort = choice.reasoning_effort;
        config.supervisor = None;
        config.api_key_file = None;
        config.max_output_tokens = config
            .max_output_tokens
            .or(listed.and_then(|listed| listed.output_tokens));
        config.access = Access {
            id: Some(self.id.clone()),
            kind: self.kind,
            api: listed
                .and_then(|listed| listed.api)
                .unwrap_or_else(|| usual_api(self.kind, &choice.model)),
            key: self.key.clone(),
            others: None,
            apis: self
                .models
                .iter()
                .filter_map(|listed| Some((listed.shown.id.clone(), listed.api?)))
                .collect(),
            session: None,
        };
        Ok(config)
    }
}

/// The settings that the user keeps for every project.
pub(crate) fn host_file() -> Result<Option<PathBuf>> {
    // A test must not touch the settings of whoever runs it.
    if cfg!(test) {
        return Ok(None);
    }

    agent::host_config_path().map(Some)
}

fn host() -> Result<Option<Config>> {
    match host_file()? {
        Some(path) if path.try_exists()? => Config::load(&path).map(Some),
        _ => Ok(None),
    }
}

pub(crate) fn usual_url(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::Server => None,
        ProviderKind::GithubCopilot => Some("https://api.githubcopilot.com"),
        ProviderKind::Anthropic => Some("https://api.anthropic.com"),
        ProviderKind::Openai => Some("https://api.openai.com"),
    }
}

/// The API of a model that the provider said nothing about.
fn usual_api(kind: ProviderKind, model: &str) -> Api {
    match kind {
        ProviderKind::Server => Api::Chat,
        ProviderKind::Anthropic => Api::Messages,
        ProviderKind::Openai => Api::Responses,
        ProviderKind::GithubCopilot => Api::of_copilot(model),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(provider: &str, model: &str) -> ModelChoice {
        ModelChoice {
            provider: Some(provider.into()),
            model: model.into(),
            reasoning_effort: None,
        }
    }

    #[test]
    fn each_role_gets_the_provider_of_its_model() {
        let account = |id: &str, kind, key: Option<&str>| Account {
            id: id.into(),
            kind,
            key: key.map(|key| Secret(key.into())),
            ..Account::default()
        };
        let mut local = account("local", ProviderKind::Server, None);
        local.base_url = "http://127.0.0.1:1234/v1".into();
        let mut copilot = account("hub", ProviderKind::GithubCopilot, Some("fixture-token"));
        copilot.models = vec![Listed {
            shown: Model {
                id: "claude".into(),
                ..Model::default()
            },
            api: Some(Api::Messages),
            output_tokens: Some(64_000),
            is_hidden: false,
        }];
        let accounts = Accounts {
            providers: vec![local, copilot],
            executor: Some(choice("local", "qwen")),
            supervisor: Some(choice("hub", "claude")),
            session_minutes: Some(30),
            ..Accounts::default()
        };
        let directory = tempfile::tempdir().unwrap();
        let path = file(directory.path());
        assert!(is_file(&path) && !is_file(Path::new("/nano.toml")));
        assert_eq!(load(&path).unwrap(), None);
        save(&path, &accounts).unwrap();
        assert_eq!(load(&path).unwrap(), Some(accounts));

        let executor = config_of(&path, Role::Executor).unwrap();
        assert_eq!(executor.model, "qwen");
        assert_eq!(executor.access.api, Api::Chat);
        assert_eq!(executor.session_minutes, Some(30));
        assert!(executor.authorization().unwrap().is_none());
        let supervisor = config_of(&path, Role::Supervisor).unwrap();
        assert_eq!(supervisor.base_url, "https://api.githubcopilot.com");
        assert_eq!(supervisor.access.api, Api::Messages);
        assert_eq!(supervisor.max_output_tokens, Some(64_000));
        assert!(supervisor.authorization().unwrap().is_some());
        assert!(!format!("{supervisor:?}").contains("fixture-token"));

        let other = config_for(&path, &choice("hub", "gpt-9")).unwrap();
        assert_eq!(other.access.api, Api::Responses);
        assert!(config_for(&path, &choice("gone", "gpt-9")).is_err());
    }

    #[test]
    fn copilot_is_asked_where_it_answers_the_account() {
        let address = |base_url: &str, endpoint: Option<&str>| {
            let account = Account {
                kind: ProviderKind::GithubCopilot,
                base_url: base_url.into(),
                endpoint: endpoint.map(str::to_owned),
                ..Account::default()
            };
            account.config(&choice("hub", "gpt-9")).unwrap().base_url
        };
        let business = "https://api.business.githubcopilot.com";
        assert_eq!(address("", None), "https://api.githubcopilot.com");
        assert_eq!(address("", Some(business)), business);
        let own = "http://127.0.0.1:9000";
        assert_eq!(address(own, Some(business)), own);
    }

    #[test]
    fn copilot_has_older_models_on_chat_completions() {
        for (model, api) in [
            ("gpt-5.4", Api::Responses),
            ("gpt-12", Api::Responses),
            ("gpt-5-mini", Api::Chat),
            ("gpt-4o", Api::Chat),
            ("gemini-3-pro", Api::Chat),
        ] {
            assert_eq!(usual_api(ProviderKind::GithubCopilot, model), api);
        }
    }
}
