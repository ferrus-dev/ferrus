//! The models that a provider has for Nano.

use super::{Models, github};
use crate::nano::{
    accounts::{Account, Listed},
    config::Api,
    provider::ModelChoice,
    providers::client::{
        auto::AUTO,
        transport::{USER_AGENT, copilot_headers},
    },
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Model, ProviderKind, REASONING_LEVELS};
use reqwest::header::AUTHORIZATION;
use serde::{Deserialize, de::DeserializeOwned};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(10);
const ANSWER_BYTES: usize = 8 * 1024 * 1024;
const ANTHROPIC_VERSION: &str = "2026-10-21";

/// What a provider has for an account.
#[derive(Debug, PartialEq)]
pub(super) struct Catalog {
    pub models: Models,
    /// Where it answers the account, if that is not the usual address.
    pub endpoint: Option<String>,
}

pub(super) async fn list(account: &Account) -> Result<Catalog> {
    let key = account
        .key
        .as_ref()
        .filter(|_| account.kind == ProviderKind::GithubCopilot && account.base_url.is_empty());
    let Some(key) = key else {
        let models = ask(account).await?;
        return Ok(Catalog {
            models,
            endpoint: None,
        });
    };

    let named = github::copilot_endpoint(key).await;
    if let Err(error) = &named {
        tracing::warn!(%error, "GitHub did not say where Copilot answers this account");
    }
    of_plan(account, named.ok(), async |account| ask(&account).await).await
}

/// The models that Copilot has at the address of the plan, which can be others than at the usual one.
async fn of_plan(
    account: &Account,
    named: Option<String>,
    ask: impl AsyncFn(Account) -> Result<Models>,
) -> Result<Catalog> {
    let at = |endpoint: Option<String>| Account {
        endpoint,
        ..account.clone()
    };
    let usual = async || {
        let models = ask(at(None)).await?;
        anyhow::Ok(Catalog {
            models,
            endpoint: None,
        })
    };
    // Copilot may answer when GitHub does not.
    let Some(endpoint) = named.or_else(|| account.endpoint.clone()) else {
        return usual().await;
    };

    let has_answered = account.endpoint.as_ref() == Some(&endpoint);
    match ask(at(Some(endpoint.clone()))).await {
        Ok(models) => Ok(Catalog {
            models,
            endpoint: Some(endpoint),
        }),
        // It will answer again. The usual address could have fewer models.
        Err(problem) if has_answered => Err(problem),
        // GitHub has named the address of another plan before. The usual one is for all of them.
        Err(problem) => usual().await.map_err(|_| problem),
    }
}

async fn ask(account: &Account) -> Result<Models> {
    let config = account.config(&ModelChoice {
        provider: None,
        model: "-".into(),
        reasoning_effort: None,
    })?;
    let (mut url, _) = config.validate()?;
    url.set_path(match account.kind {
        ProviderKind::GithubCopilot => "/models",
        _ => "/v1/models",
    });
    if account.kind == ProviderKind::Anthropic {
        url.set_query(Some("limit=1000"));
    }

    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(PATIENCE)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut request = client.get(url);
    match account.kind {
        ProviderKind::GithubCopilot => {
            for (name, value) in copilot_headers() {
                request = request.header(name, value);
            }
        }
        ProviderKind::Anthropic => {
            request = request.header("anthropic-version", ANTHROPIC_VERSION);
        }
        ProviderKind::Server | ProviderKind::Openai => {}
    }
    let key = config.authorization()?;
    let has_key = key.is_some();
    if let Some(key) = key {
        request = request.header(AUTHORIZATION, key);
    }

    let who = match account.kind {
        ProviderKind::Server => config.base_url.as_str(),
        kind => kind.name(),
    };
    let unreachable = |_| anyhow::anyhow!("No answer from {who}");
    let mut response = request.send().await.map_err(unreachable)?;
    let status = response.status();
    ensure!(
        !matches!(status.as_u16(), 401 | 403),
        "{}",
        match (account.kind, has_key) {
            (ProviderKind::GithubCopilot, _) =>
                "GitHub did not let Ferrus use Copilot. Connect the account again, and check that it has a subscription. A company can also have turned off Copilot CLI, which Ferrus needs.".into(),
            (_, true) => format!("{who} did not accept the API key"),
            (_, false) => format!("{who} asks for an API key"),
        }
    );
    ensure!(status.is_success(), "{who} answered {status}");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        ensure!(
            body.len() + chunk.len() <= ANSWER_BYTES,
            "The list of models is too long"
        );
        body.extend_from_slice(&chunk);
    }

    match account.kind {
        ProviderKind::Server => of_server(&body),
        ProviderKind::GithubCopilot => of_copilot(&body),
        ProviderKind::Anthropic => of_anthropic(&body),
        ProviderKind::Openai => of_openai(&body),
    }
}

/// What each model of the list says, without those that say something else.
fn entries<T: DeserializeOwned>(body: &[u8]) -> Result<Vec<T>> {
    #[derive(Deserialize)]
    struct List {
        data: Vec<serde_json::Value>,
    }

    let list: List =
        serde_json::from_slice(body).context("The provider did not answer with a model list")?;
    let entries = list.data.into_iter();
    Ok(entries
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

fn listed(id: String) -> Listed {
    Listed {
        shown: Model {
            id,
            ..Model::default()
        },
        ..Listed::default()
    }
}

#[derive(Deserialize)]
struct Named {
    id: String,
}

fn of_server(body: &[u8]) -> Result<Models> {
    let mut ids: Vec<String> = entries::<Named>(body)?
        .into_iter()
        .map(|model| model.id)
        // Embedding models cannot chat.
        .filter(|id| !id.to_lowercase().contains("embed"))
        .collect();
    ids.sort_by_key(|id| id.to_lowercase());
    ids.dedup();
    Ok(ids.into_iter().map(listed).collect())
}

/// It lists everything that it has, by the ID alone.
fn of_openai(body: &[u8]) -> Result<Models> {
    const OTHERS: [&str; 11] = [
        "audio",
        "realtime",
        "image",
        "tts",
        "transcribe",
        "embed",
        "instruct",
        "search",
        "moderation",
        "live",
        "whisper",
    ];
    let is_chat = |id: &str| {
        let is_o = id
            .strip_prefix('o')
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        (is_o
            || ["gpt-", "chatgpt-", "codex-"]
                .iter()
                .any(|name| id.starts_with(name)))
            && !OTHERS.iter().any(|other| id.contains(other))
    };
    let mut ids: Vec<String> = entries::<Named>(body)?
        .into_iter()
        .map(|model| model.id)
        .filter(|id| is_chat(id))
        .collect();
    // The newest generation first.
    ids.sort_by(|a, b| b.cmp(a));
    ids.dedup();
    Ok(ids.into_iter().map(listed).collect())
}

fn of_anthropic(body: &[u8]) -> Result<Models> {
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        display_name: Option<String>,
        max_tokens: Option<u64>,
        capabilities: Option<Capabilities>,
    }

    #[derive(Deserialize)]
    struct Capabilities {
        effort: Option<serde_json::Map<String, serde_json::Value>>,
        thinking: Option<Thinking>,
    }

    #[derive(Deserialize)]
    struct Thinking {
        types: Option<serde_json::Map<String, serde_json::Value>>,
    }

    let supports = |of: Option<&serde_json::Map<String, serde_json::Value>>, name: &str| {
        of.and_then(|of| of.get(name)?.get("supported")?.as_bool()) == Some(true)
    };
    let model = |entry: Entry| {
        let levels = entry.capabilities.map(|can| {
            let types = can.thinking.as_ref().and_then(|can| can.types.as_ref());
            let has = |level: &&&str| match **level {
                "none" => supports(types, "disabled"),
                level => supports(can.effort.as_ref(), level),
            };
            let levels = REASONING_LEVELS.iter().filter(has);
            levels.map(|level| (*level).to_owned()).collect()
        });
        Listed {
            shown: Model {
                id: entry.id,
                name: entry.display_name,
                levels,
            },
            api: Some(Api::Messages),
            output_tokens: entry.max_tokens.filter(|most| *most > 0),
            is_hidden: false,
        }
    };
    // They come with the newest first.
    Ok(entries(body)?.into_iter().map(model).collect())
}

fn of_copilot(body: &[u8]) -> Result<Models> {
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        name: Option<String>,
        #[serde(default)]
        model_picker_enabled: bool,
        supported_endpoints: Option<Vec<String>>,
        policy: Option<Policy>,
        /// Copilot may pick it on its own. Older answers say so with a discount.
        #[serde(default)]
        auto: bool,
        #[serde(default)]
        billing: Billing,
        #[serde(default)]
        capabilities: Capabilities,
    }

    #[derive(Deserialize)]
    struct Policy {
        state: Option<String>,
    }

    #[derive(Default, Deserialize)]
    struct Billing {
        auto_discount: Option<f64>,
        token_prices: Option<Prices>,
    }

    #[derive(Deserialize)]
    struct Prices {
        #[serde(default)]
        batch_size: f64,
    }

    #[derive(Default, Deserialize)]
    struct Capabilities {
        #[serde(rename = "type")]
        kind: Option<String>,
        limits: Option<Limits>,
        #[serde(default)]
        supports: Supports,
    }

    #[derive(Deserialize)]
    struct Limits {
        max_output_tokens: Option<u64>,
    }

    #[derive(Default, Deserialize)]
    struct Supports {
        #[serde(default)]
        tool_calls: bool,
        reasoning_effort: Option<Vec<String>>,
    }

    impl Entry {
        fn has_state(&self, state: &str) -> bool {
            let policy = self.policy.as_ref();
            policy.and_then(|policy| policy.state.as_deref()) == Some(state)
        }

        fn is_usable(&self) -> bool {
            let kind = self.capabilities.kind.as_deref();
            self.capabilities.supports.tool_calls
                && kind.is_none_or(|kind| kind == "chat")
                && !self.has_state("disabled")
        }

        /// Some plans let Copilot alone pick a model, and it lists all of them as not to be chosen. The
        /// ones without a price still answer when they are asked, and so do those that the user turned on.
        fn answers_anyway(&self) -> bool {
            let prices = self.billing.token_prices.as_ref();
            let has_price = prices.is_some_and(|prices| prices.batch_size > 0.0);
            let endpoints = self.supported_endpoints.as_deref().unwrap_or_default();
            let is_new = endpoints.iter().any(|endpoint| endpoint == "/responses");
            self.has_state("enabled") || !has_price && !is_new
        }
    }

    let entries = entries::<Entry>(body)?;
    let count = entries.len();
    let entries: Vec<_> = entries.into_iter().filter(Entry::is_usable).collect();
    let has_picker = entries.iter().any(|entry| entry.model_picker_enabled);
    let pool = entries
        .iter()
        .filter(|entry| entry.auto || entry.billing.auto_discount.is_some());
    let limits: Vec<_> = pool
        .map(|entry| entry.capabilities.limits.as_ref()?.max_output_tokens)
        .collect();
    let auto = (!limits.is_empty()).then(|| Listed {
        shown: Model {
            id: AUTO.into(),
            name: Some("Auto".into()),
            levels: Some(Vec::new()),
        },
        // Any of them may answer.
        output_tokens: limits.into_iter().flatten().filter(|most| *most > 0).min(),
        ..Listed::default()
    });
    let model = |entry: Entry| {
        let is_shown = if has_picker {
            entry.model_picker_enabled
        } else {
            entry.answers_anyway()
        };
        let endpoints = entry.supported_endpoints.unwrap_or_default();
        let api = [
            ("/v1/messages", Api::Messages),
            ("/responses", Api::Responses),
            ("/chat/completions", Api::Chat),
        ];
        let api = api
            .into_iter()
            .find(|(path, _)| endpoints.iter().any(|endpoint| endpoint == path));
        let levels = entry.capabilities.supports.reasoning_effort.map(|has| {
            let levels = REASONING_LEVELS.iter();
            let levels = levels.filter(|level| has.iter().any(|own| own == *level));
            levels.map(|level| (*level).to_owned()).collect()
        });
        Listed {
            shown: Model {
                name: entry.name.filter(|name| *name != entry.id),
                id: entry.id,
                // A model that says nothing about it does not reason on demand.
                levels: levels.or(Some(Vec::new())),
            },
            api: api.map(|(_, api)| api),
            output_tokens: entry
                .capabilities
                .limits
                .and_then(|limits| limits.max_output_tokens)
                .filter(|most| *most > 0),
            is_hidden: !is_shown,
        }
    };
    let mut models: Models = entries.into_iter().map(model).collect();
    let name = |listed: &Listed| {
        let name = listed.shown.name.as_ref().unwrap_or(&listed.shown.id);
        name.to_lowercase()
    };
    models.sort_by_key(name);
    models.dedup_by(|a, b| a.shown.id == b.shown.id);
    models.splice(0..0, auto);
    ensure!(
        models.iter().any(|listed| !listed.is_hidden),
        "GitHub lists {count} models, and none that this account may use. See github.com/settings/copilot."
    );
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(models: &Models) -> Vec<&str> {
        let shown = models.iter().filter(|listed| !listed.is_hidden);
        shown.map(|listed| listed.shown.id.as_str()).collect()
    }

    fn body(data: serde_json::Value) -> Vec<u8> {
        json!({ "object": "list", "data": data })
            .to_string()
            .into_bytes()
    }

    #[test]
    fn only_models_that_chat_are_listed() {
        let named = |ids: &[&str]| body(ids.iter().map(|id| json!({ "id": id })).collect());
        let server = of_server(&named(&["b", "text-embedding-3", "A", "b"])).unwrap();
        assert_eq!(ids(&server), ["A", "b"]);
        let openai = of_openai(&named(&[
            "gpt-5.4",
            "gpt-image-2",
            "o4-mini",
            "omni-moderation-latest",
            "whisper-1",
            "gpt-5.4-codex",
            "gpt-realtime",
            "text-embedding-3-large",
        ]))
        .unwrap();
        assert_eq!(ids(&openai), ["o4-mini", "gpt-5.4-codex", "gpt-5.4"]);
        assert!(of_server(b"<html>").is_err());
    }

    #[test]
    fn claude_says_how_much_it_can_think() {
        let yes = json!({ "supported": true });
        let no = json!({ "supported": false });
        let models = of_anthropic(&body(json!([
            {
                "id": "claude-x", "display_name": "Claude X", "max_tokens": 64000,
                "capabilities": {
                    "effort": { "supported": true, "low": yes, "high": yes, "max": no, "xhigh": null },
                    "thinking": { "supported": true, "types": { "disabled": yes } },
                },
            },
            { "id": "claude-y", "display_name": "Claude Y", "capabilities": null, "max_tokens": null },
        ])))
        .unwrap();
        assert_eq!(ids(&models), ["claude-x", "claude-y"]);
        let levels = models[0].shown.levels.as_deref().unwrap();
        assert_eq!(levels, ["none", "low", "high"]);
        assert_eq!(models[0].output_tokens, Some(64_000));
        assert_eq!(models[1].shown.levels, None);
        assert_eq!(models[1].api, Some(Api::Messages));
    }

    #[test]
    fn copilot_says_which_api_has_a_model() {
        let model = |id: &str, endpoints: serde_json::Value, more: serde_json::Value| {
            let mut model = json!({
                "id": id, "name": id.to_uppercase(), "version": id, "model_picker_enabled": true,
                "supported_endpoints": endpoints,
                "capabilities": {
                    "type": "chat", "family": id,
                    "limits": { "max_output_tokens": 32000, "max_prompt_tokens": 128000 },
                    "supports": { "tool_calls": true, "reasoning_effort": ["low", "high", "other"] },
                },
            });
            for (key, value) in more.as_object().unwrap() {
                model[key] = value.clone();
            }
            model
        };
        let all = json!(["/chat/completions", "/v1/messages"]);
        let models = of_copilot(&body(json!([
            model("gpt", json!(["/responses", "ws:/responses"]), json!({})),
            model("claude", all, json!({})),
            model("gemini", json!(["/chat/completions"]), json!({})),
            model("old", json!(null), json!({ "policy": { "state": "enabled" } })),
            model("off", json!(null), json!({ "policy": { "state": "disabled" } })),
            model("hidden", json!(null), json!({ "model_picker_enabled": false })),
            { "id": "of another shape" },
        ])))
        .unwrap();
        assert_eq!(ids(&models), ["claude", "gemini", "gpt", "old"]);
        assert!(models.iter().any(|listed| listed.shown.id == "hidden"));
        let shown = models.iter().filter(|listed| !listed.is_hidden);
        let apis: Vec<_> = shown.map(|listed| listed.api).collect();
        let [messages, chat, responses] = [Api::Messages, Api::Chat, Api::Responses].map(Some);
        assert_eq!(apis, [messages, chat, responses, None]);
        assert_eq!(models[0].shown.name.as_deref(), Some("CLAUDE"));
        assert_eq!(models[0].shown.levels.as_deref().unwrap(), ["low", "high"]);
    }

    #[tokio::test]
    async fn copilot_is_asked_at_the_address_of_the_plan() {
        const BUSINESS: &str = "https://api.business.githubcopilot.com";
        let list = async |known: Option<&str>, named: Option<&str>, answering: &[Option<&str>]| {
            let account = Account {
                kind: ProviderKind::GithubCopilot,
                endpoint: known.map(str::to_owned),
                ..Account::default()
            };
            let ask = async |account: Account| {
                let endpoint = account.endpoint.as_deref();
                ensure!(answering.contains(&endpoint), "{endpoint:?} refuses");
                Ok(vec![listed(endpoint.unwrap_or("usual").into())])
            };
            let catalog = of_plan(&account, named.map(str::to_owned), ask).await;
            catalog
                .map(|catalog| (ids(&catalog.models).join(" "), catalog.endpoint))
                .map_err(|error| error.to_string())
        };
        let business = Ok((BUSINESS.to_owned(), Some(BUSINESS.to_owned())));
        let usual = Ok(("usual".to_owned(), None));
        let refusal = Err(format!("{:?} refuses", Some(BUSINESS)));
        let all = [None, Some(BUSINESS)];

        assert_eq!(list(None, Some(BUSINESS), &all).await, business);
        // GitHub does not answer.
        assert_eq!(list(Some(BUSINESS), None, &all).await, business);
        assert_eq!(list(None, None, &all).await, usual);
        // The address of the plan does not answer.
        assert_eq!(list(None, Some(BUSINESS), &[None]).await, usual);
        assert_eq!(list(None, Some(BUSINESS), &[]).await, refusal);
        let known = list(Some(BUSINESS), Some(BUSINESS), &[None]).await;
        assert_eq!(known, refusal);
    }

    #[test]
    fn copilot_has_models_for_a_plan_that_may_not_choose() {
        let model = |id: &str, more: serde_json::Value| {
            let mut model = json!({
                "id": id, "name": id, "model_picker_enabled": false,
                "supported_endpoints": ["/chat/completions"],
                "capabilities": {
                    "type": "chat", "limits": { "max_output_tokens": 16000 },
                    "supports": { "tool_calls": true },
                },
            });
            for (key, value) in more.as_object().unwrap() {
                model[key] = value.clone();
            }
            model
        };
        let price = |batch: u64| json!({ "token_prices": { "batch_size": batch } });
        let responses = json!(["/responses", "ws:/responses"]);
        let all = [
            model("free", json!({ "billing": price(0) })),
            model(
                "turned-on",
                json!({ "billing": price(1000), "policy": { "state": "enabled" } }),
            ),
            model("turned-off", json!({ "policy": { "state": "disabled" } })),
            model("priced", json!({ "billing": price(1000) })),
            model("new", json!({ "supported_endpoints": responses })),
            model(
                "picked",
                json!({
                    "supported_endpoints": responses, "auto": true, "billing": price(1000),
                    "capabilities": {
                        "limits": { "max_output_tokens": 8000 }, "supports": { "tool_calls": true },
                    },
                }),
            ),
        ];
        let models = of_copilot(&body(json!(all))).unwrap();
        assert_eq!(ids(&models), ["auto", "free", "turned-on"]);
        assert_eq!(models[0].shown.name.as_deref(), Some("Auto"));
        assert_eq!(models[0].output_tokens, Some(8000));
        // It is known for when Copilot picks it.
        let picked = models.iter().find(|listed| listed.shown.id == "picked");
        assert_eq!(picked.unwrap().api, Some(Api::Responses));

        let none = of_copilot(&body(json!([all[2], all[3]]))).unwrap_err();
        let none = none.to_string();
        assert!(none.starts_with("GitHub lists 2 models"), "{none}");
        // Who may choose sees what GitHub lets them choose.
        let own = model("own", json!({ "model_picker_enabled": true }));
        let models = of_copilot(&body(json!([all[0], own]))).unwrap();
        assert_eq!(ids(&models), ["own"]);
    }
}
