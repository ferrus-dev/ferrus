//! The model server, the same for every project.

use super::{choices, field};
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Level, Provider, REASONING_LEVELS};
use gpui::{Context, Entity, SharedString, Window, div, prelude::*};
use gpui_component::{
    Disableable,
    input::{Input, InputState},
};

pub struct ProviderSettings {
    project: Entity<Project>,
    url: Entity<InputState>,
    model: Entity<InputState>,
    reasoning: Option<String>,
    models: Option<Result<Vec<String>, String>>,
    configured: bool,
    looking: bool,
    saving: bool,
}

impl ProviderSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:1234/v1"));
        let model = cx.new(|cx| InputState::new(window, cx).placeholder("The ID of the model"));
        ask(
            &project,
            Command::ReadProvider,
            window,
            cx,
            |this, answer, window, cx| match answer {
                Ok(Answer::Provider { provider }) => this.show(provider, window, cx),
                Ok(_) => {}
                // The lost connection is already on screen.
                Err(error) => this.models = Some(Err(error)),
            },
        );
        Self {
            project,
            url,
            model,
            reasoning: None,
            models: None,
            configured: true,
            looking: false,
            saving: false,
        }
    }

    fn show(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        self.url
            .update(cx, |url, cx| url.set_value(provider.base_url, window, cx));
        self.model
            .update(cx, |model, cx| model.set_value(provider.model, window, cx));
        self.reasoning = provider.reasoning_effort;
        self.configured = provider.configured;
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.looking = true;
        let base_url = Some(self.url.read(cx).value().trim().to_owned());
        ask(
            &self.project,
            Command::ListModels { base_url },
            window,
            cx,
            |this, answer, _, _| {
                this.looking = false;
                this.models = match answer {
                    Ok(Answer::Models { models }) => Some(Ok(models)),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                };
            },
        );
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = true;
        let provider = Provider {
            base_url: self.url.read(cx).value().trim().into(),
            model: self.model.read(cx).value().trim().into(),
            reasoning_effort: self.reasoning.clone(),
            configured: true,
        };
        ask(
            &self.project,
            Command::SaveProvider { provider },
            window,
            cx,
            |this, answer, window, cx| {
                this.saving = false;
                match answer {
                    Ok(Answer::Provider { provider }) => {
                        this.show(provider, window, cx);
                        ui::notify(
                            Level::Success,
                            "Saved. New chats and tasks use this model.",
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

impl Render for ProviderSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let chosen = self.model.read(cx).value().to_string();
        let models = match &self.models {
            None => None,
            Some(Err(error)) => Some(ui::hint(error.clone(), cx).text_color(colors.danger)),
            Some(Ok(models)) if models.is_empty() => {
                Some(ui::hint("The server lists no chat models.", cx))
            }
            Some(Ok(models)) => {
                let options: Vec<_> = models
                    .iter()
                    .map(|model| (model.clone(), SharedString::from(model.clone())))
                    .collect();
                Some(choices(
                    "model",
                    options,
                    &chosen,
                    cx,
                    |this: &mut Self, model, window, cx| {
                        this.model
                            .update(cx, |input, cx| input.set_value(model, window, cx));
                    },
                ))
            }
        };
        let levels = std::iter::once((None, "server default".into())).chain(
            REASONING_LEVELS
                .into_iter()
                .map(|level| (Some(level.to_owned()), level.into())),
        );
        let reasoning = self.reasoning.clone();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .when(!self.configured, |form| {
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
            .child(
                field(
                    "Model",
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.model)))
                        .child(
                            ui::small_button("look", "Find models")
                                .h_auto()
                                .loading(self.looking)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.look(window, cx)),
                                ),
                        ),
                    None,
                    cx,
                )
                .children(models),
            )
            .child(field(
                "Reasoning",
                choices("reasoning", levels, &reasoning, cx, |this: &mut Self, level, _, _| {
                    this.reasoning = level;
                }),
                None,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::hint("Used by Nano in every project on this computer.", cx))
                    .child(
                        ui::main_button("save-provider", "Save")
                            .loading(self.saving)
                            .disabled(self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
