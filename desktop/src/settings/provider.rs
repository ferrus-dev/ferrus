//! The model server and the limits of Nano, the same for every project.

use super::{field, model::ModelField};
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, KeyChange, Level, Provider, Secret, same_server};
use gpui::{AnyElement, Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Icon,
    button::Button,
    input::{Input, InputEvent, InputState},
};
use gpui_kit_assets::IconName;

pub struct ProviderSettings {
    project: Entity<Project>,
    url: Entity<InputState>,
    /// A new API key. The saved one is not known here, only that there is one.
    key: Entity<InputState>,
    /// Saving removes the saved key.
    forget_key: bool,
    executor: Entity<ModelField>,
    supervisor: Entity<ModelField>,
    /// In the order of [`LIMITS`].
    limits: [Entity<InputState>; 3],
    /// What is in the settings file. Until the form differs it follows the file.
    saved: Option<Provider>,
    models: Option<Result<Vec<String>, String>>,
    looking: bool,
    saving: bool,
    _events: Vec<Subscription>,
}

/// What a session can be limited in.
const LIMITS: [&str; 3] = ["minutes", "tokens", "requests"];

impl ProviderSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:1234/v1"));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let limits =
            LIMITS.map(|_| cx.new(|cx| InputState::new(window, cx).placeholder("No limit")));
        // What is wrong with a limit is said under the fields.
        let mut events: Vec<_> = limits
            .iter()
            .map(|limit| {
                cx.subscribe(limit, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect();
        events.extend([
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
        ]);
        Self {
            _events: events,
            executor: cx.new(|cx| ModelField::new("Executor", false, window, cx)),
            supervisor: cx.new(|cx| ModelField::new("Supervisor", true, window, cx)),
            limits,
            project,
            url,
            key,
            forget_key: false,
            saved: None,
            models: None,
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
        let limits = [
            provider.session_minutes,
            provider.session_tokens,
            provider.session_requests,
        ]
        .map(|limit| limit.map_or_else(String::new, |limit| limit.to_string()));
        let texts = [provider.base_url.clone(), String::new()].into_iter();
        for (input, text) in [&self.url, &self.key]
            .into_iter()
            .chain(&self.limits)
            .zip(texts.chain(limits))
        {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.executor.update(cx, |field, cx| {
            field.show(&provider.executor, false, window, cx);
        });
        self.supervisor.update(cx, |field, cx| {
            let own = provider.supervisor.as_ref();
            let choice = own.unwrap_or(&provider.executor);
            field.show(choice, own.is_none(), window, cx);
        });
        self.forget_key = false;
        self.saved = Some(provider);
        self.describe_key(window, cx);
        self.list(window, cx);
    }

    /// Offer the models of the server for both roles.
    fn list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let models = match &self.models {
            None => None,
            Some(Ok(models)) => Some(models.as_slice()),
            Some(Err(_)) => Some(&[][..]),
        };
        for field in [&self.executor, &self.supervisor] {
            field.update(cx, |field, cx| field.list(models, window, cx));
        }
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
        let [session_minutes, session_tokens, session_requests] = self.limits(cx)?;
        Ok(Provider {
            base_url: self.url.read(cx).value().trim().into(),
            executor: self.executor.read(cx).value(cx).unwrap_or_default(),
            supervisor: self.supervisor.read(cx).value(cx),
            session_minutes,
            session_tokens,
            session_requests,
            configured: self.saved.as_ref().is_none_or(|saved| saved.configured),
            has_key: self.saved.as_ref().is_some_and(|saved| saved.has_key),
        })
    }

    fn limits(&self, cx: &gpui::App) -> Result<[Option<u64>; 3], String> {
        let mut limits = [None; 3];
        for ((limit, input), unit) in limits.iter_mut().zip(&self.limits).zip(LIMITS) {
            *limit = parse_limit(&input.read(cx).value(), unit)?;
        }
        Ok(limits)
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

/// The limit in a field, where nothing is no limit. Long numbers may have spaces.
fn parse_limit(text: &str, unit: &str) -> Result<Option<u64>, String> {
    let digits: String = text.split_whitespace().collect();
    if digits.is_empty() {
        return Ok(None);
    }

    match digits.parse() {
        Ok(limit) if limit > 0 => Ok(Some(limit)),
        _ => Err(format!(
            "Enter a whole number of {unit}, or nothing for no limit."
        )),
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
        let limit = self.limits(cx).err();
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
                    "Executor",
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(self.executor.clone()))
                        .child(
                            Button::new("refresh-models")
                                .icon(Icon::new(IconName::RefreshCw))
                                .outline()
                                .tooltip("Refresh the list of models")
                                .accessibility_label("Refresh the list of models")
                                .loading(self.looking)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.look(window, cx);
                                })),
                        ),
                    Some("Works on tasks, and answers in chats."),
                    cx,
                )
                .children(problem),
            )
            .child(field(
                "Supervisor",
                self.supervisor.clone(),
                Some("Writes specifications and tasks with you, and answers the questions of the Executor."),
                cx,
            ))
            .child(
                field(
                    "Session limits",
                    div()
                        .flex()
                        .gap_2()
                        .children(self.limits.iter().zip(LIMITS).map(|(limit, unit)| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(limit).suffix(ui::hint(unit, cx)))
                        })),
                    None,
                    cx,
                )
                .child(match &limit {
                    Some(problem) => ui::hint(problem.clone(), cx).text_color(colors.danger),
                    None => ui::hint("Empty is no limit. Minutes include the time Nano waits for you, and tokens the whole history, which goes with every request.", cx),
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
    fn an_empty_limit_is_none() {
        assert_eq!(parse_limit(" ", "minutes"), Ok(None));
        assert_eq!(parse_limit(" 90 ", "minutes"), Ok(Some(90)));
        assert_eq!(parse_limit("2 000 000", "tokens"), Ok(Some(2_000_000)));
        for text in ["0", "-1", "1.5", "1,5", "an hour"] {
            assert!(parse_limit(text, "minutes").is_err(), "{text}");
        }
    }
}
