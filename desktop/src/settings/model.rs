//! One role's model and reasoning, chosen from what the providers list or entered.

use crate::models::{self, Choice, LevelList, ModelList, REASONING};
use ferrus::bridge::{ModelChoice, Provider};
use gpui::{App, Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    input::{Input, InputState},
    select::{Select, SelectEvent},
};

pub struct ModelField {
    /// The role, for screen readers.
    role: &'static str,
    /// Whether the role can do without a model of its own.
    optional: bool,
    /// Whether it may think first.
    has_levels: bool,
    providers: Vec<Provider>,
    chosen: Choice,
    /// The ID that the user enters in place of choosing from a list.
    id: Entity<InputState>,
    models: Entity<ModelList>,
    levels: Entity<LevelList>,
    _choice: Subscription,
}

impl ModelField {
    pub fn new(
        role: &'static str,
        optional: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let models = models::model_list(window, cx);
        Self {
            role,
            optional,
            has_levels: true,
            providers: Vec::new(),
            chosen: chosen(&ModelChoice::default(), optional),
            _choice: cx.subscribe_in(&models, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(choice)) = event else {
                    return;
                };
                this.chosen = choice.clone();
                if let Choice::Another { .. } = choice {
                    this.id.update(cx, |id, cx| id.focus(window, cx));
                }
                let level = models::level(this.levels.read(cx).selected_value());
                // The new model may not have the level of the last one.
                let level = level.filter(|level| this.offered(cx).contains(level));
                this.show_levels(level.as_deref(), window, cx);
                cx.notify();
            }),
            id: cx.new(|cx| InputState::new(window, cx).placeholder("The ID of the model")),
            levels: models::level_list(window, cx),
            models,
        }
    }

    /// Leave out how much it reasons.
    pub fn without_reasoning(mut self) -> Self {
        self.has_levels = false;
        self
    }

    /// Show what is saved. With `shared` the choice is what a model of its own starts from.
    pub fn show(
        &mut self,
        choice: &ModelChoice,
        shared: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chosen = chosen(choice, shared);
        self.id.update(cx, |id, cx| id.set_value("", window, cx));
        self.show_models(window, cx);
        self.show_levels(choice.reasoning_effort.as_deref(), window, cx);
        cx.notify();
    }

    /// Offer the models of these providers.
    pub fn list(&mut self, providers: &[Provider], window: &mut Window, cx: &mut Context<Self>) {
        if self.providers == providers {
            return;
        }

        self.providers = providers.to_vec();
        self.show_models(window, cx);
        let level = models::level(self.levels.read(cx).selected_value());
        self.show_levels(level.as_deref(), window, cx);
        cx.notify();
    }

    fn show_models(&self, window: &mut Window, cx: &mut Context<Self>) {
        let used = match &self.chosen {
            Choice::Model { provider, id } => Some(ModelChoice {
                provider: provider.clone(),
                model: id.clone(),
                reasoning_effort: None,
            }),
            _ => None,
        };
        let groups = models::groups(&self.providers, used.as_ref(), true);
        let shared = self.optional.then(models::shared);
        let groups = shared.into_iter().chain(groups).collect();
        models::show_groups(&self.models, groups, &self.chosen, window, cx);
    }

    /// The levels of the model that is chosen.
    fn offered(&self, cx: &App) -> Vec<String> {
        let choice = self.value(cx).unwrap_or_default();
        models::levels(&self.providers, &choice)
    }

    fn show_levels(&self, used: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let offered = self.offered(cx);
        models::show_levels(&self.levels, &offered, used, window, cx);
    }

    /// The model as it stands in the form, or `None` for the Executor's.
    pub fn value(&self, cx: &App) -> Option<ModelChoice> {
        let (provider, model) = match &self.chosen {
            Choice::Shared => return None,
            Choice::Model { provider, id } => (provider, id.clone()),
            Choice::Another { provider } => (provider, self.id.read(cx).value().trim().to_owned()),
        };
        Some(ModelChoice {
            provider: provider.clone(),
            model,
            reasoning_effort: models::level(self.levels.read(cx).selected_value()),
        })
    }
}

fn chosen(choice: &ModelChoice, shared: bool) -> Choice {
    match shared {
        true => Choice::Shared,
        false => Choice::Model {
            provider: choice.provider.clone(),
            id: choice.model.clone(),
        },
    }
}

impl Render for ModelField {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let role = self.role;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Select::new(&self.models)
                                .placeholder("Choose a model")
                                .search_placeholder("Find a model or a provider")
                                .accessibility_label(format!("Model of the {role}")),
                        ),
                    )
                    .when(self.has_levels && self.chosen != Choice::Shared, |row| {
                        row.child(
                            div().flex_none().w(px(210.)).child(
                                Select::new(&self.levels)
                                    .title_prefix(REASONING)
                                    .accessibility_label(format!("Reasoning of the {role}")),
                            ),
                        )
                    }),
            )
            .when(matches!(self.chosen, Choice::Another { .. }), |field| {
                field.child(Input::new(&self.id))
            })
    }
}
