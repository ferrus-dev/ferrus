//! The milestones of a specification, with the tasks that work on them and the buttons to start more.

use crate::{project::Project, tasks::OpenTask, theme::Colors, ui};
use ferrus::bridge::{Command, Milestone, ProjectState, Task};
use gpui::{AnyElement, App, Context, Entity, EventEmitter, SharedString, div, prelude::*, px};
use gpui_component::{Disableable, button::Button};

/// Nano is to prepare a task for each of these milestones.
#[derive(Clone)]
pub struct StartMilestones {
    /// The specification they are in.
    pub path: String,
    pub milestones: Vec<Milestone>,
}

/// One line for each milestone, and one to start all that are ready.
pub fn rows<V>(
    path: &str,
    milestones: &[Milestone],
    state: &ProjectState,
    cx: &mut Context<V>,
) -> Vec<AnyElement>
where
    V: EventEmitter<StartMilestones> + EventEmitter<OpenTask>,
{
    let blocker = blocker(state);
    let mut rows: Vec<_> = milestones
        .iter()
        .enumerate()
        .map(|(index, milestone)| {
            let tasks = tasks_of(path, milestone, &state.tasks)
                .map(|task| task_badge(index, task, cx))
                .collect::<Vec<_>>();
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_h(px(24.))
                .text_size(px(13.))
                .child(milestone_state(milestone, cx))
                .child(div().flex_1().min_w_0().child(milestone.title.clone()))
                .children(tasks)
                .when(milestone.can_start(), |row| {
                    let start = ui::small_button(("start", index), "Start");
                    row.child(start_button(
                        start,
                        path,
                        vec![milestone.clone()],
                        blocker,
                        cx,
                    ))
                })
                .into_any_element()
        })
        .collect();

    let ready: Vec<_> = milestones
        .iter()
        .filter(|milestone| milestone.can_start())
        .cloned()
        .collect();
    if ready.len() > 1 {
        let start = ui::main_button("start-all", format!("Start all {}", ready.len()));
        rows.push(
            div()
                .flex()
                .items_center()
                .gap_3()
                .pt_1()
                .child(
                    ui::hint(
                        "Nano writes a task for each milestone, and you approve it before it is queued.",
                        cx,
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(start_button(start, path, ready, blocker, cx))
                .into_any_element(),
        );
    }
    rows
}

fn start_button<V: EventEmitter<StartMilestones>>(
    button: Button,
    path: &str,
    milestones: Vec<Milestone>,
    blocker: Option<&'static str>,
    cx: &mut Context<V>,
) -> Button {
    let path = path.to_owned();
    match blocker {
        Some(blocker) => button.disabled(true).tooltip(blocker),
        None => button
            .tooltip("Nano writes the task, and you approve it")
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(StartMilestones {
                    path: path.clone(),
                    milestones: milestones.clone(),
                });
            })),
    }
}

fn blocker(state: &ProjectState) -> Option<&'static str> {
    match (state.git, state.graph_enabled) {
        (false, _) => Some("Tasks need a Git repository"),
        (true, false) => Some("Tasks need the repository graph"),
        (true, true) => None,
    }
}

fn tasks_of<'a>(
    path: &'a str,
    milestone: &'a Milestone,
    tasks: &'a [Task],
) -> impl Iterator<Item = &'a Task> {
    tasks.iter().filter(move |task| {
        task.spec_path.as_deref() == Some(path)
            && task.milestone_id.as_deref() == Some(&*milestone.id)
    })
}

fn task_badge<V: EventEmitter<OpenTask>>(
    index: usize,
    task: &Task,
    cx: &mut Context<V>,
) -> AnyElement {
    let colors = cx.colors();
    let id = task.id.clone();
    ui::badge(task.id.clone(), ui::status_color(&task.status, cx), cx)
        .id(SharedString::from(format!("{index}-{id}")))
        .cursor_pointer()
        .hover(|badge| badge.bg(colors.hover))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
        .into_any_element()
}

fn milestone_state(milestone: &Milestone, cx: &App) -> gpui::Div {
    let colors = cx.colors();
    let (name, color) = match milestone {
        Milestone {
            completed: true, ..
        } => ("done", colors.green),
        Milestone { task: Some(_), .. } => ("started", colors.accent),
        Milestone { ready: true, .. } => ("ready", colors.accent),
        _ => ("waiting", colors.dim),
    };
    ui::badge(name, color, cx)
}

/// What the project lacks to run tasks, each with the button that sets it up.
pub fn setup(state: &ProjectState, project: &Entity<Project>, cx: &App) -> Vec<AnyElement> {
    let step = |id: &'static str, text: &'static str, label: &'static str, command: Command| {
        let project = project.clone();
        ui::callout(cx.colors().amber, cx)
            .flex_row()
            .items_center()
            .gap_3()
            .child(div().flex_1().min_w_0().text_size(px(12.5)).child(text))
            .child(ui::small_button(id, label).on_click(move |_, _, cx| {
                project.update(cx, |project, cx| project.order(command.clone(), cx));
            }))
            .into_any_element()
    };
    let mut steps = Vec::new();
    if !state.git {
        steps.push(step(
            "git",
            "This folder is not in a Git repository. Tasks need one: Nano works on each in a worktree of its own.",
            "Run git init",
            Command::InitGit,
        ));
    }
    if !state.graph_enabled {
        steps.push(step(
            "graph",
            "Nano reviews the exact files a task submitted, and the repository graph keeps them. It is off in ferrus.toml.",
            "Turn on",
            Command::EnableGraph,
        ));
    }
    steps
}
