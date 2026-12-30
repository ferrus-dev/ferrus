//! The model of the conversation on screen, under its input.

use crate::{
    models::{self, Choice, LevelList, ModelList, REASONING},
    project::Project,
};
use ferrus::bridge::{ModelChoice, Provider};
use gpui::{Context, Entity, Pixels, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    select::{Select, SelectEvent},
};

const TEXT: Pixels = px(12.);
/// The arrow of the list, and the space around the text.
const FRAME: Pixels = px(38.);
const LONGEST: Pixels = px(360.);

pub struct ModelPicker {
    project: Entity<Project>,
    models: Entity<ModelList>,
    levels: Entity<LevelList>,
    /// What the lists show: the providers, and the model in use.
    shown: (Vec<Provider>, Option<ModelChoice>),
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
                if let SelectEvent::Confirm(Some(Choice::Model { provider, id })) = event {
                    let chosen = ModelChoice {
                        provider: provider.clone(),
                        model: id.clone(),
                        reasoning_effort: None,
                    };
                    // The new model may not have the level of the last one.
                    let levels = models::levels(&this.shown.0, &chosen);
                    this.choose(
                        |choice| {
                            let level = choice.reasoning_effort.take();
                            *choice = chosen;
                            choice.reasoning_effort = level.filter(|level| levels.contains(level));
                        },
                        cx,
                    );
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
        let providers = project.models.as_ref();
        let providers = providers.map_or(&[][..], |settings| &settings.providers);
        if self.shown.0 == providers && self.shown.1.as_ref() == used {
            return;
        }

        self.shown = (providers.to_vec(), used.cloned());
        let (providers, used) = &self.shown;
        if let Some(used) = used {
            let groups = models::groups(providers, Some(used), false);
            let chosen = Choice::Model {
                provider: models::home(used).to_owned(),
                id: used.model.clone(),
            };
            models::show_groups(&self.models, groups, &chosen, window, cx);
            let levels = models::levels(providers, used);
            let level = used.reasoning_effort.as_deref();
            models::show_levels(&self.levels, &levels, level, window, cx);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Without settings there is nothing to choose from.
        let Some(used) = &self.shown.1 else {
            return div();
        };
        let level = used.reasoning_effort.as_deref();
        let level = format!("{REASONING}{}", level.unwrap_or(models::DEFAULT_LEVEL));
        let settings = self.project.read(cx).models.as_ref();
        let name = models::name(settings, used);
        let origin = models::origin(settings, used);
        let width = |text: SharedString, window: &Window| {
            let run = window.text_style().to_run(text.len());
            let line = window.text_system().shape_line(text, TEXT, &[run], None);
            line.width()
        };
        let origin = origin.map(|origin| models::ORIGIN_GAP + width(origin.into(), window));
        let name = width(name.into(), window) + origin.unwrap_or_default();
        let level = width(level.into(), window);
        let list = |text: Pixels| div().flex_none().w((text + FRAME).min(LONGEST));
        div()
            .flex()
            .gap_1()
            .child(
                list(name).child(
                    Select::new(&self.models)
                        .small()
                        .appearance(false)
                        .text_size(TEXT)
                        .menu_width(px(340.))
                        .search_placeholder("Find a model or a provider")
                        .accessibility_label("Model of this conversation"),
                ),
            )
            .child(
                list(level).child(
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
