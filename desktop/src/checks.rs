//! The checks of the project, run by the user in the files as they are now.

use crate::{project::Project, theme::Colors, ui};
use ferrus::bridge::{CheckResult, Command, ProjectState};
use gpui::{AnyElement, App, Entity, SharedString, div, prelude::*, px};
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

/// How the last run went, or that it is still going.
pub fn last_run(state: &ProjectState, project: &Entity<Project>, cx: &App) -> Option<AnyElement> {
    let colors = cx.colors();
    let run = state.check_run.as_ref()?;
    let head = div().flex().items_center().gap_2().text_size(px(13.));
    let card = ui::card(cx).child(ui::caption("Checks", cx));
    let card = match &run.result {
        None => card.child(
            head.child(ui::pulse("checks-pulse", cx))
                .child(div().flex_1().child("Running in your files"))
                .child(
                    ui::small_button("stop-checks", "Stop")
                        .on_click(order(Command::StopChecks, project)),
                ),
        ),
        Some(CheckResult {
            passed,
            report,
            seconds,
        }) => {
            let (name, color) = if *passed {
                ("passed", colors.green)
            } else {
                ("failed", colors.danger)
            };
            let time = format!(
                "{}, {}",
                ui::short_time(&run.started_at),
                duration(*seconds)
            );
            card.child(
                head.child(ui::badge(name, color, cx))
                    .child(div().flex_1().child(if *passed {
                        "Your files pass all checks"
                    } else {
                        "Your files do not pass"
                    }))
                    .child(ui::hint(time, cx)),
            )
            .when(!passed, |card| {
                let report = SharedString::from(report.clone());
                card.child(
                    div()
                        .id("check-report")
                        .max_h(px(REPORT_HEIGHT))
                        .overflow_y_scroll()
                        .child(TextView::markdown("check-report-text", report).selectable(true)),
                )
            })
        }
    };
    Some(card.into_any_element())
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

fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        _ => format!("{} min {} s", seconds / 60, seconds % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_is_short() {
        assert_eq!(duration(0), "0 s");
        assert_eq!(duration(59), "59 s");
        assert_eq!(duration(125), "2 min 5 s");
    }
}
