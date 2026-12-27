//! The model of the conversation on screen, under its input.

use crate::{
    models::{self, LevelList, ModelList, REASONING, Row},
    project::Project,
};
use ferrus::bridge::ModelChoice;
use gpui::{Context, Entity, Pixels, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    select::{Select, SelectEvent},
};

const TEXT: Pixels = px(12.);
/// The arrow of the list, and the space around the text.
const FRAME: Pixels = px(34.);
const LONGEST: Pixels = px(300.);

pub struct ModelPicker {
    project: Entity<Project>,
    models: Entity<ModelList>,
    levels: Entity<LevelList>,
    /// What the lists show: the models, and the one in use.
    shown: (Vec<String>, Option<ModelChoice>),
    _events: [Subscription; 3],
}

impl ModelPicker {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let models = models::model_list(window, cx);
        let levels = models::level_list(window, cx);
        let _events = [
            cx.observe_in(&project, window, |this, _, window, cx| {
                this.follow(window, cx);
            }),
            cx.subscribe(&models, |this, _, event, cx| {
                if let SelectEvent::Confirm(Some(Row::Listed(model))) = event {
                    let model = model.clone();
                    this.choose(|choice| choice.model = model, cx);
                }
            }),
            cx.subscribe(&levels, |this, _, event, cx| {
                let SelectEvent::Confirm(row) = event;
                let level = models::level(row.as_ref());
                this.choose(|choice| choice.reasoning_effort = level, cx);
            }),
        ];
        let mut picker = Self {
            project,
            models,
            levels,
            shown: Default::default(),
            _events,
        };
        picker.follow(window, cx);
        picker
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        let used = project.model();
        if self.shown.0 == project.models && self.shown.1.as_ref() == used {
            return;
        }

        self.shown = (project.models.clone(), used.cloned());
        let (listed, used) = &self.shown;
        if let Some(used) = used {
            let rows = models::rows(listed, &used.model);
            let chosen = Row::Listed(used.model.clone());
            models::show_rows(&self.models, rows, &chosen, window, cx);
            let level = used.reasoning_effort.as_deref();
            models::show_level(&self.levels, level, window, cx);
        }
        cx.notify();
    }

    fn choose(&mut self, change: impl FnOnce(&mut ModelChoice), cx: &mut Context<Self>) {
        let Some(mut choice) = self.project.read(cx).model().cloned() else {
            return;
        };
        change(&mut choice);
        self.project
            .update(cx, |project, cx| project.choose_model(choice, cx));
    }
}

impl Render for ModelPicker {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Without settings there is nothing to choose from.
        let Some(used) = &self.shown.1 else {
            return div();
        };
        let level = used.reasoning_effort.as_deref();
        let level = format!("{REASONING}{}", level.unwrap_or(models::SERVER_DEFAULT));
        let width = |text: SharedString, window: &Window| {
            let run = window.text_style().to_run(text.len());
            let line = window.text_system().shape_line(text, TEXT, &[run], None);
            (line.width() + FRAME).min(LONGEST)
        };
        let list = |width: Pixels| div().flex_none().w(width);
        div()
            .flex()
            .gap_1()
            .child(
                list(width(used.model.clone().into(), window)).child(
                    Select::new(&self.models)
                        .small()
                        .appearance(false)
                        .text_size(TEXT)
                        .menu_width(px(340.))
                        .search_placeholder("Find a model")
                        .accessibility_label("Model of this conversation"),
                ),
            )
            .child(
                list(width(level.into(), window)).child(
                    Select::new(&self.levels)
                        .small()
                        .appearance(false)
                        .text_size(TEXT)
                        .title_prefix(REASONING)
                        .menu_width(px(170.))
                        .accessibility_label("Reasoning in this conversation"),
                ),
            )
    }
}
