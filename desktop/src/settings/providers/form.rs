//! Adds a provider, or changes one. A GitHub account can also be connected in a browser.

use super::super::{field, key::KeyField};
use crate::{
    project::{Project, ask, change_models},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Provider, ProviderKind, SignIn};
use gpui::{
    ClipboardItem, Context, Entity, EventEmitter, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable,
    input::{Input, InputEvent, InputState},
};

const COPILOT: &str = "Uses the Copilot subscription of the account, and what Nano asks counts against its plan. GitHub has announced such access for some tools only, and Ferrus is not among them, so it is at your own risk.";
const SERVER: &str =
    "Any OpenAI-compatible server: LM Studio, oMLX, llama.cpp, vLLM, or a hosted one over HTTPS.";

pub struct Form {
    project: Entity<Project>,
    /// What is being changed, or the kind of a new one.
    provider: Provider,
    name: Entity<InputState>,
    url: Entity<InputState>,
    key: Entity<KeyField>,
    connecting: Connecting,
    is_saving: bool,
    problem: Option<String>,
    _events: Vec<Subscription>,
}

/// A GitHub account on its way.
#[derive(PartialEq)]
enum Connecting {
    No,
    Starting,
    /// The user enters the code in a browser.
    Waiting(SignIn),
}

/// The provider is saved, or the user does not want it.
pub struct Closed;

impl EventEmitter<Closed> for Form {}

impl Form {
    pub fn new(
        project: Entity<Project>,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            |placeholder: &str, value: &str, window: &mut Window, cx: &mut Context<Self>| {
                let (placeholder, value) = (placeholder.to_owned(), value.to_owned());
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(value)
                })
            };
        let name = input(provider.kind.name(), &provider.name, window, cx);
        let url = input("http://127.0.0.1:1234", &provider.base_url, window, cx);
        let saved_for = provider.has_key.then(|| provider.base_url.clone());
        let key = cx.new(|cx| KeyField::new(provider.kind, saved_for, window, cx));
        let _events = vec![
            cx.subscribe_in(&url, window, |this, url, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                // The saved key is for the server that was named before.
                InputEvent::Change => {
                    let url = url.read(cx).value();
                    this.key.update(cx, |key, cx| key.follow(&url, window, cx));
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&key, window, |this, _, _, window, cx| this.save(window, cx)),
            cx.observe(&key, |_, _, cx| cx.notify()),
        ];
        let first = match provider.kind {
            ProviderKind::Server => Some(&url),
            _ => None,
        };
        if let Some(first) = first {
            first.update(cx, |input, cx| input.focus(window, cx));
        }
        Self {
            project,
            provider,
            name,
            url,
            key,
            connecting: Connecting::No,
            is_saving: false,
            problem: None,
            _events,
        }
    }

    fn is_complete(&self, cx: &gpui::App) -> bool {
        match self.provider.kind {
            ProviderKind::Server => !self.url.read(cx).value().trim().is_empty(),
            _ => !self.key.read(cx).is_missing(cx),
        }
    }

    /// The provider as it stands in the form.
    fn edited(&self, cx: &gpui::App) -> Provider {
        Provider {
            name: self.name.read(cx).value().trim().to_owned(),
            base_url: self.url.read(cx).value().trim().to_owned(),
            ..self.provider.clone()
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving || !self.is_complete(cx) {
            return;
        }

        self.is_saving = true;
        self.problem = None;
        let save = Command::SaveProvider {
            provider: self.edited(cx),
            key: self.key.read(cx).change(cx),
        };
        change_models(&self.project, save, window, cx, Self::saved);
        cx.notify();
    }

    fn saved(&mut self, saved: Result<(), String>, _: &mut Window, cx: &mut Context<Self>) {
        self.is_saving = false;
        self.connecting = Connecting::No;
        match saved {
            Ok(()) => cx.emit(Closed),
            Err(error) => self.problem = Some(error),
        }
        cx.notify();
    }

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connecting = Connecting::Starting;
        self.problem = None;
        ask(
            &self.project,
            Command::StartSignIn,
            window,
            cx,
            |this: &mut Self, answer, window, cx| match answer {
                Ok(Answer::SignIn { sign_in }) => {
                    this.connecting = Connecting::Waiting(sign_in.clone());
                    // It answers when the user is done with GitHub.
                    let finish = Command::FinishSignIn {
                        provider: this.edited(cx),
                    };
                    change_models(
                        &this.project,
                        finish,
                        window,
                        cx,
                        move |this: &mut Self, done, window, cx| {
                            // The user may have started again, or gone back.
                            if this.connecting == Connecting::Waiting(sign_in) {
                                this.saved(done, window, cx);
                            }
                        },
                    );
                }
                Ok(_) => this.connecting = Connecting::No,
                Err(error) => {
                    this.connecting = Connecting::No;
                    this.problem = Some(error);
                }
            },
        );
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.connecting != Connecting::No {
            self.connecting = Connecting::No;
            self.project
                .update(cx, |project, cx| project.order(Command::StopSignIn, cx));
        }
        cx.notify();
    }

    fn github(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.colors();
        let card = div().flex().flex_col().gap_2();
        match &self.connecting {
            Connecting::Waiting(sign_in) => {
                let SignIn { url, code } = sign_in.clone();
                card.child(ui::hint(format!("Enter this code at {url}"), cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                ui::mono(code.clone(), cx)
                                    .text_size(px(22.))
                                    .text_color(colors.bright),
                            )
                            .child(
                                ui::main_button("open-github", "Copy it and open GitHub").on_click(
                                    move |_, _, cx| {
                                        let copied = ClipboardItem::new_string(code.clone());
                                        cx.write_to_clipboard(copied);
                                        cx.open_url(&url);
                                    },
                                ),
                            )
                            .child(
                                ui::small_button("stop-sign-in", "Stop")
                                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ui::pulse("sign-in", cx))
                            .child(ui::hint("Waiting for GitHub...", cx)),
                    )
            }
            connecting => card
                .child(
                    div().flex().child(
                        ui::main_button("sign-in", "Sign in with GitHub")
                            .loading(*connecting == Connecting::Starting)
                            .disabled(*connecting == Connecting::Starting)
                            .on_click(cx.listener(|this, _, window, cx| this.sign_in(window, cx))),
                    ),
                )
                .child(ui::hint("Or with a token:", cx)),
        }
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let kind = self.provider.kind;
        let is_new = self.provider.id.is_empty();
        let title = match (is_new, kind) {
            (true, ProviderKind::Server) => "Add a model server".into(),
            (true, _) => format!("Add {}", kind.name()),
            (false, _) => format!("Edit {}", self.provider.name),
        };
        let is_waiting = matches!(self.connecting, Connecting::Waiting(_));
        let is_complete = self.is_complete(cx);
        ui::card(cx)
            .gap_4()
            .child(ui::heading(title, cx))
            .when(kind == ProviderKind::GithubCopilot, |form| {
                form.child(ui::hint(COPILOT, cx)).child(self.github(cx))
            })
            .when(kind == ProviderKind::Server, |form| {
                form.child(field("Address", Input::new(&self.url), Some(SERVER), cx))
            })
            .when(!is_waiting, |form| form.child(self.key.clone()))
            // A sign-in has taken the name with it.
            .when(!is_waiting, |form| {
                form.child(field(
                    "Name",
                    Input::new(&self.name),
                    Some("What the lists of models call it. Empty takes the usual one."),
                    cx,
                ))
            })
            .children(
                self.problem
                    .clone()
                    .map(|problem| ui::callout(colors.danger, cx).child(problem)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        ui::small_button("cancel-provider", "Cancel").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.stop(cx);
                                cx.emit(Closed);
                            },
                        )),
                    )
                    .child(
                        ui::main_button("save-provider", if is_new { "Add" } else { "Save" })
                            .loading(self.is_saving)
                            .disabled(self.is_saving || is_waiting || !is_complete)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
