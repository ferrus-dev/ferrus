//! The milestones of a specification, with the tasks that work on them and the buttons to start more.

use crate::{project::Project, tasks::OpenTask, theme::Colors, ui};
use ferrus::bridge::{Command, GraphSwitch, Milestone, ProjectState, Task};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, SharedString, Stateful,
    Window, div, prelude::*, px,
};
use gpui_component::{Disableable, Icon, Sizable, button::Button};
use gpui_kit_assets::IconName;

/// Nano is to prepare a task for each of these milestones.
#[derive(Clone)]
pub struct StartMilestones {
    /// The specification they are in.
    pub path: String,
    pub milestones: Vec<Milestone>,
}

/// The checks of the project are to be set.
pub struct OpenChecks;

/// One line for each milestone, and one to start all that are ready. Under them, apart, the other
/// tasks of the specification. A line with a task opens it.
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
            let title = ui::plain(&milestone.title);
            let mut tasks: Vec<_> = tasks_of(path, milestone, &state.tasks).collect();
            // The last one says how it is now. The others failed before it.
            if let Some(task) = tasks.pop() {
                let earlier: Vec<_> = tasks
                    .into_iter()
                    .map(|task| task_badge(index, task, cx))
                    .collect();
                let badge = if milestone.completed {
                    milestone_state(milestone, cx)
                } else {
                    task_state(task, cx)
                };
                return task_line(badge, title, task, cx)
                    .children(earlier)
                    .when(milestone.can_start(), |row| {
                        let again = ui::small_button(("start", index), "New task");
                        let milestones = vec![milestone.clone()];
                        row.child(start_button(again, path, milestones, blocker, cx))
                    })
                    .children(task_end(task, cx))
                    .into_any_element();
            }

            line(milestone_state(milestone, cx), title)
                .when(milestone.can_start(), |row| {
                    let start = ui::small_button(("start", index), "Start");
                    let milestones = vec![milestone.clone()];
                    row.child(start_button(start, path, milestones, blocker, cx))
                })
                .into_any_element()
        })
        .collect();
    let ready: Vec<_> = milestones
        .iter()
        .filter(|milestone| {
            milestone.can_start() && tasks_of(path, milestone, &state.tasks).next().is_none()
        })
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
    // What a review, failed checks, or comments of the user added to the specification.
    let others: Vec<_> = state
        .tasks
        .iter()
        .filter(|task| task.spec_path.as_deref() == Some(path) && !has_line(task, milestones))
        .collect();
    if !others.is_empty() && !rows.is_empty() {
        let line = div().my_1().border_t_1().border_color(cx.colors().border);
        rows.push(line.into_any_element());
    }
    rows.extend(others.into_iter().map(|task| {
        task_line(task_state(task, cx), ui::plain(&task.title), task, cx)
            .children(task_end(task, cx))
            .into_any_element()
    }));
    rows
}

/// Whether the line of a milestone shows this task.
fn has_line(task: &Task, milestones: &[Milestone]) -> bool {
    let id = task.milestone_id.as_ref();
    id.is_some_and(|id| milestones.iter().any(|milestone| milestone.id == *id))
}

fn line(badge: Div, title: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(28.))
        .px_2()
        .mx(px(-8.))
        .rounded(px(7.))
        .text_size(px(13.))
        .child(div().flex_none().min_w(px(70.)).flex().child(badge))
        .child(div().flex_1().min_w_0().truncate().child(title))
}

/// A line that opens its task.
fn task_line<V: EventEmitter<OpenTask>>(
    badge: Div,
    title: String,
    task: &Task,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let colors = cx.colors();
    let id = task.id.clone();
    line(badge, title)
        .id(SharedString::from(format!("line-{id}")))
        .cursor_pointer()
        .hover(|row| row.bg(colors.hover))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
}

/// The end of a line that opens a task: how often it came back, and its ID.
pub fn task_end(task: &Task, cx: &App) -> Vec<AnyElement> {
    let colors = cx.colors();
    let mut attempts = Vec::new();
    if task.check_retries > 0 {
        attempts.push(format!("{} failed checks", task.check_retries));
    }
    if task.review_cycles > 0 {
        attempts.push(format!("{} returned", task.review_cycles));
    }
    vec![
        ui::hint(attempts.join(", "), cx)
            .flex_none()
            .into_any_element(),
        ui::mono(task.id.clone(), cx)
            .flex_none()
            .text_color(colors.dim)
            .into_any_element(),
        Icon::new(IconName::ChevronRight)
            .xsmall()
            .text_color(colors.dim)
            .into_any_element(),
    ]
}

pub fn task_state(task: &Task, cx: &App) -> Div {
    let name = match task.status.as_str() {
        "complete" => "done".into(),
        "pending" => "queued".into(),
        status => ui::task_status_name(status),
    };
    ui::badge(name, ui::status_color(&task.status, cx), cx)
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
                cx.stop_propagation();
                cx.emit(StartMilestones {
                    path: path.clone(),
                    milestones: milestones.clone(),
                });
            })),
    }
}

fn blocker(state: &ProjectState) -> Option<&'static str> {
    (!state.can_run_tasks()).then_some("Tasks need a Git repository")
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
        .on_click(cx.listener(move |_, _, _, cx| {
            // The line it is in opens another task.
            cx.stop_propagation();
            cx.emit(OpenTask(id.clone()));
        }))
        .into_any_element()
}

fn milestone_state(milestone: &Milestone, cx: &App) -> Div {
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

/// What the project lacks for its tasks, with the button that sets it up where there is one.
pub fn setup<V: EventEmitter<OpenChecks>>(
    state: &ProjectState,
    project: &Entity<Project>,
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let order = |command: Command| {
        let project = project.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            project.update(cx, |project, cx| project.order(command.clone(), cx));
        }
    };
    let mut steps = Vec::new();
    if !state.git {
        steps.push(step(
            "This folder is not in a Git repository. Tasks need one: Nano works on each in a worktree of its own.",
            ui::small_button("git", "Run git init").on_click(order(Command::InitGit)),
            cx,
        ));
    }
    if !state.graph.enabled {
        steps.push(step(
            "The repository graph helps Nano to find its way in a large project. It is off in ferrus.toml.",
            ui::small_button("graph", "Turn on").on_click(order(Command::SetGraph {
                switch: GraphSwitch::Enabled,
                on: true,
            })),
            cx,
        ));
    }
    steps.extend(no_checks(state, cx));
    steps
}

/// Says that nothing tests the work, and leads to where that changes.
pub fn no_checks<V: EventEmitter<OpenChecks>>(
    state: &ProjectState,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    (!state.has_checks).then(|| {
        step(
            "The project has no checks, so nothing tests the work of a task before it reaches your files.",
            ui::small_button("set-checks", "Set up checks")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenChecks))),
            cx,
        )
    })
}

fn step(text: &'static str, button: Button, cx: &App) -> AnyElement {
    ui::callout(cx.colors().amber, cx)
        .flex_row()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w_0().text_size(px(12.5)).child(text))
        .child(button)
        .into_any_element()
}
