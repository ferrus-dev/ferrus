//! A number of `ferrus.toml`, with buttons for one more and one less. It is saved by itself.

use super::explained;
use crate::{
    project::{Project, ask},
    ui,
};
use ferrus::bridge::{Command, Limit};
use gpui::{Context, Entity, Subscription, Task, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    input::{InputEvent, InputState, NumberInput},
};
use std::time::Duration;

/// The user goes on typing, or presses a button again.
const PAUSE: Duration = Duration::from_millis(600);
const WIDTH: f32 = 132.;

pub struct LimitField {
    project: Entity<Project>,
    limit: Limit,
    label: &'static str,
    about: &'static str,
    input: Entity<InputState>,
    /// What is in `ferrus.toml`. Until the number differs it follows the file.
    saved: Option<u64>,
    /// Waits for the pause. A new one takes its place.
    saving: Task<()>,
    _events: [Subscription; 2],
}

impl LimitField {
    pub fn new(
        project: Entity<Project>,
        (limit, label, about): (Limit, &'static str, &'static str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let range = limit.range();
        let step = match limit {
            Limit::FeedbackLines => 5.,
            Limit::LeaseSeconds => 30.,
            _ => 1.,
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .step(step)
                .validate(|text, _| text.bytes().all(|byte| byte.is_ascii_digit()))
                .min(*range.start() as f64)
                .max(*range.end() as f64)
        });
        let mut field = Self {
            _events: [
                cx.observe_in(&project, window, |this, _, window, cx| {
                    this.follow(window, cx);
                }),
                cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                    InputEvent::Change => this.save_soon(window, cx),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Blur => this.leave(window, cx),
                    InputEvent::Focus => {}
                }),
            ],
            project,
            limit,
            label,
            about,
            input,
            saved: None,
            saving: Task::ready(()),
        };
        field.follow(window, cx);
        field
    }

    /// Show what the project has now, unless the user is changing it.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.project.read(cx).state.as_ref();
        let Some(now) = state.map(|state| state.limits.get(self.limit)) else {
            return;
        };
        if self.saved == Some(now) {
            return;
        }

        let is_untouched = self.saved.is_none() || self.value(cx) == self.saved;
        self.saved = Some(now);
        if is_untouched {
            self.show(window, cx);
        }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.saved.map(|saved| saved.to_string());
        self.input.update(cx, |input, cx| {
            input.set_value(text.unwrap_or_default(), window, cx);
        });
        cx.notify();
    }

    fn value(&self, cx: &gpui::App) -> Option<u64> {
        self.input.read(cx).value().trim().parse().ok()
    }

    fn save_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update_in(cx, |this, window, cx| this.save(window, cx));
        });
        cx.notify();
    }

    /// The input has brought the number into its range. Without one the saved number comes back.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.value(cx).is_none() {
            self.show(window, cx);
        }
        self.save(window, cx);
    }

    /// A number out of the range can be the beginning of another one, so it only waits.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = Task::ready(());
        let limit = self.limit;
        let value = self
            .value(cx)
            .filter(|value| self.saved != Some(*value) && limit.range().contains(value));
        let Some(value) = value else {
            return;
        };
        let before = self.saved.replace(value);
        let command = Command::SetLimit { limit, value };
        let project = self.project.clone();
        ask(
            &project,
            command,
            window,
            cx,
            move |this: &mut Self, answer, window, cx| {
                let Err(error) = answer else {
                    return;
                };
                // The user may have changed it again since.
                if this.saved == Some(value) {
                    let is_untouched = this.value(cx) == this.saved;
                    this.saved = before;
                    if is_untouched {
                        this.show(window, cx);
                    }
                }
                ui::complain(error, window, cx);
            },
        );
    }
}

impl Render for LimitField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let range = self.limit.range();
        let value = self.value(cx);
        let is_outside = value.is_some_and(|value| !range.contains(&value));
        let problem = is_outside.then(|| format!("{} to {}", range.start(), range.end()));
        let input = NumberInput::new(&self.input)
            .small()
            .accessibility_label(self.label);
        explained(
            self.label,
            self.about,
            div().w(px(WIDTH)).child(input),
            problem,
            cx,
        )
    }
}
