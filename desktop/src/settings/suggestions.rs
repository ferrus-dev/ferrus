//! The model that writes ahead in the editor, the same for every project.

use super::{choices, field, key::KeyField, model::ModelField};
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{
    Answer, Command, KeyChange, Level, ModelChoice, SuggestionSettings, SuggestionWay,
    TriedSuggestion,
};
use gpui::{App, Context, Entity, Subscription, Window, div, prelude::*};
use gpui_component::{
    Disableable, Icon,
    button::Button,
    input::{Input, InputEvent, InputState},
};
use gpui_kit_assets::IconName;

const ABOUT: &str = "A model writes ahead of you, in gray. Tab takes what it wrote, Esc hides it, and any other key goes on. It gets the text around the cursor, some 8 KB at most, and never a file that Git ignores.";
const MODEL: &str = "It has to be fast, so take a small one for code that fills in the middle, such as Qwen2.5-Coder with 1.5 or 3 billion parameters.";
const SERVER: &str = "Empty is the server of Nano, which is above. Then nothing is suggested while Nano works, since both would wait for each other.";

pub struct SuggestionForm {
    project: Entity<Project>,
    model: Entity<ModelField>,
    way: SuggestionWay,
    url: Entity<InputState>,
    key: Entity<KeyField>,
    /// What is in the settings file. Until the form differs it follows the file.
    saved: Option<SuggestionSettings>,
    models: Option<Result<Vec<String>, String>>,
    is_looking: bool,
    is_saving: bool,
    is_trying: bool,
    tried: Option<Result<TriedSuggestion, String>>,
    /// What is wrong with the file.
    problem: Option<String>,
    _events: Vec<Subscription>,
}

impl SuggestionForm {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("The server of Nano"));
        let key = cx.new(|cx| KeyField::new(window, cx));
        let _events = vec![
            cx.subscribe_in(&url, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.look(window, cx),
                InputEvent::Change => this.show_server(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&key, window, |this, _, _, window, cx| this.look(window, cx)),
        ];
        Self {
            project,
            model: cx
                .new(|cx| ModelField::new("suggestions", false, window, cx).without_reasoning()),
            way: SuggestionWay::Auto,
            url,
            key,
            saved: None,
            models: None,
            is_looking: false,
            is_saving: false,
            is_trying: false,
            tried: None,
            problem: None,
            _events,
        }
    }

    /// Read the settings, which another project may have changed, and the models of the server.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = Command::ReadSuggestionSettings;
        ask(
            &self.project,
            read,
            window,
            cx,
            |this: &mut Self, answer, window, cx| {
                match answer {
                    Ok(Answer::SuggestionSettings { settings }) => {
                        this.problem = None;
                        if !this.is_changed(cx) {
                            this.show(settings, window, cx);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => this.problem = Some(error),
                }
                this.look(window, cx);
            },
        );
    }

    fn is_changed(&self, cx: &App) -> bool {
        self.saved.as_ref().is_some_and(|saved| {
            self.form(saved.enabled, cx) != *saved
                || self.key.read(cx).change(cx) != KeyChange::Keep
        })
    }

    fn show(&mut self, settings: SuggestionSettings, window: &mut Window, cx: &mut Context<Self>) {
        let url = settings.base_url.clone().unwrap_or_default();
        self.url
            .update(cx, |input, cx| input.set_value(url, window, cx));
        let model = ModelChoice {
            model: settings.model.clone(),
            reasoning_effort: None,
        };
        self.model
            .update(cx, |field, cx| field.show(&model, false, window, cx));
        self.way = settings.way;
        let server = settings.base_url.clone().filter(|_| settings.has_key);
        self.key.update(cx, |key, cx| key.show(server, window, cx));
        self.saved = Some(settings);
        self.show_server(window, cx);
        self.list(window, cx);
    }

    fn show_server(&self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value();
        self.key.update(cx, |key, cx| key.follow(&url, window, cx));
        cx.notify();
    }

    /// Its own one, if it has any.
    fn server(&self, cx: &App) -> Option<String> {
        let url = self.url.read(cx).value().trim().to_owned();
        (!url.is_empty()).then_some(url)
    }

    fn form(&self, enabled: bool, cx: &App) -> SuggestionSettings {
        let model = self.model.read(cx).value(cx).unwrap_or_default();
        SuggestionSettings {
            enabled,
            base_url: self.server(cx),
            model: model.model,
            way: self.way,
            has_key: self.saved.as_ref().is_some_and(|saved| saved.has_key),
        }
    }

    fn list(&self, window: &mut Window, cx: &mut Context<Self>) {
        let models = match &self.models {
            None => None,
            Some(Ok(models)) => Some(models.as_slice()),
            Some(Err(_)) => Some(&[][..]),
        };
        self.model
            .update(cx, |field, cx| field.list(models, window, cx));
    }

    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_looking {
            return;
        }

        self.is_looking = true;
        let base_url = self.server(cx);
        let key = self.key.read(cx).entered(cx);
        let list = Command::ListModels {
            key: key.filter(|_| base_url.is_some()),
            base_url,
        };
        ask(
            &self.project,
            list,
            window,
            cx,
            |this: &mut Self, answer, window, cx| {
                this.is_looking = false;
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

    fn try_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_trying = true;
        self.tried = None;
        let try_out = Command::TrySuggestions {
            settings: self.form(true, cx),
            key: self.key.read(cx).change(cx),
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
        let save = Command::SaveSuggestionSettings {
            settings: self.form(enabled, cx),
            key: self.key.read(cx).change(cx),
        };
        ask(
            &self.project,
            save,
            window,
            cx,
            move |this: &mut Self, answer, window, cx| {
                this.is_saving = false;
                match answer {
                    Ok(Answer::SuggestionSettings { settings }) => {
                        this.problem = None;
                        this.show(settings, window, cx);
                        let text = match (was_enabled, enabled) {
                            (_, false) => "Suggestions are off.",
                            (false, true) => "Suggestions are on. Open a file and write.",
                            (true, true) => "Saved.",
                        };
                        ui::notify(Level::Success, text, window, cx);
                    }
                    Ok(_) => {}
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
        let list_problem = match &self.models {
            // The settings of Nano say that already.
            Some(Err(error)) if is_on || self.server(cx).is_some() => {
                Some(ui::hint(error.clone(), cx).text_color(colors.danger))
            }
            _ => None,
        };
        let refresh = Button::new("refresh-suggestion-models")
            .icon(Icon::new(IconName::RefreshCw))
            .outline()
            .tooltip("Refresh the list of models")
            .accessibility_label("Refresh the list of models")
            .loading(self.is_looking)
            .on_click(cx.listener(|this, _, window, cx| this.look(window, cx)));
        let model = div()
            .flex()
            .items_start()
            .gap_2()
            .child(div().flex_1().min_w_0().child(self.model.clone()))
            .child(refresh);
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
            .children(self.problem.clone().map(|problem| {
                ui::callout(colors.danger, cx).child(problem)
            }))
            .child(field("Server", Input::new(&self.url), Some(SERVER), cx))
            .when(self.server(cx).is_some(), |form| form.child(self.key.clone()))
            .child(field("Model", model, Some(MODEL), cx).children(list_problem))
            .child(field(
                "How it is asked",
                ways,
                Some("Some models were taught to fill in the middle. Ferrus knows Qwen Coder, StarCoder, Code Llama, DeepSeek Coder, Codestral, and CodeGemma by their names, and asks any other one as a chat model."),
                cx,
            ))
            .children(self.trial(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::hint("The same in every project on this computer.", cx))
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
