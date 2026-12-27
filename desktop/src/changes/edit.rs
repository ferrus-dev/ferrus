//! A file of the project, edited beside the changes it is a part of.

use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command};
use gpui::{
    Context, Entity, EventEmitter, KeyDownEvent, PromptLevel, SharedString, Subscription, Window,
    div, prelude::*, px, relative,
};
use gpui_component::{
    Disableable,
    input::{Editor, EditorState, InputEvent, Position},
};

pub struct EditFile {
    project: Entity<Project>,
    path: SharedString,
    editor: Entity<EditorState>,
    /// The text as it is in the file, and its digest. `None` until it is read.
    file: Option<(SharedString, String)>,
    saving: bool,
    problem: Option<SharedString>,
    _changes: Subscription,
}

pub enum Edited {
    Saved {
        /// Where the cursor was, counted from one.
        line: usize,
    },
    /// The user is done with the file.
    Closed,
}

impl EventEmitter<Edited> for EditFile {}

impl EditFile {
    /// Open a file at this line, counted from one.
    pub fn new(
        project: Entity<Project>,
        path: SharedString,
        language: SharedString,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx).language(language));
        let read = Command::ReadFile {
            path: path.to_string(),
        };
        ask(
            &project,
            read,
            window,
            cx,
            move |this: &mut Self, answer, window, cx| match answer {
                Ok(Answer::File { text, digest }) => {
                    let text = SharedString::from(text);
                    this.file = Some((text.clone(), digest));
                    this.editor.update(cx, |editor, cx| {
                        editor.set_value(text, window, cx);
                        let line = u32::try_from(line.saturating_sub(1)).unwrap_or_default();
                        editor.set_cursor_position(Position::new(line, 0), window, cx);
                    });
                }
                Ok(_) => this.problem = Some("ferrus did not return the file".into()),
                Err(error) => this.problem = Some(error.into()),
            },
        );
        Self {
            _changes: cx.subscribe(&editor, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    cx.notify();
                }
            }),
            project,
            path,
            editor,
            file: None,
            saving: false,
            problem: None,
        }
    }

    pub fn is_changed(&self, cx: &gpui::App) -> bool {
        let file = self.file.as_ref();
        file.is_some_and(|(text, _)| self.editor.read(cx).value() != *text)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, digest)) = self.file.clone().filter(|_| !self.saving) else {
            return;
        };
        self.saving = true;
        cx.notify();
        let save = Command::SaveFile {
            path: self.path.to_string(),
            text: self.editor.read(cx).value().to_string(),
            digest,
        };
        ask(&self.project, save, window, cx, |this, answer, _, cx| {
            this.saving = false;
            match answer {
                Ok(_) => {
                    let line = this.editor.read(cx).cursor_position().line as usize + 1;
                    cx.emit(Edited::Saved { line });
                }
                Err(error) => this.problem = Some(error.into()),
            }
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_changed(cx) {
            return cx.emit(Edited::Closed);
        }

        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard your changes?",
            Some(&format!("{} stays as it is.", self.path)),
            &["Discard", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |_, cx| cx.emit(Edited::Closed));
            }
        })
        .detach();
    }
}

impl Render for EditFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let changed = self.is_changed(cx);
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px(px(18.))
            .h(px(44.))
            .border_b_1()
            .border_color(colors.border)
            .child(ui::mono(self.path.clone(), cx).text_color(colors.bright))
            .child(
                ui::hint("The file in your project, as it is now", cx)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                ui::small_button("close-file", if changed { "Discard" } else { "Close" })
                    .disabled(self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                ui::main_button("save-file", "Save")
                    .loading(self.saving)
                    .disabled(!changed || self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.secondary(cx) && key.key == "s" && this.is_changed(cx) {
                    this.save(window, cx);
                }
            }))
            .child(bar)
            .children(self.problem.clone().map(|problem| {
                div()
                    .p_3()
                    .child(ui::callout(colors.danger, cx).child(problem))
            }))
            .when(self.file.is_some(), |page| {
                page.child(
                    div().flex_1().min_h_0().child(
                        Editor::new(&self.editor)
                            .h(relative(1.))
                            .bordered(false)
                            .disabled(self.saving),
                    ),
                )
            })
    }
}
