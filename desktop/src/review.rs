//! One review of a specification: what it says, and the changes it was about with its comments.

use crate::{
    changes::Changes,
    held::Unsaved,
    project::{Project, ask},
    tasks::OpenTask,
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Answer, Command, ReviewDetails, SpecReview, Subject};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use gpui_component::{scroll::ScrollableElement, text::TextView};

/// The report leaves room for the changes.
const REPORT_HEIGHT: f32 = 230.;

/// This review is to be shown.
pub struct OpenReview(pub String);

impl EventEmitter<OpenTask> for ReviewView {}

pub struct ReviewView {
    project: Entity<Project>,
    id: String,
    details: Option<Result<ReviewDetails, String>>,
    pub changes: Entity<Changes>,
    report_hidden: bool,
}

impl Unsaved for ReviewView {
    fn has_unsaved_text(&self, cx: &App) -> bool {
        self.changes.read(cx).has_unsaved_text(cx)
    }
}

impl ReviewView {
    pub fn new(
        project: Entity<Project>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subject = Subject::Review { id: id.clone() };
        let changes = cx.new(|cx| Changes::new(project.clone(), subject, cx));
        let mut view = Self {
            project,
            id,
            details: None,
            changes,
            report_hidden: false,
        };
        view.read(window, cx);
        view
    }

    /// The specification it is about, by its path and its title.
    pub fn spec(&self) -> Option<(&str, &str)> {
        let details = self.details.as_ref()?.as_ref().ok()?;
        Some((&details.spec_path, &details.spec_title))
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let comments = self.changes.read(cx).comments.clone();
        let revision = comments.read(cx).revision();
        let id = self.id.clone();
        ask(
            &self.project,
            Command::ReadReview { id },
            window,
            cx,
            move |this, answer, _, cx| {
                this.details = Some(match answer {
                    Ok(Answer::Review { mut review }) => {
                        let (patch, cut) = (review.patch.take(), review.patch_cut);
                        let written = std::mem::take(&mut review.comments);
                        this.changes
                            .update(cx, |changes, cx| changes.set(patch, cut, cx));
                        comments.update(cx, |comments, cx| comments.set(written, revision, cx));
                        Ok(review)
                    }
                    Ok(_) => Err("ferrus did not return the review".into()),
                    Err(error) => Err(error),
                });
            },
        );
    }

    fn head(&self, details: &ReviewDetails, cx: &mut Context<Self>) -> Div {
        let review = &details.review;
        let label = if self.report_hidden {
            "Show the report"
        } else {
            "Hide the report"
        };
        let toggle =
            ui::small_button("toggle-report", label).on_click(cx.listener(|this, _, _, cx| {
                this.report_hidden = !this.report_hidden;
                cx.notify();
            }));
        let task = task_badge(review, &self.project, cx).map(|(id, badge)| {
            badge.on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px(px(18.))
            .h(px(44.))
            .child(ui::heading(title(review), cx).min_w_0().truncate())
            .children(task)
            .child(ui::hint(ui::short_date(&review.reviewed_at), cx).flex_none())
            .child(div().flex_1())
            .when(review.has_changes, |head| head.child(toggle))
    }
}

/// What a review calls itself.
pub fn title(review: &SpecReview) -> SharedString {
    let mut lines = review.report.lines();
    let title = lines.find_map(|line| line.trim().strip_prefix("# "));
    ui::plain(title.unwrap_or("Review")).into()
}

/// The report without the title, which is shown above it.
fn body(report: &str) -> &str {
    let report = report.trim_start();
    match report.split_once('\n') {
        Some((title, body)) if title.starts_with("# ") => body.trim_start(),
        None if report.starts_with("# ") => "",
        _ => report,
    }
}

/// The task that corrects what a review found, in the color of its status.
pub fn task_badge(
    review: &SpecReview,
    project: &Entity<Project>,
    cx: &App,
) -> Option<(String, Stateful<Div>)> {
    let colors = cx.colors();
    let id = review.task_id.clone()?;
    let state = project.read(cx).state.as_ref();
    let task = state.and_then(|state| state.tasks.iter().find(|task| task.id == id));
    let color = task.map_or(colors.dim, |task| ui::status_color(&task.status, cx));
    let badge = ui::badge(id.clone(), color, cx)
        .id(SharedString::from(format!("task-of-{}", review.id)))
        .flex_none()
        .cursor_pointer()
        .hover(|badge| badge.bg(colors.hover));
    Some((id, badge))
}

impl Render for ReviewView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let page = div().size_full().flex().flex_col();
        let details = match self.details.clone() {
            None => {
                return page.p_6().child(ui::hint("Reading the review...", cx));
            }
            Some(Err(error)) => {
                return page
                    .p_6()
                    .child(ui::callout(colors.danger, cx).child(error));
            }
            Some(Ok(details)) => details,
        };

        let report = SharedString::from(body(&details.review.report).to_owned());
        let report = TextView::markdown("report-text", report).selectable(true);
        let page = page.child(self.head(&details, cx));
        if !details.review.has_changes {
            let why = "The changes this review was about were not kept, so it has no comments at their lines. Reviews from now on have them.";
            let column = div()
                .w_full()
                .max_w(px(COLUMN_WIDTH))
                .flex()
                .flex_col()
                .gap_4()
                .child(ui::hint(why, cx))
                .child(ui::card(cx).child(report));
            return page.child(scrolled(column.into_any_element()).flex_1().min_h_0());
        }

        page.when(!self.report_hidden, |page| {
            page.child(
                scrolled(report.into_any_element())
                    .flex_none()
                    .max_h(px(REPORT_HEIGHT)),
            )
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(colors.border)
                .child(self.changes.clone()),
        )
    }
}

fn scrolled(content: AnyElement) -> Div {
    div().flex().flex_col().child(
        div()
            .id("report")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(div().px(px(18.)).pb_4().child(content)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_of_a_report_is_not_repeated() {
        assert_eq!(body("# Good\n\nAll of it works.\n"), "All of it works.\n");
        assert_eq!(body("# Good"), "");
        assert_eq!(body("No title.\n\n# Later"), "No title.\n\n# Later");
    }
}
