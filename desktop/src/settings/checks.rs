//! The commands that test each task, as TOML that Nano can write.

use super::field;
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command};
use gpui::{Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable,
    input::{Editor, EditorState, InputEvent},
};

const HEIGHT: f32 = 240.;

pub struct ChecksSettings {
    project: Entity<Project>,
    editor: Entity<EditorState>,
    /// What is in `ferrus.toml`. Until the text differs it follows the file.
    saved: SharedString,
    work: Option<Work>,
    problem: Option<SharedString>,
    _changes: Subscription,
}

/// What the page waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Suggesting,
    Saving,
}

impl ChecksSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("toml")
                .line_number(false)
        });
        Self {
            _changes: cx.subscribe(&editor, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    cx.notify();
                }
            }),
            project,
            editor,
            saved: SharedString::default(),
            work: None,
            problem: None,
        }
    }

    /// Read the file, which another program may have changed.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ask(
            &self.project,
            Command::ReadChecks,
            window,
            cx,
            |this, answer, window, cx| match answer {
                Ok(Answer::Checks { toml }) => {
                    let untouched = !this.is_changed(cx) && this.work.is_none();
                    this.saved = toml.into();
                    if untouched {
                        this.show(this.saved.clone(), window, cx);
                    }
                }
                Ok(_) => {}
                Err(error) => this.problem = Some(error.into()),
            },
        );
    }

    fn is_changed(&self, cx: &gpui::App) -> bool {
        self.editor.read(cx).value().trim() != self.saved.trim()
    }

    fn show(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
        self.problem = None;
    }

    fn work(&mut self, work: Work, window: &mut Window, cx: &mut Context<Self>) {
        self.work = Some(work);
        self.problem = None;
        let toml = self.editor.read(cx).value().to_string();
        let command = match work {
            Work::Suggesting => Command::SuggestChecks { toml },
            Work::Saving => Command::SaveChecks { toml },
        };
        ask(
            &self.project,
            command,
            window,
            cx,
            move |this, answer, window, cx| {
                this.work = None;
                match answer {
                    Ok(Answer::Checks { toml }) => {
                        let text = SharedString::from(toml);
                        if work == Work::Saving {
                            this.saved = text.clone();
                        }
                        this.show(text, window, cx);
                    }
                    Ok(_) => this.problem = Some("ferrus did not return the checks".into()),
                    // The text stays, so nothing the user wrote is lost.
                    Err(error) => this.problem = Some(error.into()),
                }
            },
        );
        cx.notify();
    }
}

impl Render for ChecksSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let busy = self.work.is_some();
        let changed = self.is_changed(cx);
        let editor = div()
            .h(px(HEIGHT))
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel)
            .overflow_hidden()
            .child(
                Editor::new(&self.editor)
                    .h(gpui::relative(1.))
                    .bordered(false)
                    .disabled(busy),
            );
        let status = match self.work {
            Some(Work::Suggesting) => "The Supervisor's model looks at the project...",
            _ if changed => "Not saved yet.",
            _ => "Saved in ferrus.toml, under [checks].",
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(field(
                "Checks",
                editor,
                Some("These commands run in the root of the project after each task, in this order. Work that does not pass goes back to Nano."),
                cx,
            ))
            .children(self.problem.clone().map(|problem| {
                ui::callout(colors.danger, cx).child(ui::mono(problem, cx))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::hint(status, cx).flex_1().min_w_0())
                    .when(changed && !busy, |row| {
                        row.child(ui::small_button("discard-checks", "Discard").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.show(this.saved.clone(), window, cx);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(
                        ui::small_button("suggest-checks", "Suggest")
                            .tooltip("Nano writes the checks and you save them. A comment such as \"# Rust checks\" says which you want.")
                            .loading(self.work == Some(Work::Suggesting))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.work(Work::Suggesting, window, cx);
                            })),
                    )
                    .child(
                        ui::main_button("save-checks", "Save")
                            .loading(self.work == Some(Work::Saving))
                            .disabled(busy || !changed)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.work(Work::Saving, window, cx);
                            })),
                    ),
            )
            .child(ui::hint(
                "\"Suggest\" goes by the files of the project, or by a comment you write here, such as \"# Rust checks\". It replaces the text above and saves nothing.",
                cx,
            ))
    }
}
