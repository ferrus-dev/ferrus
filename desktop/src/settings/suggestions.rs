//! The model that writes ahead in the editor.

use super::{choices, field, model::ModelField};
use crate::{
    project::{Project, ask, change_models},
    theme::Colors,
    ui,
};
use ferrus::bridge::{
    Answer, Command, Level, ModelChoice, ProviderKind, SuggestionSettings, SuggestionWay,
    TriedSuggestion,
};
use gpui::{App, Context, Entity, Subscription, Window, div, prelude::*};
use gpui_component::Disableable;

const ABOUT: &str = "A model writes ahead of you, in gray. Tab takes what it wrote, Esc hides it, and any other key goes on. It gets the text around the cursor, some 8 KB at most, and never a file that Git ignores.";
const MODEL: &str = "It has to be fast, so take a small one for code that fills in the middle, such as Qwen2.5-Coder with 1.5 or 3 billion parameters. If it is on a server that Nano uses too, nothing is suggested while Nano works, since both would wait for each other.";

pub struct SuggestionForm {
    project: Entity<Project>,
    model: Entity<ModelField>,
    way: SuggestionWay,
    /// What is saved. Until the form differs it follows that.
    saved: Option<SuggestionSettings>,
    is_saving: bool,
    is_trying: bool,
    tried: Option<Result<TriedSuggestion, String>>,
    _events: [Subscription; 2],
}

impl SuggestionForm {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model =
            cx.new(|cx| ModelField::new("suggestions", false, window, cx).without_reasoning());
        let mut form = Self {
            _events: [
                cx.observe_in(&project, window, |this, _, window, cx| {
                    this.follow(window, cx);
                }),
                // The buttons depend on it.
                cx.observe(&model, |_, _, cx| cx.notify()),
            ],
            project,
            model,
            way: SuggestionWay::Auto,
            saved: None,
            is_saving: false,
            is_trying: false,
            tried: None,
        };
        form.follow(window, cx);
        form
    }

    /// Show what the project has now, unless the user has changed the form.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.project.read(cx).models.clone() else {
            return;
        };
        self.model.update(cx, |field, cx| {
            field.list(&settings.providers, window, cx);
        });
        let is_new = self.saved.as_ref() != Some(&settings.suggestions);
        if is_new && !self.is_changed(cx) {
            self.show(settings.suggestions, window, cx);
        }
        cx.notify();
    }

    fn is_changed(&self, cx: &App) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| self.form(saved.enabled, cx) != *saved)
    }

    fn show(&mut self, settings: SuggestionSettings, window: &mut Window, cx: &mut Context<Self>) {
        let model = ModelChoice {
            provider: settings.provider.clone(),
            model: settings.model.clone(),
            reasoning_effort: None,
        };
        self.model
            .update(cx, |field, cx| field.show(&model, false, window, cx));
        self.way = settings.way;
        self.saved = Some(settings);
    }

    fn form(&self, enabled: bool, cx: &App) -> SuggestionSettings {
        let choice = self.model.read(cx).value(cx).unwrap_or_default();
        SuggestionSettings {
            enabled,
            provider: choice.provider,
            model: choice.model,
            way: self.way,
        }
    }

    fn try_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_trying = true;
        self.tried = None;
        let try_out = Command::TrySuggestions {
            settings: self.form(true, cx),
        };
        ask(
            &self.project,
            try_out,
            window,
            cx,
            |this: &mut Self, answer, _, _| {
                this.is_trying = false;
                this.tried = match answer {
                    Ok(Answer::TriedSuggestion { tried }) => Some(Ok(tried)),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                };
            },
        );
        cx.notify();
    }

    fn save(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_saving = true;
        let was_enabled = self.saved.as_ref().is_some_and(|saved| saved.enabled);
        let settings = self.form(enabled, cx);
        let save = Command::SaveSuggestions {
            settings: settings.clone(),
        };
        change_models(
            &self.project,
            save,
            window,
            cx,
            move |this: &mut Self, saved, window, cx| {
                this.is_saving = false;
                match saved {
                    Ok(()) => {
                        this.saved = Some(settings);
                        this.follow(window, cx);
                        let text = match (was_enabled, enabled) {
                            (_, false) => "Suggestions are off.",
                            (false, true) => "Suggestions are on. Open a file and write.",
                            (true, true) => "Saved.",
                        };
                        ui::notify(Level::Success, text, window, cx);
                    }
                    Err(error) => ui::complain(error, window, cx),
                }
            },
        );
        cx.notify();
    }

    /// What came of the example.
    fn trial(&self, cx: &App) -> Option<gpui::Div> {
        let colors = cx.colors();
        let tried = match self.tried.as_ref()? {
            Ok(tried) => tried,
            Err(error) => {
                return Some(ui::callout(colors.danger, cx).child(error.clone()));
            }
        };
        let seconds = tried.millis as f64 / 1000.;
        let way = match tried.way {
            SuggestionWay::Chat => "as a chat model",
            SuggestionWay::Auto | SuggestionWay::Middle => "by filling in the middle",
        };
        let answer = match tried.text.trim().is_empty() {
            true => ui::hint("Nothing. This model does not seem to be fit for it.", cx)
                .text_color(colors.amber),
            false => ui::mono(tried.text.clone(), cx).text_color(colors.bright),
        };
        Some(
            ui::card(cx)
                .child(ui::hint(
                    format!("After \"return\" in a function area(width, height) it wrote, in {seconds:.1} s, {way}:"),
                    cx,
                ))
                .child(answer)
                .children((tried.millis > 1500).then(|| {
                    ui::hint("This is slow for writing. The first answer also waits until the server has loaded the model, so try it again.", cx)
                })),
        )
    }
}

impl Render for SuggestionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let is_on = self.saved.as_ref().is_some_and(|saved| saved.enabled);
        let (state, color) = match is_on {
            true => ("on", colors.green),
            false => ("off", colors.dim),
        };
        let has_model = !self.form(is_on, cx).model.is_empty();
        let is_busy = self.is_saving || self.is_trying;
        // The services have chat models only.
        let choice = self.form(is_on, cx).provider;
        let settings = self.project.read(cx).models.as_ref();
        let provider = settings.and_then(|settings| settings.provider(&choice));
        let is_server = provider.is_none_or(|own| own.kind == ProviderKind::Server);
        let ways = [
            (SuggestionWay::Auto, "By its name".into()),
            (SuggestionWay::Middle, "Fills in the middle".into()),
            (SuggestionWay::Chat, "Chat model".into()),
        ];
        let ways = choices(
            "suggestion-way",
            ways,
            &self.way,
            cx,
            |this: &mut Self, way, _, _| {
                this.way = way;
            },
        );
        let turn_off = is_on.then(|| {
            ui::small_button("turn-off-suggestions", "Turn off")
                .disabled(is_busy)
                .on_click(cx.listener(|this, _, window, cx| this.save(false, window, cx)))
        });
        let save = ui::main_button("save-suggestions", if is_on { "Save" } else { "Turn on" })
            .loading(self.is_saving)
            .disabled(is_busy || !has_model || is_on && !self.is_changed(cx))
            .on_click(cx.listener(|this, _, window, cx| this.save(true, window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .pt_6()
            .border_t_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ui::heading("Suggestions in the editor", cx))
                            .child(ui::badge(state, color, cx)),
                    )
                    .child(ui::hint(ABOUT, cx)),
            )
            .child(field("Model", self.model.clone(), Some(MODEL), cx))
            .when(is_server, |form| form.child(field(
                "How it is asked",
                ways,
                Some("Some models were taught to fill in the middle. Ferrus knows Qwen Coder, StarCoder, Code Llama, DeepSeek Coder, Codestral, and CodeGemma by their names, and asks any other one as a chat model."),
                cx,
            )))
            .children(self.trial(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                ui::small_button("try-suggestions", "Try it")
                                    .loading(self.is_trying)
                                    .disabled(is_busy || !has_model)
                                    .tooltip("Have it complete a short example")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.try_out(window, cx);
                                    })),
                            )
                            .children(turn_off)
                            .child(save),
                    ),
            )
    }
}
