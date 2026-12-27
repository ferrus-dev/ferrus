//! The lists that choose a model and how much it reasons, for the settings and the chat.

use ferrus::bridge::{ModelChoice, REASONING_LEVELS};
use gpui::{AppContext, Context, Entity, SharedString, Window};
use gpui_component::{
    IndexPath,
    searchable_list::{SearchableListItem, SearchableVec},
    select::SelectState,
};

pub const SERVER_DEFAULT: &str = "server default";
/// Before a reasoning level, which says little alone.
pub const REASONING: &str = "Reasoning: ";

pub type ModelList = SelectState<SearchableVec<Row>>;
pub type LevelList = SelectState<Vec<SharedString>>;

/// A row of the list of models.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// The Supervisor has no model of its own.
    Shared,
    Listed(String),
    /// The list does not have it: the user enters its ID.
    Another,
}

impl SearchableListItem for Row {
    type Value = Self;

    fn title(&self) -> SharedString {
        match self {
            Self::Shared => "Same as the Executor".into(),
            Self::Listed(id) => id.clone().into(),
            Self::Another => "Enter another ID...".into(),
        }
    }

    fn value(&self) -> &Self::Value {
        self
    }

    fn matches(&self, query: &str) -> bool {
        // The way out of a search that finds nothing stays in the list.
        *self == Self::Another || self.title().to_lowercase().contains(&query.to_lowercase())
    }
}

/// The models of the server, with the one in use always among them.
pub fn rows(models: &[String], used: &str) -> Vec<Row> {
    let unlisted = !used.is_empty() && models.iter().all(|model| model != used);
    unlisted
        .then(|| used.to_owned())
        .into_iter()
        .chain(models.iter().cloned())
        .map(Row::Listed)
        .collect()
}

pub fn model_list<V>(window: &mut Window, cx: &mut Context<V>) -> Entity<ModelList> {
    cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true))
}

pub fn level_list<V>(window: &mut Window, cx: &mut Context<V>) -> Entity<LevelList> {
    let levels = std::iter::once(SERVER_DEFAULT)
        .chain(REASONING_LEVELS)
        .map(SharedString::from)
        .collect();
    cx.new(|cx| SelectState::new(levels, Some(IndexPath::default()), window, cx))
}

pub fn show_rows<V>(
    list: &Entity<ModelList>,
    rows: Vec<Row>,
    chosen: &Row,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    list.update(cx, |list, cx| {
        list.set_items(SearchableVec::new(rows), window, cx);
        list.set_selected_value(chosen, window, cx);
    });
}

pub fn show_level<V>(
    list: &Entity<LevelList>,
    level: Option<&str>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let level = SharedString::from(level.unwrap_or(SERVER_DEFAULT).to_owned());
    list.update(cx, |list, cx| list.set_selected_value(&level, window, cx));
}

/// The level that a row of the list stands for.
pub fn level(row: Option<&SharedString>) -> Option<String> {
    row.filter(|row| *row != SERVER_DEFAULT)
        .map(|row| row.to_string())
}

/// A choice in words, for a conversation that is over.
pub fn describe(choice: &ModelChoice) -> String {
    match &choice.reasoning_effort {
        Some(level) => format!("{}, reasoning {level}", choice.model),
        None => choice.model.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_in_use_is_always_among_the_choices() {
        let listed = |id: &str| Row::Listed(id.into());
        let models = ["a".to_owned(), "b".to_owned()];
        assert_eq!(rows(&models, "b"), [listed("a"), listed("b")]);
        assert_eq!(rows(&models, "c"), [listed("c"), listed("a"), listed("b")]);
        assert_eq!(rows(&[], ""), []);
        assert!(listed("Qwen").matches("qw") && !listed("Qwen").matches("x"));
        assert!(Row::Another.matches("qw") && !Row::Shared.matches("qw"));
        assert!(Row::Shared.matches("same"));
    }

    #[test]
    fn the_first_level_leaves_it_to_the_server() {
        assert_eq!(level(Some(&SERVER_DEFAULT.into())), None);
        assert_eq!(level(Some(&"high".into())).as_deref(), Some("high"));
        let choice = |effort: Option<&str>| ModelChoice {
            model: "a".into(),
            reasoning_effort: effort.map(str::to_owned),
        };
        assert_eq!(describe(&choice(None)), "a");
        assert_eq!(describe(&choice(Some("low"))), "a, reasoning low");
    }
}
