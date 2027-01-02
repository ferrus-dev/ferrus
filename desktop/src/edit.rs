//! A file of the project in an editor: beside the changes it is a part of, or on the page of files,
//! where it has comments.

use crate::{
    assist::{
        Assist,
        places::{FindUses, GoToDefinition, What, menu, shown_path},
    },
    comments::{Comments, Place},
    indent,
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Comment, Line, is_outside};
use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, PromptLevel,
    SharedString, Subscription, Task, Window, div, prelude::*, px, relative,
};
use gpui_component::{
    Disableable, ElementExt, RopeExt,
    input::{
        Editor, EditorState, Enter, Escape, IndentInline, InputEvent, LineDecoration,
        LineDecorationProvider, MoveDown, MoveUp, Position,
    },
    scroll::ScrollableElement,
};
use std::{ops::Range, rc::Rc, time::Duration};

/// Of the comments beside the text.
const PANEL_WIDTH: f32 = 330.;
/// With less room than this, such as in half of a split page, the bar says only what the tab does not,
/// and the comments stand below the text.
const NARROW: f32 = 560.;
/// Lines after the place that is shown.
const BELOW: u32 = 12;
/// Until the editor has drawn them.
const FRAME: Duration = Duration::from_millis(30);

pub struct EditFile {
    project: Entity<Project>,
    pub path: SharedString,
    editor: Entity<EditorState>,
    /// What a language server says about the text.
    assist: Entity<Assist>,
    /// The text as it is in the file, and its digest. `None` until it is read.
    file: Option<(SharedString, String)>,
    /// The comments on files, on their page.
    comments: Option<Entity<Comments>>,
    /// Where the cursor goes once the text is there and drawn.
    wanted: Option<Position>,
    _scroll: Task<()>,
    saving: bool,
    is_narrow: bool,
    problem: Option<SharedString>,
    _changes: Vec<Subscription>,
}

pub enum Edited {
    Saved {
        /// Where the cursor was, counted from one.
        line: usize,
    },
    /// What the user wrote is not in the file, and the page says why.
    NotSaved,
    /// The user is done with the file.
    Closed,
}

impl EventEmitter<Edited> for EditFile {}

impl Focusable for EditFile {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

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
        let assist = cx.new(|cx| {
            let (project, editor) = (project.clone(), editor.clone());
            Assist::new(project, editor, path.clone(), window, cx)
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
            assist,
            file: None,
            comments,
            wanted: None,
            _scroll: Task::ready(()),
            saving: false,
            is_narrow: false,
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
        let path = self.path.to_string();
        let read = match self.is_outside() {
            true => Command::ReadSource { path },
            false => Command::ReadFile { path },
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
                    // The cursor takes it along, but the user may be writing in another file.
                    let focused = window.focused(cx).filter(|_| line.is_none());
                    this.problem = None;
                    this.file = Some((text.clone(), digest));
                    this.editor.update(cx, |editor, cx| {
                        let at = line.map(start_of);
                        let at = at.unwrap_or_else(|| editor.cursor_position());
                        let scroll = editor.scroll_offset();
                        editor.set_tab_size(indent::of(&this.path, &text), cx);
                        editor.set_value(text, window, cx);
                        editor.set_cursor_position(at, window, cx);
                        if line.is_none() {
                            editor.set_scroll_offset(scroll, cx);
                        }
                    });
                    if let Some(focused) = focused {
                        focused.focus(window, cx);
                    }
                    this.assist.update(cx, |assist, cx| assist.loaded(cx));
                    this.follow(cx);
                    if let Some(at) = this.wanted.take() {
                        this.go_to(at, window, cx);
                    }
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

    pub fn path(&self) -> &SharedString {
        &self.path
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        let file = self.file.as_ref();
        file.is_some_and(|(text, _)| self.editor.read(cx).value() != *text)
    }

    /// Text of the user over a file that is empty.
    #[cfg(test)]
    pub fn write_unsaved(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.file = Some(Default::default());
        let text = text.to_owned();
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                        this.assist.update(cx, |assist, cx| assist.loaded(cx));
                    }
                    let line = this.editor.read(cx).cursor_position().line as usize + 1;
                    cx.emit(Edited::Saved { line });
                }
                Err(error) => {
                    this.problem = Some(error.into());
                    cx.emit(Edited::NotSaved);
                }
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

    /// A file of a library, for example. It can only be read.
    pub fn is_outside(&self) -> bool {
        is_outside(&self.path)
    }

    pub fn cursor(&self, cx: &App) -> Position {
        self.wanted
            .unwrap_or_else(|| self.editor.read(cx).cursor_position())
    }

    /// Put the cursor at this place, as soon as the text is there.
    pub fn go_to(&mut self, at: Position, window: &mut Window, cx: &mut Context<Self>) {
        self.wanted = Some(at);
        if self.file.is_none() {
            return;
        }

        // The editor scrolls no further than to the line of the cursor. To show also what follows
        // it, a line below is drawn first.
        self.put(Position::new(at.line + BELOW, 0), window, cx);
        self._scroll = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(FRAME).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(at) = this.wanted.take() {
                    this.put(at, window, cx);
                }
            });
        });
    }

    fn put(&self, at: Position, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(at, window, cx);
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
                            this.go_to(start_of(line), window, cx);
                        }
                    })),
            )
        });
        let cards: Vec<_> = cards.collect();
        Some(
            div()
                .flex_none()
                .map(|panel| match self.is_narrow {
                    true => panel.w_full().h(relative(0.45)).border_t_1(),
                    false => panel.w(px(PANEL_WIDTH)).h_full().border_l_1(),
                })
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

    fn set_narrow(&mut self, is_narrow: bool, cx: &mut Context<Self>) {
        if self.is_narrow != is_narrow {
            self.is_narrow = is_narrow;
            cx.notify();
        }
    }

    fn bar(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.colors();
        let changed = self.is_changed(cx);
        let is_outside = self.is_outside();
        let is_page = self.comments.is_some();
        let comment = is_page.then(|| {
            let (start, end) = self.chosen(cx);
            let label = if self.is_narrow {
                "Comment".into()
            } else if start == end {
                format!("Comment on line {start}")
            } else {
                format!("Comment on lines {start} to {end}")
            };
            ui::small_button("comment", label)
                .tooltip("Choose several lines to comment on all of them")
                .on_click(cx.listener(|this, _, window, cx| this.comment(window, cx)))
        });
        let close = (changed || !(is_page || is_outside)).then(|| {
            ui::small_button("close-file", if changed { "Discard" } else { "Close" })
                .disabled(self.saving)
                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
        });
        let note = if is_outside {
            "Not a file of this project, so it can only be read"
        } else if is_page {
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
            .when(!self.is_narrow, |bar| {
                bar.child(
                    ui::mono(shown_path(&self.path).to_owned(), cx)
                        .min_w_0()
                        .truncate()
                        .text_color(colors.bright),
                )
                .child(ui::hint(note, cx).flex_1().min_w_0().truncate())
            })
            .child(
                div()
                    .when(self.is_narrow, |assist| assist.flex_1().min_w_0())
                    .overflow_hidden()
                    .child(self.assist.clone()),
            )
            .when(self.file.is_some(), |bar| bar.children(comment))
            .children(close)
            .when(!is_outside, |bar| {
                bar.child(
                    ui::main_button("save-file", "Save")
                        .loading(self.saving)
                        .disabled(!changed || self.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                )
            })
    }
}

/// The start of a line that is counted from one.
fn start_of(line: usize) -> Position {
    Position::new(u32::try_from(line.saturating_sub(1)).unwrap_or_default(), 0)
}

impl Render for EditFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let comments = self.comments.clone();
        let panel = comments.and_then(|comments| self.panel(&comments, cx));
        let (assist, editor) = (self.assist.clone(), self.editor.clone());
        let look = |what| {
            let assist = self.assist.clone();
            move |window: &mut Window, cx: &mut App| {
                assist.update(cx, |assist, cx| assist.look(what, window, cx));
            }
        };
        let (definition, uses) = (look(What::Definitions), look(What::Uses));
        let this = cx.entity().downgrade();
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_prepaint(move |bounds, _, cx| {
                let is_narrow = bounds.size.width < px(NARROW);
                let this = this.clone();
                // The page is being drawn, so it cannot change now.
                cx.defer(move |cx| {
                    this.update(cx, |this, cx| this.set_narrow(is_narrow, cx))
                        .ok();
                });
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.secondary(cx) && key.key == "s" && this.is_changed(cx) {
                    this.save(window, cx);
                }
            }))
            .on_action(move |_: &GoToDefinition, window, cx| definition(window, cx))
            .on_action(move |_: &FindUses, window, cx| uses(window, cx))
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
                    .when(self.is_narrow, |page| page.flex_col())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(!self.is_narrow, |text| text.h_full())
                            // Before the editor and its list of completions get them.
                            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                                this.assist.update(cx, |assist, cx| assist.choosing(cx));
                            }))
                            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                                this.assist.update(cx, |assist, cx| assist.choosing(cx));
                            }))
                            .capture_action(cx.listener(|this, _: &Enter, _, cx| {
                                this.assist.update(cx, |assist, cx| assist.before_enter(cx));
                            }))
                            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                                this.assist.update(cx, |assist, cx| assist.dismiss(cx));
                            }))
                            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                                let assist = this.assist.clone();
                                if assist.update(cx, |assist, cx| assist.accept(window, cx)) {
                                    cx.stop_propagation();
                                }
                            }))
                            .when(self.file.is_some(), |page| {
                                page.child(
                                    Editor::new(&self.editor)
                                        .h(relative(1.))
                                        .bordered(false)
                                        .disabled(self.saving)
                                        .readonly(self.is_outside())
                                        .context_menu(move |items, _, cx| {
                                            menu(items, &assist, &editor, cx)
                                        }),
                                )
                            }),
                    )
                    .children(panel),
            )
    }
}
