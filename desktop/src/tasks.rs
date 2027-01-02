//! The project screen: the queue, questions waiting for an answer, and every task.

use crate::{
    milestones::{self, OpenChecks, StartMilestones},
    project::{Project, ask},
    specs::{OpenSpec, progress},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Command, ProjectState, Spec, Task};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    scroll::ScrollableElement,
    switch::Switch,
};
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
impl EventEmitter<StartMilestones> for Tasks {}
impl EventEmitter<OpenChecks> for Tasks {}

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

    /// Whether there is a task that was not added.
    pub fn has_draft(&self, cx: &App) -> bool {
        !self.draft.read(cx).value().trim().is_empty()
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
        let running = state.queue_running;
        let waiting = state.tasks.iter().filter(|task| is_open(task)).count();
        let text = match (running, waiting) {
            (true, 0) => "Running. New tasks start by themselves.".into(),
            (true, count) if state.limits.parallel_tasks > 1 => format!(
                "Running. {count} to finish, up to {} at the same time.",
                state.limits.parallel_tasks
            ),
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
                            .disabled(!state.can_run_tasks() && !running)
                            .on_change(cx.listener(|this, running: &bool, _, cx| {
                                let command = Command::SetQueue { running: *running };
                                this.project
                                    .update(cx, |project, cx| project.order(command, cx));
                            })),
                    ),
            )
            .child(ui::hint(
                "Nano works on each task in its own worktree. What passes the checks goes into your files, and you can look at the changes of every task.",
                cx,
            ))
            .children(milestones::setup(state, &self.project, cx))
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

    /// The tasks that the current specification does not show, the newest first.
    fn others(&self, state: &ProjectState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.colors();
        let current = state.spec.as_ref().map(|spec| &spec.path);
        let tasks: Vec<_> = state
            .tasks
            .iter()
            .rev()
            .filter(|task| current.is_none() || task.spec_path.as_ref() != current)
            .collect();
        if tasks.is_empty() {
            let nothing = state.tasks.is_empty() && current.is_none();
            let hint = nothing.then(|| ui::hint("No tasks yet.", cx).into_any_element());
            return Vec::from_iter(hint);
        }

        let caption = if current.is_some() {
            "Other tasks"
        } else {
            "Tasks"
        };
        let rows = tasks.into_iter().enumerate().map(|(index, task)| {
            let id = task.id.clone();
            div()
                .id(("task", index))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(9.))
                .when(index > 0, |row| row.border_t_1())
                .border_color(colors.border_soft)
                .cursor_pointer()
                .hover(|row| row.bg(colors.hover))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(70.))
                        .flex()
                        .child(milestones::task_state(task, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.bright)
                        .child(ui::plain(&task.title)),
                )
                .children(milestones::task_end(task, cx))
        });
        let list = div()
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel)
            .overflow_hidden()
            .children(rows);
        vec![
            ui::caption(caption, cx).pt_2().into_any_element(),
            list.into_any_element(),
        ]
    }
}

/// Whether there is still something to do in this task.
pub fn is_open(task: &Task) -> bool {
    !matches!(task.status.as_str(), "complete" | "failed" | "reset")
}

/// The specification the project works on now.
fn current_spec(spec: &Spec, state: &ProjectState, cx: &mut Context<Tasks>) -> AnyElement {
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
        .children(milestones::rows(&spec.path, &spec.milestones, state, cx))
        .when(done > 0 && done == spec.milestones.len(), |card| {
            card.child(ui::hint(
                "All milestones are done. Open the specification to have the whole change reviewed, or to archive it.",
                cx,
            ))
        })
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
                .children(
                    state
                        .spec
                        .as_ref()
                        .map(|spec| current_spec(spec, &state, cx)),
                )
                .children(self.others(&state, cx)),
        };
        div()
            .id("tasks")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().justify_center().p_6().child(column))
    }
}
