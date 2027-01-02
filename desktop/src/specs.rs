//! The specifications of a project: what is being worked on, and what was archived.

use crate::{
    project::{Project, ask},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Answer, Command, ProjectState, SpecSummary, Task};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::{Icon, Sizable, scroll::ScrollableElement};
use gpui_kit_assets::IconName;

pub struct Specs {
    project: Entity<Project>,
    specs: Option<Result<Vec<SpecSummary>, String>>,
    /// The state the list was read in: finished work completes milestones.
    seen: Seen,
    _project: Subscription,
}

/// A specification was chosen, by its path.
pub struct OpenSpec(pub String);

impl EventEmitter<OpenSpec> for Specs {}

/// A specification is to be written.
pub enum NewSpec {
    ByHand,
    WithNano,
}

impl EventEmitter<NewSpec> for Specs {}

/// The part of the project state that specifications depend on.
#[derive(Default, PartialEq)]
pub struct Seen {
    directory: String,
    current: Option<ferrus::bridge::Spec>,
    tasks: Vec<Task>,
}

impl Seen {
    pub fn of(state: &ProjectState) -> Self {
        Self {
            directory: state.spec_directory.clone(),
            current: state.spec.clone(),
            tasks: state.tasks.clone(),
        }
    }
}

impl Specs {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            _project: cx.observe_in(&project, window, |this, project, window, cx| {
                let state = project.read(cx).state.as_ref();
                let seen = state.map(Seen::of).unwrap_or_default();
                // Until the page is opened there is no list to keep up to date.
                if this.specs.is_some() && seen != this.seen {
                    this.read(window, cx);
                }
                cx.notify();
            }),
            project,
            specs: None,
            seen: Seen::default(),
        }
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.project.read(cx).state.as_ref();
        self.seen = state.map(Seen::of).unwrap_or_default();
        ask(
            &self.project,
            Command::ListSpecs,
            window,
            cx,
            |this, answer, _, _| {
                this.specs = Some(match answer {
                    Ok(Answer::Specs { specs }) => Ok(specs),
                    Ok(_) => Err("ferrus did not return the specifications".into()),
                    Err(error) => Err(error),
                });
            },
        );
    }

    fn list(&self, archived: bool, specs: &[SpecSummary], cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let current = self.seen.current.as_ref().map(|spec| spec.path.clone());
        let rows = specs
            .iter()
            .enumerate()
            .filter(|(_, spec)| spec.archived_at.is_some() == archived)
            .enumerate()
            .map(|(row, (index, spec))| {
                let path = spec.path.clone();
                let current = current.as_ref() == Some(&spec.path);
                div()
                    .id(("spec", index))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py(px(9.))
                    .when(row > 0, |row| row.border_t_1())
                    .border_color(colors.border_soft)
                    .cursor_pointer()
                    .hover(|row| row.bg(colors.hover))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSpec(path.clone()))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(if archived { colors.text } else { colors.bright })
                                    .child(SharedString::from(spec.title.clone())),
                            )
                            .child(
                                ui::mono(spec.path.clone(), cx)
                                    .text_size(px(11.))
                                    .text_color(colors.dim)
                                    .truncate(),
                            ),
                    )
                    .when(current && !archived, |row| {
                        row.child(ui::badge("current", colors.accent, cx))
                    })
                    .child(progress(spec.completed, spec.milestones, cx))
                    .children(
                        spec.archived_at
                            .as_deref()
                            .map(|time| archived_badge(time, cx)),
                    )
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .xsmall()
                            .text_color(colors.dim),
                    )
            })
            .collect::<Vec<_>>();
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

/// How many milestones are done.
pub fn progress(completed: usize, milestones: usize, cx: &App) -> gpui::Div {
    let colors = cx.colors();
    let done = milestones > 0 && completed == milestones;
    ui::mono(format!("{completed}/{milestones}"), cx)
        .flex_none()
        .text_color(if done { colors.green } else { colors.dim })
}

pub fn archived_badge(time: &str, cx: &App) -> gpui::Div {
    ui::badge(
        format!("archived {}", ui::short_date(time)),
        cx.colors().dim,
        cx,
    )
}

impl Render for Specs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .child(ui::heading("Specifications", cx).text_size(px(17.)))
                    .child(ui::hint(
                        "What to build and why, divided into milestones that tasks complete.",
                        cx,
                    )),
            )
            .child(
                ui::small_button("by-hand", "Write by hand")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewSpec::ByHand))),
            )
            .child(
                ui::main_button("with-nano", "Write with Nano")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewSpec::WithNano))),
            );
        let column = div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .child(head);
        let column = match self.specs.clone() {
            None => column.child(ui::hint("Reading the specifications...", cx)),
            Some(Err(error)) => column.child(ui::callout(colors.danger, cx).child(error)),
            Some(Ok(specs)) => {
                let archived = specs.iter().any(|spec| spec.archived_at.is_some());
                let open = specs.iter().any(|spec| spec.archived_at.is_none());
                column
                    .child(if open {
                        self.list(false, &specs, cx)
                    } else {
                        ui::hint(
                            if archived {
                                "Nothing is being worked on."
                            } else {
                                "No specifications yet. Write one by hand, or describe an idea, and Nano writes it with you."
                            },
                            cx,
                        )
                        .into_any_element()
                    })
                    .when(archived, |column| {
                        column
                            .child(ui::caption("Archive", cx).pt_2())
                            .child(self.list(true, &specs, cx))
                    })
            }
        };
        div()
            .id("specs")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().justify_center().p_6().child(column))
    }
}
