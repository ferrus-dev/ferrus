//! The lists that choose a model and how much it reasons, for the settings and the chat.

use ferrus::bridge::{
    ModelChoice, ModelSettings, Provider, ProviderKind, REASONING_LEVELS, USER_SERVER,
};
use gpui::{
    AnyElement, AppContext, Context, Entity, Pixels, SharedString, Window, div, prelude::*, px,
};
use gpui_component::{
    IndexPath,
    searchable_list::{SearchableListItem, SearchableVec},
    select::{SelectGroup, SelectState},
};

/// The model reasons as much as it does unasked.
pub const DEFAULT_LEVEL: &str = "default";
/// Before a reasoning level, which says little alone.
pub const REASONING: &str = "Reasoning: ";
/// Between a provider and its model.
pub const ORIGIN_GAP: Pixels = px(6.);

/// The models of each provider under its name.
pub type ModelList = SelectState<SearchableVec<SelectGroup<Row>>>;
pub type LevelList = SelectState<Vec<SharedString>>;

/// A row of the list of models.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub choice: Choice,
    title: SharedString,
    /// The name of its provider, where there are several: the closed list has no groups that say it.
    origin: Option<SharedString>,
    /// What a search finds it by, in lower case.
    words: String,
}

/// What a row stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The Supervisor has no model of its own.
    Shared,
    Model {
        provider: String,
        id: String,
    },
    /// The list of this provider does not have it: the user enters its ID.
    Another {
        provider: String,
    },
}

impl Row {
    fn new(choice: Choice, title: &str, words: &[&str]) -> Self {
        Self {
            choice,
            title: title.to_owned().into(),
            origin: None,
            words: words.join(" ").to_lowercase(),
        }
    }
}

impl SearchableListItem for Row {
    type Value = Choice;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn display_title(&self) -> Option<AnyElement> {
        let origin = self.origin.clone()?;
        // Where both do not fit, the provider ends early.
        let title = div()
            .flex()
            .min_w_0()
            .gap(ORIGIN_GAP)
            .child(div().min_w_0().truncate().opacity(0.6).child(origin))
            .child(div().flex_none().child(self.title.clone()));
        Some(title.into_any_element())
    }

    fn value(&self) -> &Self::Value {
        &self.choice
    }

    fn matches(&self, query: &str) -> bool {
        // The way out of a search that finds nothing stays in the list.
        matches!(self.choice, Choice::Another { .. }) || self.words.contains(&query.to_lowercase())
    }
}

/// The provider of a choice. A chat that began before the project had any has the server of the user.
pub fn home(choice: &ModelChoice) -> &str {
    match choice.provider.as_str() {
        "" => USER_SERVER,
        id => id,
    }
}

/// The models of all providers, with the one in use always among them. A list can be left for an ID
/// that it does not have when `can_enter`.
pub fn groups(
    providers: &[Provider],
    used: Option<&ModelChoice>,
    can_enter: bool,
) -> Vec<SelectGroup<Row>> {
    let row = |provider: &Provider, id: &str, name: Option<&str>| {
        let choice = Choice::Model {
            provider: provider.id.clone(),
            id: id.to_owned(),
        };
        let title = name.unwrap_or(id);
        Row {
            origin: (providers.len() > 1).then(|| provider.name.clone().into()),
            ..Row::new(choice, title, &[title, id, &provider.name])
        }
    };
    let group = |provider: &Provider| {
        let used = used.filter(|used| home(used) == provider.id && !used.model.is_empty());
        let unlisted = used.filter(|used| find(provider, &used.model).is_none());
        // Only some lists have everything that a user may choose.
        let is_whole = !provider.models.is_empty()
            && matches!(
                provider.kind,
                ProviderKind::GithubCopilot | ProviderKind::Anthropic
            );
        let another = (can_enter && !is_whole).then(|| {
            let choice = Choice::Another {
                provider: provider.id.clone(),
            };
            Row::new(choice, "Enter another ID...", &[])
        });
        SelectGroup::new(provider.name.clone())
            .items(unlisted.map(|used| row(provider, &used.model, None)))
            .items(
                provider
                    .models
                    .iter()
                    .map(|model| row(provider, &model.id, model.name.as_deref())),
            )
            .items(another)
    };
    let gone = used.filter(|used| {
        !used.model.is_empty() && providers.iter().all(|provider| provider.id != home(used))
    });
    let gone = gone.map(|used| {
        let provider = Provider {
            id: home(used).to_owned(),
            name: "Not in Settings any more".into(),
            ..Provider::default()
        };
        let row = row(&provider, &used.model, None);
        SelectGroup::new(provider.name).item(row)
    });
    gone.into_iter()
        .chain(providers.iter().map(group))
        // A title without anything under it is not shown anyway.
        .filter(|group| !group.items.is_empty())
        .collect()
}

/// What the Supervisor has without a model of its own.
pub fn shared() -> SelectGroup<Row> {
    let title = "Same as the Executor";
    SelectGroup::new("Default").item(Row::new(Choice::Shared, title, &[title]))
}

fn find<'a>(provider: &'a Provider, id: &str) -> Option<&'a ferrus::bridge::Model> {
    provider.models.iter().find(|model| model.id == id)
}

/// What the provider calls a model.
pub fn name(settings: Option<&ModelSettings>, choice: &ModelChoice) -> String {
    let provider = settings.and_then(|settings| settings.provider(home(choice)));
    let model = provider.and_then(|provider| find(provider, &choice.model));
    let name = model.and_then(|model| model.name.clone());
    name.unwrap_or_else(|| choice.model.clone())
}

/// The name of its provider, if there are others.
pub fn origin(settings: Option<&ModelSettings>, choice: &ModelChoice) -> Option<String> {
    let settings = settings.filter(|settings| settings.providers.len() > 1)?;
    settings
        .provider(home(choice))
        .map(|provider| provider.name.clone())
}

/// How much a model can reason, or everything if its provider does not say.
pub fn levels(providers: &[Provider], choice: &ModelChoice) -> Vec<String> {
    let provider = providers
        .iter()
        .find(|provider| provider.id == home(choice));
    let model = provider.and_then(|provider| find(provider, &choice.model));
    let levels = model.and_then(|model| model.levels.clone());
    levels.unwrap_or_else(|| REASONING_LEVELS.map(str::to_owned).into())
}

pub fn model_list<V>(window: &mut Window, cx: &mut Context<V>) -> Entity<ModelList> {
    cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true))
}

pub fn level_list<V>(window: &mut Window, cx: &mut Context<V>) -> Entity<LevelList> {
    let levels = vec![DEFAULT_LEVEL.into()];
    cx.new(|cx| SelectState::new(levels, Some(IndexPath::default()), window, cx))
}

pub fn show_groups<V>(
    list: &Entity<ModelList>,
    groups: Vec<SelectGroup<Row>>,
    chosen: &Choice,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    list.update(cx, |list, cx| {
        list.set_items(SearchableVec::new(groups), window, cx);
        list.set_selected_value(chosen, window, cx);
    });
}

/// Offer these levels, and the one in use whatever they are.
pub fn show_levels<V>(
    list: &Entity<LevelList>,
    levels: &[String],
    used: Option<&str>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let unlisted = used.filter(|used| levels.iter().all(|level| level != used));
    let rows = std::iter::once(DEFAULT_LEVEL)
        .chain(unlisted)
        .chain(levels.iter().map(String::as_str))
        .map(|level| SharedString::from(level.to_owned()))
        .collect();
    let used = SharedString::from(used.unwrap_or(DEFAULT_LEVEL).to_owned());
    list.update(cx, |list, cx| {
        list.set_items(rows, window, cx);
        list.set_selected_value(&used, window, cx);
    });
}

/// The level that a row of the list stands for.
pub fn level(row: Option<&SharedString>) -> Option<String> {
    row.filter(|row| *row != DEFAULT_LEVEL)
        .map(|row| row.to_string())
}

/// A choice in words, for a conversation that is over.
pub fn describe(settings: Option<&ModelSettings>, choice: &ModelChoice) -> String {
    let model = name(settings, choice);
    match &choice.reasoning_effort {
        Some(level) => format!("{model}, reasoning {level}"),
        None => model,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::Model;

    fn provider(id: &str, kind: ProviderKind, models: &[(&str, Option<&str>)]) -> Provider {
        let model = |(id, name): &(&str, Option<&str>)| Model {
            id: (*id).into(),
            name: name.map(str::to_owned),
            levels: name.map(|_| vec!["low".into()]),
        };
        Provider {
            id: id.into(),
            kind,
            name: id.to_uppercase(),
            models: models.iter().map(model).collect(),
            ..Provider::default()
        }
    }

    fn choice(provider: &str, model: &str) -> ModelChoice {
        ModelChoice {
            provider: provider.into(),
            model: model.into(),
            reasoning_effort: None,
        }
    }

    fn titles(groups: &[SelectGroup<Row>]) -> Vec<(String, Vec<String>)> {
        let rows = |group: &SelectGroup<Row>| {
            let titles = group.items.iter().map(|row| row.title().to_string());
            (group.title.to_string(), titles.collect())
        };
        groups.iter().map(rows).collect()
    }

    #[test]
    fn models_are_grouped_by_provider_with_the_one_in_use() {
        let providers = [
            provider(USER_SERVER, ProviderKind::Server, &[("a", None)]),
            provider("hub", ProviderKind::GithubCopilot, &[("gpt", Some("GPT"))]),
            provider("new", ProviderKind::Anthropic, &[]),
        ];
        let shown =
            |used: &ModelChoice, can_enter| titles(&groups(&providers, Some(used), can_enter));
        let group = |title: &str, rows: &[&str]| {
            let rows: Vec<_> = rows.iter().map(|row| (*row).to_owned()).collect();
            (title.to_owned(), rows)
        };
        let another = "Enter another ID...";
        assert_eq!(
            shown(&choice("hub", "gpt"), true),
            [
                group("SERVER", &["a", another]),
                group("HUB", &["GPT"]),
                group("NEW", &[another]),
            ]
        );
        // What an older chat has is from the server of the user.
        assert_eq!(
            shown(&choice("", "b"), false),
            [group("SERVER", &["b", "a"]), group("HUB", &["GPT"])]
        );
        let gone = shown(&choice("gone", "c"), false);
        assert_eq!(gone[0], group("Not in Settings any more", &["c"]));
        assert_eq!(gone.len(), 3);
    }

    #[test]
    fn a_search_finds_a_model_by_its_names_and_its_provider() {
        let hub = provider(
            "hub",
            ProviderKind::GithubCopilot,
            &[("gpt-5", Some("Five"))],
        );
        let row = groups(&[hub], None, true).remove(0).items.remove(0);
        for query in ["five", "GPT", "hub", ""] {
            assert!(row.matches(query), "{query}");
        }
        assert!(!row.matches("claude"));
        let server = provider("server", ProviderKind::Server, &[]);
        let another = groups(&[server], None, true).remove(0).items.remove(0);
        assert!(another.matches("whatever"));
        assert!(shared().items[0].matches("same") && !shared().items[0].matches("gpt"));
    }

    #[test]
    fn a_model_has_the_levels_and_the_name_that_its_provider_says() {
        let providers = vec![
            provider(USER_SERVER, ProviderKind::Server, &[("a", None)]),
            provider("hub", ProviderKind::GithubCopilot, &[("gpt", Some("GPT"))]),
        ];
        assert_eq!(levels(&providers, &choice("hub", "gpt")), ["low"]);
        assert_eq!(levels(&providers, &choice("", "a")), REASONING_LEVELS);
        assert_eq!(level(Some(&DEFAULT_LEVEL.into())), None);
        assert_eq!(level(Some(&"high".into())).as_deref(), Some("high"));

        let settings = ModelSettings {
            providers,
            ..ModelSettings::default()
        };
        let low = ModelChoice {
            reasoning_effort: Some("low".into()),
            ..choice("hub", "gpt")
        };
        assert_eq!(describe(Some(&settings), &low), "GPT, reasoning low");
        assert_eq!(describe(None, &choice("hub", "gpt")), "gpt");
        assert_eq!(origin(Some(&settings), &low).as_deref(), Some("HUB"));
        let alone = ModelSettings {
            providers: settings.providers[..1].to_vec(),
            ..ModelSettings::default()
        };
        assert_eq!(origin(Some(&alone), &choice("", "a")), None);
    }
}
