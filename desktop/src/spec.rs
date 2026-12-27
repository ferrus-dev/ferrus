//! One specification: its text, its milestones, and the tasks that worked on them.

use crate::{
    checks,
    fold::{self, Foldable, Folds},
    milestones::{self, OpenChecks, StartMilestones},
    project::{Project, ask},
    review::{self, OpenReview},
    specs::{Seen, archived_badge, progress},
    tasks::{OpenTask, is_open},
    theme::{COLUMN_WIDTH, Colors},
    ui,
    usage::UsageView,
};
use ferrus::bridge::{Answer, Command, Milestone, SpecDetails, SpecReview, UsageOf};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::{Disableable, Icon, button::Button, scroll::ScrollableElement};
use gpui_kit_assets::IconName;

/// Reviews listed at first.
const REVIEWS: usize = 3;

pub struct SpecView {
    project: Entity<Project>,
    path: String,
    details: Option<Result<SpecDetails, String>>,
    /// All reviews are listed, not only the last ones.
    reviews_open: bool,
    folds: Folds,
    usage: Entity<UsageView>,
    seen: Seen,
    _project: Subscription,
}

impl EventEmitter<OpenTask> for SpecView {}
impl EventEmitter<StartMilestones> for SpecView {}
impl EventEmitter<OpenChecks> for SpecView {}

impl Foldable for SpecView {
    fn folds(&mut self) -> &mut Folds {
        &mut self.folds
    }
}

/// The specification is to be archived.
pub struct ArchiveSpec {
    pub path: String,
    pub title: String,
}

impl EventEmitter<ArchiveSpec> for SpecView {}

/// Everything the tasks of the specification changed is to be reviewed.
pub struct ReviewSpec {
    pub path: String,
    pub title: String,
}

impl EventEmitter<ReviewSpec> for SpecView {}
impl EventEmitter<OpenReview> for SpecView {}

impl SpecView {
    pub fn new(
        project: Entity<Project>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let of = UsageOf::Spec { path: path.clone() };
        let usage = cx.new(|cx| UsageView::new(project.clone(), of, window, cx));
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
            reviews_open: false,
            folds: Folds::default(),
            usage,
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

    /// A review is possible at any time, and finds most when nothing is to come.
    fn is_early_for_review(&self, spec: &SpecDetails, cx: &App) -> bool {
        let state = self.project.read(cx).state.as_ref();
        let mut tasks = state.iter().flat_map(|state| &state.tasks);
        spec.review_blocker.is_none()
            && spec.archived_at.is_none()
            && (spec.milestones.iter().any(|item| !item.completed)
                || tasks.any(|task| task.spec_path.as_ref() == Some(&spec.path) && is_open(task)))
    }

    /// Why there is nothing to review, or when a review is best.
    fn review_advice(&self, spec: &SpecDetails, cx: &App) -> Option<SharedString> {
        if let Some(blocker) = &spec.review_blocker {
            return Some(format!("No review: {blocker}.").into());
        }

        self.is_early_for_review(spec, cx)
            .then(|| "A review is best once all milestones and tasks are done.".into())
    }

    fn review_button(&self, spec: &SpecDetails, cx: &mut Context<Self>) -> Button {
        let title = spec.title.clone();
        let label = if spec.review().is_some() {
            "Review again"
        } else {
            "Review"
        };
        let button = ui::small_button("review", label)
            .icon(Icon::new(IconName::SearchCheck))
            .disabled(spec.review_blocker.is_some());
        match &spec.review_blocker {
            // Said beside the button.
            Some(_) => button,
            None => button
                .tooltip("Nano reads everything the tasks changed, and you approve what it found")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.emit(ReviewSpec {
                        path: this.path.clone(),
                        title: title.clone(),
                    });
                })),
        }
    }

    /// The reviews, the last one first. Each opens with its report and its comments.
    fn reviews(&self, reviews: &[SpecReview], cx: &mut Context<Self>) -> Option<AnyElement> {
        if reviews.is_empty() {
            return None;
        }

        let shown = if self.reviews_open {
            reviews.len()
        } else {
            reviews.len().min(REVIEWS)
        };
        let rows: Vec<_> = reviews[..shown]
            .iter()
            .enumerate()
            .map(|(index, item)| self.review(index, item, cx))
            .collect();
        let more = (reviews.len() > REVIEWS).then(|| {
            let label = if self.reviews_open {
                "Show less".to_owned()
            } else {
                format!("{} earlier", reviews.len() - shown)
            };
            let toggle =
                ui::small_button("more-reviews", label).on_click(cx.listener(|this, _, _, cx| {
                    this.reviews_open = !this.reviews_open;
                    cx.notify();
                }));
            div().flex().child(toggle)
        });
        Some(
            ui::card(cx)
                .child(ui::caption("Reviews", cx))
                .child(div().flex().flex_col().children(rows))
                .children(more)
                .into_any_element(),
        )
    }

    fn review(&self, index: usize, review: &SpecReview, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let id = review.id.clone();
        let comments = match review.comments {
            0 => None,
            1 => Some("1 comment".to_owned()),
            count => Some(format!("{count} comments")),
        };
        let task = review::task_badge(review, &self.project, cx).map(|(id, badge)| {
            badge.on_click(cx.listener(move |_, _, _, cx| {
                // The row under it leads somewhere else.
                cx.stop_propagation();
                cx.emit(OpenTask(id.clone()));
            }))
        });
        div()
            .id(("review", index))
            .flex()
            .items_center()
            .gap_3()
            .px(px(8.))
            .py(px(6.))
            .mx(px(-8.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|row| row.bg(colors.hover))
            .text_size(px(13.))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenReview(id.clone()))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.bright)
                    .child(review::title(review)),
            )
            .children(comments.map(|text| ui::hint(text, cx).flex_none()))
            .children(task)
            .child(ui::hint(ui::short_date(&review.reviewed_at), cx).flex_none())
            .into_any_element()
    }

    fn milestones(&self, spec: &SpecDetails, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.project.read(cx).state.clone().unwrap_or_default();
        let starts = spec.milestones.iter().any(Milestone::can_start);
        let rows = milestones::rows(&spec.path, &spec.milestones, &state, cx);
        (!rows.is_empty()).then(|| {
            ui::card(cx)
                .child(ui::caption("Milestones and tasks", cx))
                .children(if starts {
                    milestones::setup(&state, &self.project, cx)
                } else if spec.archived_at.is_none() {
                    Vec::from_iter(milestones::no_checks(&state, cx))
                } else {
                    Vec::new()
                })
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
                let state = self.project.read(cx).state.clone().unwrap_or_default();
                let current = spec.archived_at.is_none();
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
                    .when(current, |head| {
                        head.child(div().flex_1())
                            .child(checks::run_button(&state, &self.project))
                            .child(self.review_button(&spec, cx))
                            .child(self.archive_button(&spec, cx))
                    });
                let file = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        ui::mono(spec.path.clone(), cx)
                            .min_w_0()
                            .truncate()
                            .text_color(colors.dim),
                    )
                    .children(
                        self.review_advice(&spec, cx)
                            .filter(|_| current)
                            .map(|advice| ui::hint(advice, cx).flex_none()),
                    );
                column
                    .child(div().child(head).child(file))
                    .children(
                        checks::last_run(&state, &self.project, &spec.path, cx).filter(|_| current),
                    )
                    .children(self.milestones(&spec, cx))
                    .children(self.reviews(&spec.reviews, cx))
                    .child(self.usage.clone())
                    .child(fold::card(
                        "spec-text",
                        "Specification",
                        spec.text,
                        self,
                        cx,
                    ))
            }
        };
        div()
            .id("spec")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().justify_center().p_6().child(column))
    }
}
