//! The project screen: the queue, questions waiting for an answer, and every task.

use crate::{
    project::{Project, ask},
    specs::{OpenSpec, progress},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Command, ProjectState, Spec, Task};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::{
    Disableable, Icon, Sizable,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    scroll::ScrollableElement,
    switch::Switch,
};
use gpui_kit_assets::IconName;
use std::collections::HashMap;

pub struct Tasks {
    project: Entity<Project>,
    draft: Entity<TextareaState>,
    /// One input for each question on screen, by task.
    answers: HashMap<String, (Entity<InputState>, Subscription)>,
    adding: bool,
    _subscriptions: Vec<Subscription>,
}

/// A task was chosen.
pub struct OpenTask(pub String);

impl EventEmitter<OpenTask> for Tasks {}
impl EventEmitter<OpenSpec> for Tasks {}

impl Tasks {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 14)
                .placeholder("What should be done, and how to tell that it is done")
        });
        Self {
            _subscriptions: vec![
                cx.observe_in(&project, window, |this, _, window, cx| {
                    this.keep_answers(window, cx);
                    cx.notify();
                }),
                cx.observe(&draft, |_, _, cx| cx.notify()),
            ],
            project,
            draft,
            answers: HashMap::new(),
            adding: false,
        }
    }

    fn keep_answers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let questions: Vec<_> = self
            .project
            .read(cx)
            .state
            .iter()
            .flat_map(|state| &state.questions)
            .map(|question| question.task_id.clone())
            .collect();
        self.answers.retain(|task, _| questions.contains(task));
        for task in questions {
            if self.answers.contains_key(&task) {
                continue;
            }
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Your answer"));
            let id = task.clone();
            let enter = cx.subscribe(&input, move |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.answer(&id, cx);
                }
            });
            self.answers.insert(task, (input, enter));
        }
    }

    fn answer(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let Some((input, _)) = self.answers.get(task_id) else {
            return;
        };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let command = Command::AnswerQuestion {
            task_id: task_id.into(),
            text,
        };
        self.project
            .update(cx, |project, cx| project.order(command, cx));
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let description = self.draft.read(cx).value().trim().to_owned();
        if description.is_empty() || self.adding {
            return;
        }
        self.adding = true;
        ask(
            &self.project,
            Command::EnqueueTask { description },
            window,
            cx,
            |this, result, window, cx| {
                this.adding = false;
                match result {
                    Ok(_) => this
                        .draft
                        .update(cx, |draft, cx| draft.set_value("", window, cx)),
                    Err(error) => ui::complain(error, window, cx),
                }
            },
        );
        cx.notify();
    }

    fn queue(&self, state: &ProjectState, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let running = state.queue_running;
        let waiting = state
            .tasks
            .iter()
            .filter(|task| !matches!(task.status.as_str(), "complete" | "failed"))
            .count();
        let text = match (running, waiting) {
            (true, 0) => "Running. New tasks start by themselves.".into(),
            (true, count) => format!("Running. {count} to finish."),
            (false, 0) => "Stopped. Nothing is waiting.".into(),
            (false, count) => format!("Stopped. {count} waiting."),
        };
        ui::card(cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .child(ui::heading("Queue", cx))
                            .child(ui::hint(text, cx)),
                    )
                    .child(
                        Switch::new("queue")
                            .checked(running)
                            .accessibility_label("Run the queue")
                            .disabled(!state.graph_enabled && !running)
                            .on_change(cx.listener(|this, running: &bool, _, cx| {
                                let command = Command::SetQueue {
                                    running: *running,
                                    model: None,
                                };
                                this.project
                                    .update(cx, |project, cx| project.order(command, cx));
                            })),
                    ),
            )
            .child(ui::hint(
                "Nano works on each task in its own worktree, runs the checks, and reviews the result before it reaches your files.",
                cx,
            ))
            .when(!state.graph_enabled, |card| {
                card.child(
                    ui::callout(colors.amber, cx)
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(div().flex_1().min_w_0().text_size(px(12.5)).child(
                            "Nano reviews the exact files a task submitted, and the repository graph keeps them. It is off in ferrus.toml.",
                        ))
                        .child(ui::small_button("graph", "Turn on").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.project.update(cx, |project, cx| {
                                    project.order(Command::EnableGraph, cx);
                                });
                            },
                        ))),
                )
            })
            .into_any_element()
    }

    fn new_task(&self, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.draft.read(cx).value().trim().is_empty();
        ui::card(cx)
            .child(ui::heading("New task", cx))
            .child(Textarea::new(&self.draft))
            .child(
                div().flex().justify_end().child(
                    ui::main_button("add", "Add to the queue")
                        .loading(self.adding)
                        .disabled(empty || self.adding)
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn questions(&self, state: &ProjectState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.colors();
        state
            .questions
            .iter()
            .enumerate()
            .filter_map(|(index, question)| {
                let (input, _) = self.answers.get(&question.task_id)?;
                let task_id = question.task_id.clone();
                Some(
                    ui::callout(colors.amber, cx)
                        .child(ui::caption(format!("{} asks", question.task_id), cx))
                        .child(div().child(question.text.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().child(Input::new(input)))
                                .child(ui::main_button(("answer", index), "Answer").on_click(
                                    cx.listener(move |this, _, _, cx| this.answer(&task_id, cx)),
                                )),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn list(&self, state: &ProjectState, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        if state.tasks.is_empty() {
            return ui::hint("No tasks yet.", cx).into_any_element();
        }
        let rows = state.tasks.iter().rev().enumerate().map(|(index, task)| {
            let id = task.id.clone();
            div()
                .id(("task", index))
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py(px(9.))
                .when(index > 0, |row| row.border_t_1())
                .border_color(colors.border_soft)
                .cursor_pointer()
                .hover(|row| row.bg(colors.hover))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
                .children(row(task, cx))
        });
        div()
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel)
            .overflow_hidden()
            .children(rows)
            .into_any_element()
    }
}

fn row(task: &Task, cx: &App) -> Vec<AnyElement> {
    let colors = cx.colors();
    let mut attempts = Vec::new();
    if task.check_retries > 0 {
        attempts.push(format!("{} failed checks", task.check_retries));
    }
    if task.review_cycles > 0 {
        attempts.push(format!("{} returned", task.review_cycles));
    }
    vec![
        ui::mono(task.id.clone(), cx)
            .flex_none()
            .text_color(colors.dim)
            .into_any_element(),
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(colors.bright)
            .child(SharedString::from(task.title.clone()))
            .into_any_element(),
        ui::hint(attempts.join(", "), cx).into_any_element(),
        ui::badge(
            ui::status_name(&task.status),
            ui::status_color(&task.status, cx),
            cx,
        )
        .into_any_element(),
        Icon::new(IconName::ChevronRight)
            .xsmall()
            .text_color(colors.dim)
            .into_any_element(),
    ]
}

/// The specification the project works on now.
fn milestones(spec: &Spec, cx: &mut Context<Tasks>) -> AnyElement {
    let done = spec.milestones.iter().filter(|m| m.completed).count();
    let path = spec.path.clone();
    ui::card(cx)
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    ui::heading(spec.title.clone(), cx)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(progress(done, spec.milestones.len(), cx))
                .child(
                    ui::small_button("open-spec", "Open")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSpec(path.clone())))),
                ),
        )
        .children(spec.milestones.iter().map(|milestone| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.))
                .child(ui::milestone_state(milestone, cx))
                .child(div().flex_1().min_w_0().child(milestone.title.clone()))
        }))
        .into_any_element()
}

impl Render for Tasks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.project.read(cx).state.clone();
        let column = div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4();
        let column = match state {
            None => column.child(ui::hint("Reading the project...", cx)),
            Some(state) => column
                .children(self.questions(&state, cx))
                .child(self.queue(&state, cx))
                .child(self.new_task(cx))
                .children(state.spec.as_ref().map(|spec| milestones(spec, cx)))
                .child(ui::caption("Tasks", cx).pt_2())
                .child(self.list(&state, cx)),
        };
        div()
            .id("tasks")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().justify_center().p_6().child(column))
    }
}
