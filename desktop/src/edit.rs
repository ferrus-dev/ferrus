//! A file of the project in an editor: beside the changes it is a part of, or on the page of files,
//! where it has comments.

use crate::{
    comments::{Comments, Place},
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Comment, Line};
use gpui::{
    App, Context, Div, Entity, EventEmitter, KeyDownEvent, PromptLevel, SharedString, Subscription,
    Window, div, prelude::*, px, relative,
};
use gpui_component::{
    Disableable, RopeExt,
    input::{Editor, EditorState, InputEvent, LineDecoration, LineDecorationProvider, Position},
    scroll::ScrollableElement,
};
use std::{ops::Range, rc::Rc};

/// Of the comments beside the text.
const PANEL_WIDTH: f32 = 330.;
/// Lines above the one that is shown.
const ABOVE: u32 = 4;

pub struct EditFile {
    project: Entity<Project>,
    pub path: SharedString,
    editor: Entity<EditorState>,
    /// The text as it is in the file, and its digest. `None` until it is read.
    file: Option<(SharedString, String)>,
    /// The comments on files, on their page.
    comments: Option<Entity<Comments>>,
    saving: bool,
    problem: Option<SharedString>,
    _changes: Vec<Subscription>,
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

/// The lines with comments, for the editor.
struct Marks {
    comments: Entity<Comments>,
    path: SharedString,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let colors = cx.colors();
        let comments = self.comments.read(cx);
        let here = comments.shown().filter(|item| *item.path == *self.path);
        here.flat_map(|item| {
            let (first, last) = (item.start.number.max(1) - 1, item.end.number);
            let color = if item.is_open() {
                colors.accent
            } else {
                colors.dim
            };
            (first.max(rows.start)..last.min(rows.end)).map(move |row| {
                let line = LineDecoration::new(row).with_background(color.opacity(0.12));
                if row == first {
                    line.with_gutter_icon("icons/message-square.svg", color)
                } else {
                    line
                }
            })
        })
        .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

impl EditFile {
    /// Open a file at this line, counted from one.
    pub fn new(
        project: Entity<Project>,
        path: SharedString,
        language: SharedString,
        line: usize,
        comments: Option<Entity<Comments>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .searchable(true)
        });
        let mut changes = vec![cx.subscribe(&editor, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.problem = None;
                this.follow(cx);
                cx.notify();
            }
        })];
        if let Some(comments) = &comments {
            let marks = Rc::new(Marks {
                comments: comments.clone(),
                path: path.clone(),
            });
            editor.update(cx, |editor, cx| {
                editor.create_line_decorations_collection(marks, cx);
            });
            // The button says which lines are chosen.
            changes.push(cx.observe(&editor, |_, _, cx| cx.notify()));
            changes.push(cx.observe(comments, |_, _, cx| cx.notify()));
        }
        let mut view = Self {
            _changes: changes,
            project,
            path,
            editor,
            file: None,
            comments,
            saving: false,
            problem: None,
        };
        view.read(Some(line), window, cx);
        view
    }

    /// Read the file, which something else may have changed. What the user wrote stays.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.saving && !self.is_changed(cx) {
            self.read(None, window, cx);
        }
    }

    fn read(&mut self, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let read = Command::ReadFile {
            path: self.path.to_string(),
        };
        ask(
            &self.project,
            read,
            window,
            cx,
            move |this: &mut Self, answer, window, cx| match answer {
                Ok(Answer::File { text, digest }) => {
                    let known = this.file.as_ref().map(|(_, digest)| digest);
                    // The user may have begun to write meanwhile.
                    if known == Some(&digest) || this.is_changed(cx) {
                        return this.follow(cx);
                    }
                    let text = SharedString::from(text);
                    this.problem = None;
                    this.file = Some((text.clone(), digest));
                    this.editor.update(cx, |editor, cx| {
                        let at = line.map(|line| {
                            let line = u32::try_from(line.saturating_sub(1)).unwrap_or_default();
                            Position::new(line, 0)
                        });
                        let at = at.unwrap_or_else(|| editor.cursor_position());
                        let scroll = editor.scroll_offset();
                        editor.set_value(text, window, cx);
                        editor.set_cursor_position(at, window, cx);
                        if line.is_none() {
                            editor.set_scroll_offset(scroll, cx);
                        }
                    });
                    this.follow(cx);
                }
                Ok(_) => this.problem = Some("ferrus did not return the file".into()),
                Err(error) => this.problem = Some(error.into()),
            },
        );
    }

    /// Keep the comments at their lines.
    pub fn follow(&self, cx: &mut Context<Self>) {
        let Some(comments) = self.comments.as_ref().filter(|_| self.file.is_some()) else {
            return;
        };
        let here = |comments: &Comments| comments.shown().any(|item| *item.path == *self.path);
        if here(comments.read(cx)) {
            let text = self.editor.read(cx).value();
            comments.update(cx, |comments, cx| comments.follow(&self.path, &text, cx));
        }
    }

    pub fn is_changed(&self, cx: &App) -> bool {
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
                Ok(answer) => {
                    if let Answer::File { text, digest } = answer {
                        this.file = Some((text.into(), digest));
                    }
                    let line = this.editor.read(cx).cursor_position().line as usize + 1;
                    cx.emit(Edited::Saved { line });
                }
                Err(error) => this.problem = Some(error.into()),
            }
        });
    }

    /// Go back to the text of the file, or to where the user came from.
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
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.comments.is_some() {
                        this.file = None;
                        this.read(None, window, cx);
                    }
                    cx.emit(Edited::Closed);
                });
            }
        })
        .detach();
    }

    /// The lines that are chosen, counted from one. Without a choice it is that of the cursor.
    fn chosen(&self, cx: &App) -> (usize, usize) {
        let editor = self.editor.read(cx);
        let range = editor.selected_range();
        let row = |offset| editor.text().offset_to_point(offset);
        let (start, end) = (row(range.start), row(range.end));
        // A choice of whole lines ends at the start of the next one.
        let ends_before = end.row > start.row && end.column == 0;
        (start.row + 1, end.row + usize::from(!ends_before))
    }

    fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comments) = self.comments.clone() else {
            return;
        };
        let (start, end) = self.chosen(cx);
        let text = self.editor.read(cx).value();
        let quote: Vec<_> = text
            .lines()
            .skip(start - 1)
            .take((end + 1 - start).min(Comment::QUOTED))
            .collect();
        let line = |number| Line {
            before: false,
            number,
        };
        let place = Place {
            path: self.path.to_string(),
            start: line(start),
            end: line(end),
            quote: Some(quote.join("\n")),
        };
        comments.update(cx, |comments, cx| comments.begin(place, window, cx));
    }

    fn show_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let row = u32::try_from(line.saturating_sub(1)).unwrap_or_default();
        self.editor.update(cx, |editor, cx| {
            // The first call brings the lines above into view.
            for row in [row.saturating_sub(ABOVE), row] {
                editor.set_cursor_position(Position::new(row, 0), window, cx);
            }
            editor.focus(window, cx);
        });
    }

    /// The comments on this file, beside its text.
    fn panel(&self, comments: &Entity<Comments>, cx: &mut Context<Self>) -> Option<Div> {
        let mut here: Vec<_> = comments
            .read(cx)
            .shown()
            .filter(|item| *item.path == *self.path)
            .map(|item| (item.start.number, item.id.clone()))
            .collect();
        if here.is_empty() {
            return None;
        }

        here.sort();
        let cards = here.into_iter().filter_map(|(line, id)| {
            let card = comments.update(cx, |comments, cx| comments.card(&id, cx))?;
            Some(
                card.id(SharedString::from(format!("card-{id}")))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // A click into the text that is being written stays there.
                        if !this.is_writing(&id, cx) {
                            this.show_line(line, window, cx);
                        }
                    })),
            )
        });
        let cards: Vec<_> = cards.collect();
        Some(
            div()
                .flex_none()
                .w(px(PANEL_WIDTH))
                .h_full()
                .border_l_1()
                .border_color(cx.colors().border)
                .child(
                    div()
                        .id("comments")
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(div().flex().flex_col().gap_3().p_3().children(cards)),
                ),
        )
    }

    fn is_writing(&self, id: &str, cx: &App) -> bool {
        let comments = self.comments.as_ref();
        comments.is_some_and(|comments| comments.read(cx).is_writing(id))
    }

    fn bar(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.colors();
        let changed = self.is_changed(cx);
        let is_page = self.comments.is_some();
        let comment = is_page.then(|| {
            let (start, end) = self.chosen(cx);
            let label = if start == end {
                format!("Comment on line {start}")
            } else {
                format!("Comment on lines {start} to {end}")
            };
            ui::small_button("comment", label)
                .tooltip("Choose several lines to comment on all of them")
                .on_click(cx.listener(|this, _, window, cx| this.comment(window, cx)))
        });
        let close = (changed || !is_page).then(|| {
            ui::small_button("close-file", if changed { "Discard" } else { "Close" })
                .disabled(self.saving)
                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
        });
        let note = if is_page {
            ""
        } else {
            "The file in your project, as it is now"
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px(px(18.))
            .h(px(44.))
            .border_b_1()
            .border_color(colors.border)
            .child(
                ui::mono(self.path.clone(), cx)
                    .min_w_0()
                    .truncate()
                    .text_color(colors.bright),
            )
            .child(ui::hint(note, cx).flex_1().min_w_0().truncate())
            .when(self.file.is_some(), |bar| bar.children(comment))
            .children(close)
            .child(
                ui::main_button("save-file", "Save")
                    .loading(self.saving)
                    .disabled(!changed || self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
    }
}

impl Render for EditFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let comments = self.comments.clone();
        let panel = comments.and_then(|comments| self.panel(&comments, cx));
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
            .child(self.bar(cx))
            .children(self.problem.clone().map(|problem| {
                div()
                    .p_3()
                    .child(ui::callout(colors.danger, cx).child(problem))
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(self.file.is_some(), |page| {
                                page.child(
                                    Editor::new(&self.editor)
                                        .h(relative(1.))
                                        .bordered(false)
                                        .disabled(self.saving),
                                )
                            }),
                    )
                    .children(panel),
            )
    }
}
