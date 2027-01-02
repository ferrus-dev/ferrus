//! A specification written by hand, starting from the outline of the project.

use crate::{
    project::{Project, ask},
    specs::OpenSpec,
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Answer, Command};
use gpui::{
    Context, Entity, EventEmitter, PromptLevel, SharedString, Subscription, Window, div,
    prelude::*, px, relative,
};
use gpui_component::{
    Disableable,
    input::{Editor, EditorState, InputEvent},
    scroll::ScrollableElement,
    text::TextView,
};

pub struct WriteSpec {
    project: Entity<Project>,
    editor: Entity<EditorState>,
    /// What the text started from. Until it differs there is nothing to save or to lose.
    outline: SharedString,
    preview: bool,
    saving: bool,
    problem: Option<SharedString>,
    _changes: Subscription,
}

impl EventEmitter<OpenSpec> for WriteSpec {}

impl WriteSpec {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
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
            outline: SharedString::default(),
            preview: false,
            saving: false,
            problem: None,
        }
    }

    /// Show the page. Text that was not saved is still there.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = false;
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
        if self.is_changed(cx) {
            return;
        }
        ask(
            &self.project,
            Command::ReadSpecTemplate,
            window,
            cx,
            |this, answer, window, cx| match answer {
                Ok(Answer::SpecTemplate { text }) if !this.is_changed(cx) => {
                    this.outline = text.into();
                    this.reset(window, cx);
                }
                Ok(_) => {}
                Err(error) => this.problem = Some(error.into()),
            },
        );
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outline = self.outline.clone();
        self.problem = None;
        self.editor
            .update(cx, |editor, cx| editor.set_value(outline, window, cx));
    }

    #[cfg(test)]
    pub fn write_unsaved(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }

    /// Whether there is text of the user that is not saved.
    pub fn is_changed(&self, cx: &gpui::App) -> bool {
        is_changed(&self.editor.read(cx).value(), &self.outline)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = true;
        self.problem = None;
        let markdown = self.editor.read(cx).value().to_string();
        ask(
            &self.project,
            Command::CreateSpec { markdown },
            window,
            cx,
            |this, answer, window, cx| {
                this.saving = false;
                match answer {
                    Ok(Answer::SpecCreated { path }) => {
                        this.reset(window, cx);
                        cx.emit(OpenSpec(path));
                    }
                    Ok(_) => this.problem = Some("ferrus did not save the specification".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
            },
        );
        cx.notify();
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard this text?",
            Some("It was not saved, and cannot be restored."),
            &["Discard", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.reset(window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

fn is_changed(text: &str, outline: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text != outline.trim()
}

impl Render for WriteSpec {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let changed = self.is_changed(cx);
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::heading("New specification", cx).text_size(px(17.)))
                    .child(ui::hint(
                        "Markdown with a title and at least one milestone. Tasks complete milestones by their IDs.",
                        cx,
                    )),
            )
            .when(changed, |head| {
                head.child(
                    ui::small_button("discard", "Discard")
                        .disabled(self.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
                )
            })
            .child(
                ui::small_button("preview", if self.preview { "Edit" } else { "Preview" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview = !this.preview;
                        cx.notify();
                    })),
            )
            .child(
                ui::main_button("save-spec", "Save")
                    .loading(self.saving)
                    .disabled(!changed || self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        let body = if self.preview {
            div()
                .id("preview-text")
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    div().p_5().child(
                        TextView::markdown("spec-preview", self.editor.read(cx).value())
                            .selectable(true),
                    ),
                )
                .into_any_element()
        } else {
            Editor::new(&self.editor)
                .h(relative(1.))
                .bordered(false)
                .disabled(self.saving)
                .into_any_element()
        };
        div().size_full().flex().justify_center().p_6().child(
            div()
                .w_full()
                .max_w(px(COLUMN_WIDTH))
                .h_full()
                .flex()
                .flex_col()
                .gap_4()
                .child(head)
                .children(
                    self.problem
                        .clone()
                        .map(|problem| ui::callout(colors.danger, cx).child(problem)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.panel)
                        .overflow_hidden()
                        .child(body),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_user_s_own_text_can_be_lost() {
        assert!(!is_changed("# Title\n", "# Title"));
        assert!(!is_changed(" \n", "# Title"));
        assert!(is_changed("# Title\nMore", "# Title"));
    }
}
