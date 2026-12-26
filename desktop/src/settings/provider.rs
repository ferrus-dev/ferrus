//! The model server and the limits of Nano, the same for every project.

use super::field;
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{
    Answer, Command, KeyChange, Level, Provider, REASONING_LEVELS, Secret, same_server,
};
use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Icon, IndexPath,
    button::Button,
    input::{Input, InputEvent, InputState},
    searchable_list::{SearchableListItem, SearchableVec},
    select::{Select, SelectEvent, SelectState},
};
use gpui_kit_assets::IconName;

const SERVER_DEFAULT: &str = "server default";

/// A row of the list of models.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    Listed(String),
    /// The list does not have it: the user enters its ID.
    Another,
}

impl SearchableListItem for Choice {
    type Value = Self;

    fn title(&self) -> SharedString {
        match self {
            Self::Listed(id) => id.clone().into(),
            Self::Another => "Enter another ID...".into(),
        }
    }

    fn value(&self) -> &Self::Value {
        self
    }

    fn matches(&self, query: &str) -> bool {
        match self {
            Self::Listed(id) => id.to_lowercase().contains(&query.to_lowercase()),
            Self::Another => true,
        }
    }
}

pub struct ProviderSettings {
    project: Entity<Project>,
    url: Entity<InputState>,
    /// A new API key. The saved one is not known here, only that there is one.
    key: Entity<InputState>,
    /// Saving removes the saved key.
    forget_key: bool,
    /// The ID of the model, chosen or entered.
    model: Entity<InputState>,
    choices: Entity<SelectState<SearchableVec<Choice>>>,
    reasoning: Entity<SelectState<Vec<SharedString>>>,
    minutes: Entity<InputState>,
    /// What is in the settings file. Until the form differs it follows the file.
    saved: Option<Provider>,
    models: Option<Result<Vec<String>, String>>,
    /// The user enters the ID of the model although there is a list.
    entering: bool,
    looking: bool,
    saving: bool,
    _events: [Subscription; 4],
}

impl ProviderSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:1234/v1"));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let choices =
            cx.new(|cx| SelectState::new(options(&[], ""), None, window, cx).searchable(true));
        let levels = std::iter::once(SERVER_DEFAULT)
            .chain(REASONING_LEVELS)
            .map(SharedString::from)
            .collect();
        let minutes = cx.new(|cx| InputState::new(window, cx).placeholder("No limit"));
        Self {
            _events: [
                // What is wrong with the limit is said under the field.
                cx.subscribe(&minutes, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
                cx.subscribe_in(&url, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.look(window, cx),
                    // The saved key may be for the server that was named before.
                    InputEvent::Change => this.describe_key(window, cx),
                    _ => {}
                }),
                cx.subscribe_in(&key, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.look(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }),
                cx.subscribe_in(&choices, window, |this, _, event, window, cx| {
                    let SelectEvent::Confirm(choice) = event;
                    match choice {
                        Some(Choice::Listed(id)) => {
                            let id = id.clone();
                            this.model
                                .update(cx, |model, cx| model.set_value(id, window, cx));
                        }
                        Some(Choice::Another) => {
                            this.entering = true;
                            this.model.update(cx, |model, cx| model.focus(window, cx));
                        }
                        None => {}
                    }
                    cx.notify();
                }),
            ],
            model: cx.new(|cx| InputState::new(window, cx).placeholder("The ID of the model")),
            reasoning: cx
                .new(|cx| SelectState::new(levels, Some(IndexPath::default()), window, cx)),
            minutes,
            project,
            url,
            key,
            forget_key: false,
            choices,
            saved: None,
            models: None,
            entering: false,
            looking: false,
            saving: false,
        }
    }

    /// Read the settings, which another project may have changed, and the models of the server.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ask(
            &self.project,
            Command::ReadProvider,
            window,
            cx,
            |this, answer, window, cx| match answer {
                Ok(Answer::Provider { provider }) => {
                    let untouched = match &this.saved {
                        Some(saved) => {
                            this.key_change(cx) == KeyChange::Keep
                                && this.form(cx).is_ok_and(|form| form == *saved)
                        }
                        None => true,
                    };
                    if untouched {
                        this.show(provider, window, cx);
                    }
                    if !this.url.read(cx).value().trim().is_empty() {
                        this.look(window, cx);
                    }
                }
                Ok(_) => {}
                // The lost connection is already on screen.
                Err(error) => this.models = Some(Err(error)),
            },
        );
    }

    fn show(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let minutes = provider
            .session_minutes
            .map_or_else(String::new, |minutes| minutes.to_string());
        for (input, text) in [
            (&self.url, provider.base_url.clone()),
            (&self.model, provider.model.clone()),
            (&self.minutes, minutes),
            (&self.key, String::new()),
        ] {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        let level = provider.reasoning_effort.clone();
        let level = level.map_or_else(|| SERVER_DEFAULT.into(), SharedString::from);
        self.reasoning.update(cx, |reasoning, cx| {
            reasoning.set_selected_value(&level, window, cx);
        });
        self.forget_key = false;
        self.saved = Some(provider);
        self.describe_key(window, cx);
        self.list(window, cx);
    }

    /// Offer the models of the server, with the one in use always among them.
    fn list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let models = match &self.models {
            Some(Ok(models)) => models.as_slice(),
            _ => &[],
        };
        let chosen = self.model.read(cx).value().trim().to_owned();
        let options = options(models, &chosen);
        self.choices.update(cx, |choices, cx| {
            choices.set_items(options, window, cx);
            choices.set_selected_value(&Choice::Listed(chosen), window, cx);
        });
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.looking {
            return;
        }

        self.looking = true;
        let base_url = Some(self.url.read(cx).value().trim().to_owned());
        let key = match self.key_change(cx) {
            KeyChange::Set(key) => Some(key),
            KeyChange::Keep | KeyChange::Remove => None,
        };
        ask(
            &self.project,
            Command::ListModels { base_url, key },
            window,
            cx,
            |this, answer, window, cx| {
                this.looking = false;
                this.models = match answer {
                    Ok(Answer::Models { models }) => Some(Ok(models)),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                };
                this.list(window, cx);
            },
        );
        cx.notify();
    }

    /// The settings as they stand in the form.
    fn form(&self, cx: &gpui::App) -> Result<Provider, String> {
        let level = self.reasoning.read(cx).selected_value();
        Ok(Provider {
            base_url: self.url.read(cx).value().trim().into(),
            model: self.model.read(cx).value().trim().into(),
            reasoning_effort: level
                .filter(|level| *level != SERVER_DEFAULT)
                .map(|level| level.to_string()),
            session_minutes: minutes(&self.minutes.read(cx).value())?,
            configured: self.saved.as_ref().is_none_or(|saved| saved.configured),
            has_key: self.saved.as_ref().is_some_and(|saved| saved.has_key),
        })
    }

    fn key_change(&self, cx: &gpui::App) -> KeyChange {
        let key = self.key.read(cx).value();
        let key = key.trim();
        if !key.is_empty() {
            KeyChange::Set(Secret(key.into()))
        } else if self.forget_key {
            KeyChange::Remove
        } else {
            KeyChange::Keep
        }
    }

    /// The server the saved key is for, if there is one.
    fn key_server(&self) -> Option<&str> {
        let saved = self.saved.as_ref().filter(|saved| saved.has_key);
        saved.map(|saved| saved.base_url.as_str())
    }

    fn has_key_here(&self, cx: &gpui::App) -> bool {
        self.key_server()
            .is_some_and(|server| same_server(server, &self.url.read(cx).value()))
    }

    /// The empty field says what becomes of a saved key.
    fn describe_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match (self.has_key_here(cx), self.forget_key) {
            (true, false) => "Saved. Enter another one to replace it",
            (true, true) => "Removed when you save",
            (false, _) => "Only if the server asks for one",
        };
        self.key
            .update(cx, |key, cx| key.set_placeholder(text, window, cx));
        cx.notify();
    }

    fn key_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let here = self.has_key_here(cx);
        let empty = self.key.read(cx).value().trim().is_empty();
        let hint = match self.key_server() {
            Some(server) if !here && empty => ui::hint(
                format!("The saved key is for {server}. This server does not get it, and saving removes it."),
                cx,
            )
            .text_color(cx.colors().amber),
            _ => ui::hint(
                "Kept in a file only you can read, and sent only to this server.",
                cx,
            ),
        };
        let forget = if self.forget_key { "Keep" } else { "Remove" };
        field(
            "API key",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.key).mask_toggle()),
                )
                .when(here && empty, |row| {
                    row.child(Button::new("forget-key").label(forget).outline().on_click(
                        cx.listener(|this, _, window, cx| {
                            this.forget_key = !this.forget_key;
                            this.describe_key(window, cx);
                        }),
                    ))
                }),
            None,
            cx,
        )
        .child(hint.text_size(px(12.)))
        .into_any_element()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(provider) = self.form(cx) else {
            return;
        };
        let key = self.key_change(cx);
        self.saving = true;
        ask(
            &self.project,
            Command::SaveProvider { provider, key },
            window,
            cx,
            |this, answer, window, cx| {
                this.saving = false;
                match answer {
                    Ok(Answer::Provider { provider }) => {
                        this.entering = false;
                        this.show(provider, window, cx);
                        ui::notify(
                            Level::Success,
                            "Saved. New chats and tasks use these settings.",
                            window,
                            cx,
                        );
                    }
                    Ok(_) => {}
                    Err(error) => ui::complain(error, window, cx),
                }
            },
        );
        cx.notify();
    }
}

fn options(models: &[String], chosen: &str) -> SearchableVec<Choice> {
    SearchableVec::from(rows(models, chosen))
}

fn rows(models: &[String], chosen: &str) -> Vec<Choice> {
    let unlisted = !chosen.is_empty() && models.iter().all(|model| model != chosen);
    unlisted
        .then(|| chosen.to_owned())
        .into_iter()
        .chain(models.iter().cloned())
        .map(Choice::Listed)
        .chain(std::iter::once(Choice::Another))
        .collect()
}

/// The time limit in the field, where nothing is no limit.
fn minutes(text: &str) -> Result<Option<u64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }

    match text.parse() {
        Ok(minutes) if minutes > 0 => Ok(Some(minutes)),
        _ => Err("Enter a whole number of minutes, or nothing for no limit.".into()),
    }
}

impl Render for ProviderSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let problem = match &self.models {
            Some(Err(error)) => Some(ui::hint(error.clone(), cx).text_color(colors.danger)),
            Some(Ok(models)) if models.is_empty() => Some(ui::hint(
                "The server lists no chat models. Enter the ID of one.",
                cx,
            )),
            _ => None,
        };
        let model = if self.entering || problem.is_some() {
            Input::new(&self.model).into_any_element()
        } else {
            Select::new(&self.choices)
                .placeholder(if self.looking {
                    "Asking the server for its models..."
                } else {
                    "Choose a model"
                })
                .search_placeholder("Find a model")
                .accessibility_label("Model")
                .into_any_element()
        };
        let limit = minutes(&self.minutes.read(cx).value()).err();
        let unconfigured = self.saved.as_ref().is_some_and(|saved| !saved.configured);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .when(unconfigured, |form| {
                form.child(
                    ui::callout(colors.amber, cx)
                        .child("Nano needs a model server before it can start."),
                )
            })
            .child(field(
                "Server",
                Input::new(&self.url),
                Some("Any OpenAI-compatible server: LM Studio, llama.cpp, vLLM, or a hosted one over HTTPS."),
                cx,
            ))
            .child(self.key_field(cx))
            .child(
                field(
                    "Model",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(model))
                        .child(
                            Button::new("refresh-models")
                                .icon(Icon::new(IconName::RefreshCw))
                                .outline()
                                .tooltip("Refresh the list of models")
                                .accessibility_label("Refresh the list of models")
                                .loading(self.looking)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.entering = false;
                                    this.look(window, cx);
                                })),
                        ),
                    None,
                    cx,
                )
                .children(problem),
            )
            .child(field(
                "Reasoning",
                Select::new(&self.reasoning).accessibility_label("Reasoning"),
                None,
                cx,
            ))
            .child(
                field(
                    "Session time limit",
                    Input::new(&self.minutes).suffix(ui::hint("minutes", cx)),
                    None,
                    cx,
                )
                .child(match &limit {
                    Some(problem) => ui::hint(problem.clone(), cx).text_color(colors.danger),
                    None => ui::hint("Empty is no limit. A session stops when its time is up, and the time it waits for you counts too.", cx),
                }.text_size(px(12.))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::hint("Used by Nano in every project on this computer.", cx))
                    .child(
                        ui::main_button("save-provider", "Save")
                            .loading(self.saving)
                            .disabled(self.saving || limit.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_in_use_is_always_among_the_choices() {
        let listed = |id: &str| Choice::Listed(id.into());
        let models = ["a".to_owned(), "b".to_owned()];
        assert_eq!(
            rows(&models, "b"),
            [listed("a"), listed("b"), Choice::Another]
        );
        assert_eq!(
            rows(&models, "c"),
            [listed("c"), listed("a"), listed("b"), Choice::Another]
        );
        assert_eq!(rows(&[], ""), [Choice::Another]);
        assert!(listed("Qwen").matches("qw") && !listed("Qwen").matches("x"));
        assert!(Choice::Another.matches("x"));
    }

    #[test]
    fn an_empty_time_limit_is_none() {
        assert_eq!(minutes(" "), Ok(None));
        assert_eq!(minutes(" 90 "), Ok(Some(90)));
        for text in ["0", "-1", "1.5", "an hour"] {
            assert!(minutes(text).is_err(), "{text}");
        }
    }
}
