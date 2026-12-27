//! One role's model and reasoning, chosen from what the server lists or entered.

use crate::models::{self, LevelList, ModelList, REASONING, Row};
use ferrus::bridge::ModelChoice;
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
    /// It has none, and uses the Executor's.
    shared: bool,
    /// The ID of the model, chosen or entered.
    id: Entity<InputState>,
    models: Entity<ModelList>,
    levels: Entity<LevelList>,
    /// The user enters the ID although there is a list.
    entering: bool,
    looking: bool,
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
            shared: optional,
            _choice: cx.subscribe_in(&models, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(row)) = event else {
                    return;
                };
                this.shared = *row == Row::Shared;
                this.entering = *row == Row::Another;
                let id = this.id.clone();
                match row {
                    Row::Listed(model) => {
                        id.update(cx, |id, cx| id.set_value(model.clone(), window, cx));
                    }
                    Row::Another => id.update(cx, |id, cx| id.focus(window, cx)),
                    Row::Shared => {}
                }
                cx.notify();
            }),
            id: cx.new(|cx| InputState::new(window, cx).placeholder("The ID of the model")),
            levels: models::level_list(window, cx),
            models,
            entering: false,
            looking: false,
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
        self.shared = shared;
        self.entering = false;
        self.id
            .update(cx, |id, cx| id.set_value(choice.model.clone(), window, cx));
        let level = choice.reasoning_effort.as_deref();
        models::show_level(&self.levels, level, window, cx);
        cx.notify();
    }

    /// Offer these models. `None` means the server is being asked.
    pub fn list(&mut self, listed: Option<&[String]>, window: &mut Window, cx: &mut Context<Self>) {
        self.looking = listed.is_none();
        cx.notify();
        let Some(listed) = listed else {
            return;
        };

        let id = self.id.read(cx).value().trim().to_owned();
        // There was no list before.
        self.entering &= listed.is_empty() || !id.is_empty();
        let rows = self
            .optional
            .then_some(Row::Shared)
            .into_iter()
            .chain(models::rows(listed, &id))
            .chain([Row::Another])
            .collect();
        let chosen = if self.shared {
            Row::Shared
        } else if self.entering {
            Row::Another
        } else {
            Row::Listed(id)
        };
        models::show_rows(&self.models, rows, &chosen, window, cx);
        // Nothing to choose from, and nothing chosen before.
        self.entering |= listed.is_empty() && !self.shared && chosen == Row::Listed(String::new());
    }

    /// The model as it stands in the form, or `None` for the Executor's.
    pub fn value(&self, cx: &App) -> Option<ModelChoice> {
        (!self.shared).then(|| ModelChoice {
            model: self.id.read(cx).value().trim().into(),
            reasoning_effort: models::level(self.levels.read(cx).selected_value()),
        })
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
                                .placeholder(if self.looking {
                                    "Asking the server for its models..."
                                } else {
                                    "Choose a model"
                                })
                                .search_placeholder("Find a model")
                                .accessibility_label(format!("Model of the {role}")),
                        ),
                    )
                    .when(self.has_levels && !self.shared, |row| {
                        row.child(
                            div().flex_none().w(px(210.)).child(
                                Select::new(&self.levels)
                                    .title_prefix(REASONING)
                                    .accessibility_label(format!("Reasoning of the {role}")),
                            ),
                        )
                    }),
            )
            .when(self.entering, |field| field.child(Input::new(&self.id)))
    }
}
