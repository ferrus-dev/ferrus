//! One specification: its text, its milestones, and the tasks that worked on them.

use crate::{
    project::{Project, ask},
    specs::{Seen, archived_badge, progress},
    tasks::OpenTask,
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Answer, Command, Milestone, SpecDetails, Task};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable, Icon, button::Button, scroll::ScrollableElement, text::TextView,
};
use gpui_kit_assets::IconName;

pub struct SpecView {
    project: Entity<Project>,
    path: String,
    details: Option<Result<SpecDetails, String>>,
    seen: Seen,
    _project: Subscription,
}

impl EventEmitter<OpenTask> for SpecView {}

/// The specification is to be archived.
pub struct ArchiveSpec {
    pub path: String,
    pub title: String,
}

impl EventEmitter<ArchiveSpec> for SpecView {}

impl SpecView {
    pub fn new(
        project: Entity<Project>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            _project: cx.observe_in(&project, window, |this, project, window, cx| {
                let state = project.read(cx).state.as_ref();
                if state.is_some_and(|state| Seen::of(state) != this.seen) {
                    this.read(window, cx);
                }
                cx.notify();
            }),
            project,
            path,
            details: None,
            seen: Seen::default(),
        };
        view.read(window, cx);
        view
    }

    pub fn title(&self) -> Option<&str> {
        let details = self.details.as_ref()?.as_ref().ok()?;
        Some(&details.title)
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.project.read(cx).state.as_ref();
        self.seen = state.map(Seen::of).unwrap_or_default();
        let command = Command::ReadSpec {
            path: self.path.clone(),
        };
        ask(&self.project, command, window, cx, |this, answer, _, _| {
            this.details = Some(match answer {
                Ok(Answer::Spec { spec }) => Ok(spec),
                Ok(_) => Err("ferrus did not return the specification".into()),
                Err(error) => Err(error),
            });
        });
    }

    fn archive_button(&self, spec: &SpecDetails, cx: &mut Context<Self>) -> Button {
        let title = spec.title.clone();
        let button = ui::small_button("archive", "Archive")
            .icon(Icon::new(IconName::Archive))
            .disabled(spec.archive_blocker.is_some());
        match &spec.archive_blocker {
            Some(blocker) => button.tooltip(format!("Cannot be archived yet: {blocker}")),
            None => button
                .tooltip("Nano sums up what was delivered, and you approve it")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.emit(ArchiveSpec {
                        path: this.path.clone(),
                        title: title.clone(),
                    });
                })),
        }
    }

    fn milestones(
        &self,
        milestones: &[Milestone],
        tasks: &[Task],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let colors = cx.colors();
        let rows: Vec<_> = milestones
            .iter()
            .enumerate()
            .map(|(index, milestone)| {
                let tasks = tasks.iter().filter(|task| {
                    task.spec_path.as_ref() == Some(&self.path)
                        && task.milestone_id.as_ref() == Some(&milestone.id)
                });
                let tasks = tasks.map(|task| {
                    let id = task.id.clone();
                    ui::badge(task.id.clone(), ui::status_color(&task.status, cx), cx)
                        .id(SharedString::from(format!("{index}-{id}")))
                        .cursor_pointer()
                        .hover(|badge| badge.bg(colors.hover))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
                });
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(13.))
                    .child(ui::milestone_state(milestone, cx))
                    .child(div().flex_1().min_w_0().child(milestone.title.clone()))
                    .children(tasks)
            })
            .collect();
        (!rows.is_empty()).then(|| {
            ui::card(cx)
                .child(ui::caption("Milestones", cx))
                .children(rows)
                .into_any_element()
        })
    }
}

impl Render for SpecView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let column = div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4();
        let column = match self.details.clone() {
            None => column.child(ui::hint("Reading the specification...", cx)),
            Some(Err(error)) => column.child(ui::callout(colors.danger, cx).child(error)),
            Some(Ok(spec)) => {
                let state = self.project.read(cx).state.as_ref();
                let tasks = state.map(|state| state.tasks.clone()).unwrap_or_default();
                let completed = spec.milestones.iter().filter(|item| item.completed).count();
                let head = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        ui::heading(spec.title.clone(), cx)
                            .min_w_0()
                            .text_size(px(17.)),
                    )
                    .child(progress(completed, spec.milestones.len(), cx))
                    .children(
                        spec.archived_at
                            .as_deref()
                            .map(|time| archived_badge(time, cx)),
                    )
                    .when(spec.archived_at.is_none(), |head| {
                        head.child(div().flex_1())
                            .child(self.archive_button(&spec, cx))
                    });
                let file = ui::mono(spec.path.clone(), cx).text_color(colors.dim);
                column
                    .child(div().child(head).child(file))
                    .children(self.milestones(&spec.milestones, &tasks, cx))
                    .child(
                        ui::card(cx).p_5().child(
                            TextView::markdown(SharedString::from(spec.path), spec.text)
                                .selectable(true),
                        ),
                    )
            }
        };
        div()
            .id("spec")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().justify_center().p_6().child(column))
    }
}
