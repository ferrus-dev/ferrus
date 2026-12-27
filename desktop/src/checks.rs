//! The checks of the project, run by the user in the files as they are now.

use crate::{project::Project, tasks::OpenTask, theme::Colors, ui};
use ferrus::bridge::{Command, ProjectState};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, SharedString, div, prelude::*, px,
};
use gpui_component::{Disableable, Icon, button::Button, text::TextView};
use gpui_kit_assets::IconName;

const REPORT_HEIGHT: f32 = 260.;

pub fn run_button(state: &ProjectState, project: &Entity<Project>) -> Button {
    let running = is_running(state);
    let button = ui::small_button("run-checks", "Run checks")
        .icon(Icon::new(IconName::ListChecks))
        .loading(running)
        .disabled(running || !state.has_checks);
    if state.has_checks {
        button
            .tooltip("Run the checks of the project in your files, as they are now")
            .on_click(order(Command::RunChecks, project))
    } else {
        button.tooltip("The project has no checks")
    }
}

/// How the last run went, or that it is still going. `spec` is what a correction belongs to.
pub fn last_run<V: EventEmitter<OpenTask>>(
    state: &ProjectState,
    project: &Entity<Project>,
    spec: &str,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let colors = cx.colors();
    let run = state.check_run.as_ref()?;
    let head = div().flex().items_center().gap_2().text_size(px(13.));
    let card = ui::card(cx).child(ui::caption("Checks", cx));
    let Some(result) = &run.result else {
        let head = head
            .child(ui::pulse("checks-pulse", cx))
            .child(div().flex_1().child("Running in your files"))
            .child(
                ui::small_button("stop-checks", "Stop")
                    .on_click(order(Command::StopChecks, project)),
            );
        return Some(card.child(head).into_any_element());
    };

    let (name, text, color) = if result.passed {
        ("passed", "Your files pass all checks", colors.green)
    } else {
        ("failed", "Your files do not pass", colors.danger)
    };
    let time = ui::short_time(&run.started_at);
    let time = format!("{time}, {}", ui::duration(result.seconds));
    let head = head
        .child(ui::badge(name, color, cx))
        .child(div().flex_1().child(text))
        .child(ui::hint(time, cx));
    let card = card.child(head);
    if result.passed {
        return Some(card.into_any_element());
    }

    let report = SharedString::from(result.report.clone());
    let report = div()
        .id("check-report")
        .max_h(px(REPORT_HEIGHT))
        .overflow_y_scroll()
        .child(TextView::markdown("check-report-text", report).selectable(true));
    let fix = match &run.fix_task {
        Some(id) => correction(id, state, cx),
        None => {
            let spec = Some(spec.to_owned());
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    ui::main_button("fix-checks", "Fix")
                        .on_click(order(Command::FixChecks { spec }, project)),
                )
                .child(ui::hint(
                    "Nano corrects this in a task before all others, and the checks run again. It turns the queue on.",
                    cx,
                ))
        }
    };
    Some(card.child(fix).child(report).into_any_element())
}

/// How far the task is that corrects what the checks found.
fn correction<V: EventEmitter<OpenTask>>(
    id: &str,
    state: &ProjectState,
    cx: &mut Context<V>,
) -> Div {
    let colors = cx.colors();
    let task = state.tasks.iter().find(|task| task.id == id);
    let failed = task.is_some_and(|task| task.status == "failed");
    let color = task.map_or(colors.dim, |task| ui::status_color(&task.status, cx));
    let open = id.to_owned();
    let badge = ui::badge(id.to_owned(), color, cx)
        .id("fix-task")
        .cursor_pointer()
        .hover(|badge| badge.bg(colors.hover))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(open.clone()))));
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(13.))
        .when(!failed, |row| row.child(ui::pulse("fix-pulse", cx)))
        .child(if failed {
            "Nano could not correct this in"
        } else {
            "Nano corrects this in"
        })
        .child(badge)
        .child(ui::hint(
            if failed {
                "Open it to start it again, or run the checks again."
            } else {
                "The checks run again when it is done."
            },
            cx,
        ))
}

fn is_running(state: &ProjectState) -> bool {
    let run = state.check_run.as_ref();
    run.is_some_and(|run| run.result.is_none())
}

fn order(
    command: Command,
    project: &Entity<Project>,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static {
    let project = project.clone();
    move |_, _, cx| project.update(cx, |project, cx| project.order(command.clone(), cx))
}
