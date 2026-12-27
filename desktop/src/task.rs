//! One task: its text, the runs that worked on it, and what came out.

use crate::{
    changes::{self, Changes},
    fold::{self, Foldable, Folds},
    held::Unsaved,
    project::{Project, ask},
    theme::{COLUMN_WIDTH, Colors},
    ui,
    usage::UsageView,
};
use ferrus::bridge::{Answer, Command, Run, Subject, TaskDetails, UsageOf};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::{Disableable, scroll::ScrollableElement};

/// Changed files listed on the page. All of them are listed beside the changes.
const FILES: usize = 8;

pub struct TaskView {
    project: Entity<Project>,
    task_id: String,
    details: Option<Result<TaskDetails, String>>,
    pub changes: Entity<Changes>,
    /// The status the details were read in: another one means other artifacts.
    status: Option<String>,
    folds: Folds,
    usage: Entity<UsageView>,
    _project: Subscription,
}

/// The transcript of a run was asked for.
pub struct OpenRun(pub String);

impl EventEmitter<OpenRun> for TaskView {}

impl Unsaved for TaskView {
    fn has_unsaved_text(&self, cx: &App) -> bool {
        self.changes.read(cx).has_unsaved_text(cx)
    }
}

/// The changes were asked for, from the start or at a file.
pub struct OpenChanges(pub Option<SharedString>);

impl EventEmitter<OpenChanges> for TaskView {}

impl TaskView {
    pub fn new(
        project: Entity<Project>,
        task_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subject = Subject::Task {
            id: task_id.clone(),
        };
        let changes = cx.new(|cx| Changes::new(project.clone(), subject, cx));
        let id = task_id.clone();
        let of = UsageOf::Task { id };
        let usage = cx.new(|cx| UsageView::new(project.clone(), of, window, cx));
        let mut view = Self {
            _project: cx.observe_in(&project, window, |this, _, window, cx| {
                this.follow(window, cx)
            }),
            project,
            task_id,
            details: None,
            changes,
            status: None,
            folds: Folds::default(),
            usage,
        };
        view.follow(window, cx);
        view
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.project.read(cx).state.as_ref().and_then(|state| {
            state
                .tasks
                .iter()
                .find(|task| task.id == self.task_id)
                .map(|task| task.status.clone())
        });
        if status.is_some() && status != self.status {
            self.status = status;
            self.read(window, cx);
        }
        cx.notify();
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comments = self.changes.read(cx).comments.clone();
        let revision = comments.read(cx).revision();
        let command = Command::ReadTask {
            task_id: self.task_id.clone(),
        };
        ask(
            &self.project,
            command,
            window,
            cx,
            move |this, answer, _, cx| {
                this.details = Some(match answer {
                    Ok(Answer::Task { mut task }) => {
                        let patch = task.patch.take();
                        let written = std::mem::take(&mut task.comments);
                        this.changes
                            .update(cx, |changes, cx| changes.set(patch, task.patch_cut, cx));
                        comments.update(cx, |comments, cx| comments.set(written, revision, cx));
                        Ok(task)
                    }
                    Ok(_) => Err("ferrus did not return the task".into()),
                    Err(error) => Err(error),
                });
            },
        );
    }

    /// Why the task failed, and the way to go on.
    fn failure(&self, reason: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let task_id = self.task_id.clone();
        // On the left, where a message in the corner does not cover it.
        let restart = ui::small_button("restart", "Start again").on_click(cx.listener(
            move |this, _, _, cx| {
                let task_id = task_id.clone();
                this.project
                    .update(cx, |project, cx| project.restart_task(task_id, cx));
            },
        ));
        ui::callout(colors.danger, cx)
            .child(reason.unwrap_or_else(|| "The task failed.".into()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(restart)
                    .child(ui::hint(
                        "Nano goes on from the files it left, with fresh limits.",
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn runs(&self, runs: &[Run], cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = cx.colors();
        let rows: Vec<_> = runs
            .iter()
            .filter(|run| run.task_id == self.task_id)
            .enumerate()
            .map(|(index, run)| {
                let id = run.id.clone();
                let agent = run.agent.split(':').nth(1).unwrap_or(&run.agent).to_owned();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(90.))
                            .text_color(colors.bright)
                            .child(ui::role_name(&run.role)),
                    )
                    .child(ui::mono(agent, cx).text_color(colors.dim))
                    .child(
                        ui::mono(ui::short_time(&run.started_at), cx)
                            .flex_1()
                            .text_color(colors.dim),
                    )
                    .child(ui::badge(
                        ui::status_name(&run.status),
                        ui::status_color(&run.status, cx),
                        cx,
                    ))
                    .child(
                        ui::small_button(("run", index), "Open")
                            .disabled(!run.has_transcript)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenRun(id.clone())))),
                    )
            })
            .collect();
        (!rows.is_empty()).then(|| {
            ui::card(cx)
                .child(ui::caption("Runs", cx))
                .children(rows)
                .into_any_element()
        })
    }

    /// What the task changed, when its patch is saved.
    fn changed_files(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = cx.colors();
        let changes = self.changes.read(cx);
        if !changes.is_saved() {
            return None;
        }
        let unsent = changes.comments.read(cx).open();

        let files = changes.files(cx).to_vec();
        let rows: Vec<_> = files
            .iter()
            .take(FILES)
            .enumerate()
            .map(|(index, file)| {
                let path = file.path().clone();
                changes::file_row(index, file, cx).on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(OpenChanges(Some(path.clone())));
                }))
            })
            .collect();
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(ui::caption("Changes", cx))
            .when(unsent > 0, |head| {
                let comments = if unsent == 1 { "comment" } else { "comments" };
                let text = format!("{unsent} {comments} not sent");
                head.child(ui::badge(text, colors.amber, cx))
            })
            .when(!files.is_empty(), |head| {
                head.child(changes::summary(&files, cx))
            })
            .child(div().flex_1())
            .child(
                ui::small_button("open-changes", "Open")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenChanges(None)))),
            );
        Some(
            ui::card(cx)
                .child(head)
                .children((!rows.is_empty()).then(|| div().mx(px(-8.)).children(rows)))
                .when(files.len() > FILES, |card| {
                    card.child(ui::hint(format!("{} more files", files.len() - FILES), cx))
                })
                .into_any_element(),
        )
    }
}

impl Foldable for TaskView {
    fn folds(&mut self) -> &mut Folds {
        &mut self.folds
    }
}

impl TaskView {
    fn section(
        &mut self,
        title: &'static str,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let text = text.filter(|text| !text.trim().is_empty())?;
        Some(fold::card(title, title, text, self, cx))
    }
}

impl Render for TaskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let state = self.project.read(cx).state.clone().unwrap_or_default();
        let task = state.tasks.iter().find(|task| task.id == self.task_id);
        let head = task.map(|task| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(ui::heading(ui::plain(&task.title), cx).text_size(px(17.)))
                .child(ui::badge(
                    ui::task_status_name(&task.status),
                    ui::status_color(&task.status, cx),
                    cx,
                ))
        });
        let failure = task
            .filter(|task| task.status == "failed")
            .map(|task| self.failure(task.failure.clone(), cx));
        let column = div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .children(head)
            .children(failure);
        let column = match self.details.clone() {
            None => column.child(ui::hint("Reading the task...", cx)),
            Some(Err(error)) => column.child(ui::callout(colors.danger, cx).child(error)),
            Some(Ok(details)) => column
                .children(self.section("Task", Some(details.task), cx))
                .children(self.runs(&state.runs, cx))
                .children(self.changed_files(cx))
                .child(self.usage.clone())
                .children(self.section("Integration problem", details.integration_error, cx))
                .children(self.section("Submission", details.submission, cx))
                .children(self.section("Why it came back", details.review, cx)),
        };
        div()
            .id("task")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().justify_center().p_6().child(column))
    }
}
