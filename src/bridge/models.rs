//! The providers of models, and which model each role uses.

use super::{ConversationKind, SuggestionSettings};
use serde::{Deserialize, Serialize};

pub const REASONING_LEVELS: [&str; 7] =
    ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The ID of the provider that stands for the server of `~/.ferrus/nano.toml`.
pub const USER_SERVER: &str = "server";

/// What a project has: its providers, the models of the roles, and the limits of a session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelSettings {
    pub providers: Vec<Provider>,
    #[serde(flatten)]
    pub roles: Roles,
    /// The model that writes ahead in the editor.
    pub suggestions: SuggestionSettings,
    /// Whether the project has settings of its own. Before that it has the server of
    /// `~/.ferrus/nano.toml`, if there is one.
    pub saved: bool,
}

impl ModelSettings {
    /// Whether a session can start.
    pub fn is_ready(&self) -> bool {
        !self.roles.executor.model.is_empty()
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|provider| provider.id == id)
    }
}

/// Which model does what, and how much a session may use.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Roles {
    /// For tasks and ordinary chats.
    pub executor: ModelChoice,
    /// For specifications, task drafts, and reviews. None is the same as the Executor.
    pub supervisor: Option<ModelChoice>,
    /// How many minutes a session may take, its waits for the user included. None is no limit.
    pub session_minutes: Option<u64>,
    /// How many tokens a session may use, input and output of all requests. None is no limit.
    pub session_tokens: Option<u64>,
    /// How many requests a session may make. None is no limit.
    pub session_requests: Option<u64>,
}

impl Roles {
    /// What a new conversation of this kind starts with.
    pub fn choice(&self, kind: ConversationKind) -> &ModelChoice {
        match &self.supervisor {
            Some(own) if kind.is_supervised() => own,
            _ => &self.executor,
        }
    }
}

/// A model, and how much it reasons.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelChoice {
    /// The ID of its [`Provider`]. Empty in a conversation that began before the project had any.
    pub provider: String,
    pub model: String,
    /// One of [`REASONING_LEVELS`], or the default of the model.
    pub reasoning_effort: Option<String>,
}

/// An account or a server that has models.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Provider {
    /// Empty for a new one.
    pub id: String,
    pub kind: ProviderKind,
    /// Empty takes one from the kind and the address.
    pub name: String,
    /// Empty is the usual one of its kind. A server has none.
    pub base_url: String,
    /// Where it answers this account, if the provider says so. Ignored when saving.
    pub endpoint: Option<String>,
    /// Whether there is an API key or a sign-in. It never comes back itself. Ignored when saving.
    pub has_key: bool,
    /// The models that it listed last. Ignored when saving.
    pub models: Vec<Model>,
    /// Why it did not list them now. Ignored when saving.
    pub problem: Option<String>,
}

/// What a provider is, which says how to talk to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Any server with the Chat Completions API of OpenAI, such as LM Studio, with or without a key.
    #[default]
    Server,
    /// The Copilot subscription of a GitHub account.
    GithubCopilot,
    Anthropic,
    Openai,
}

impl ProviderKind {
    pub const ALL: [Self; 4] = [
        Self::GithubCopilot,
        Self::Anthropic,
        Self::Openai,
        Self::Server,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Server => "Model server",
            Self::GithubCopilot => "GitHub Copilot",
            Self::Anthropic => "Anthropic",
            Self::Openai => "OpenAI",
        }
    }

    /// Whether it answers nobody without a key.
    pub fn needs_key(self) -> bool {
        self != Self::Server
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    /// What the provider calls it, if that is not the ID.
    pub name: Option<String>,
    /// How much it can reason, if the provider says so: some of [`REASONING_LEVELS`].
    pub levels: Option<Vec<String>>,
}

/// What saving a provider does with its key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyChange {
    /// Keep the saved key, unless the address is another one: a key is only for its own server.
    #[default]
    Keep,
    Set(Secret),
    Remove,
}

/// A credential on its way to the bridge. It stays out of debug output.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// What the user does in a browser to connect a GitHub account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    /// Where to enter the code.
    pub url: String,
    pub code: String,
}

/// Whether two addresses are the same model server, and so may share a key.
pub fn same_server(a: &str, b: &str) -> bool {
    let bare = |url: &str| url.trim().trim_end_matches('/').to_owned();
    bare(a) == bare(b)
}
