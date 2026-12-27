//! What the user writes about the lines of a patch, and where it goes.

use super::{Changes, Side};
use crate::{project::ask, tasks::OpenTask, theme::Colors, ui};
use ferrus::bridge::{Answer, Command, Comment, Level, Line, Sent};
use gpui::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, Focusable, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme,
    diff::{DiffAnnotation, DiffDecoration, DiffLinePosition, DiffLineRange, DiffSide},
    input::{InputEvent, Textarea, TextareaState},
};

const CARD_WIDTH: f32 = 760.;
const DRAFT: &str = "comment-draft";

/// The Supervisor is to write a task for the comments on this one.
pub struct DiscussComments(pub String);

impl EventEmitter<DiscussComments> for Changes {}
impl EventEmitter<OpenTask> for Changes {}

/// The conversation where the comments went was asked for.
pub struct OpenDiscussion(pub String);

impl EventEmitter<OpenDiscussion> for Changes {}

#[derive(Default)]
pub struct Comments {
    all: Vec<Comment>,
    draft: Option<Draft>,
    /// Counts the changes here, so that an answer from before one of them does not undo it.
    pub revision: u64,
    sending: bool,
}

/// The comment being written.
struct Draft {
    /// The comment it replaces.
    id: Option<String>,
    path: SharedString,
    start: Line,
    end: Line,
    input: Entity<TextareaState>,
    _events: Subscription,
}

impl Comments {
    pub fn set(&mut self, comments: Vec<Comment>) {
        self.all = comments;
    }

    pub fn unsent(&self) -> usize {
        let unsent = self.all.iter().filter(|comment| comment.sent.is_none());
        unsent.count()
    }

    pub fn has_draft(&self, cx: &App) -> bool {
        let draft = self.draft.as_ref();
        draft.is_some_and(|draft| !draft.input.read(cx).value().trim().is_empty())
    }

    /// Where the comments are shown: under the last line of each.
    pub fn annotations(&self) -> Vec<DiffAnnotation> {
        let draft = self.draft.as_ref();
        let replaced = draft.and_then(|draft| draft.id.as_ref());
        let shown = self.all.iter().filter(|item| Some(&item.id) != replaced);
        shown
            .map(|item| (SharedString::from(item.id.clone()), &*item.path, item.end))
            .chain(draft.map(|draft| (DRAFT.into(), &*draft.path, draft.end)))
            .map(|(id, path, end)| DiffAnnotation::line(id, position(path, end)))
            .collect()
    }

    /// The lines they are about.
    pub fn decorations(&self, cx: &App) -> Vec<DiffDecoration> {
        let colors = cx.colors();
        let open = self.all.iter().filter(|comment| comment.sent.is_none());
        let draft = self.draft.iter();
        open.map(|item| (&*item.path, item.start, item.end))
            .chain(draft.map(|draft| (&*draft.path, draft.start, draft.end)))
            .map(|(path, start, end)| {
                let range = DiffLineRange::new(
                    SharedString::from(path.to_owned()),
                    side(start),
                    start.number,
                    end.number,
                );
                DiffDecoration::new(range.with_end_side(side(end)))
                    .with_background(colors.accent.opacity(0.16))
            })
            .collect()
    }
}

fn side(line: Line) -> DiffSide {
    if line.before {
        DiffSide::Original
    } else {
        DiffSide::Modified
    }
}

fn position(path: &str, line: Line) -> DiffLinePosition {
    DiffLinePosition::new(SharedString::from(path.to_owned()), side(line), line.number)
}

fn line(side: DiffSide, number: usize) -> Line {
    Line {
        before: side == DiffSide::Original,
        number,
    }
}

/// Which lines a comment is about, in words.
fn place(start: Line, end: Line) -> String {
    let name = |line: Line| match line.before {
        true => format!("{} (before)", line.number),
        false => line.number.to_string(),
    };
    if start == end {
        format!("Line {}", name(start))
    } else {
        format!("Lines {} to {}", name(start), name(end))
    }
}

/// Unique among the comments on a task, across restarts of the application.
fn new_id() -> String {
    format!("c-{}", chrono::Utc::now().timestamp_micros())
}

impl Changes {
    /// Begin a comment on these lines. One that is being written is kept.
    pub(super) fn comment_on(
        &mut self,
        range: &DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_draft(window, cx);
        let start = line(range.side(), range.start());
        let end = line(range.end_side(), range.end());
        self.draft(None, range.path().clone(), start, end, "", window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn draft(
        &mut self,
        id: Option<String>,
        path: SharedString,
        start: Line,
        end: Line,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 12)
                .placeholder("What should be different here")
                .default_value(text.to_owned())
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) {
                this.keep_draft(window, cx);
            }
        });
        self.comments.draft = Some(Draft {
            id,
            path,
            start,
            end,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Make a comment of what is being written, unless it is empty.
    fn keep_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.comments.draft.take() else {
            return;
        };
        let text = draft.input.read(cx).value().trim().to_owned();
        if !text.is_empty() {
            let comment = Comment {
                id: draft.id.unwrap_or_else(new_id),
                path: draft.path.to_string(),
                start: draft.start,
                end: draft.end,
                text,
                sent: None,
            };
            let all = &mut self.comments.all;
            match all.iter_mut().find(|other| other.id == comment.id) {
                Some(other) => *other = comment,
                None => all.push(comment),
            }
            self.save_comments(window, cx);
        }
        cx.notify();
    }

    fn save_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comments.revision += 1;
        let save = Command::SaveComments {
            task_id: self.task_id.clone(),
            comments: self.comments.all.clone(),
        };
        ask(&self.project, save, window, cx, |_, answer, window, cx| {
            if let Err(error) = answer {
                ui::complain(error, window, cx);
            }
        });
    }

    /// Have the Executor do what the comments ask.
    fn send_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(window, cx);
        self.comments.sending = true;
        let task_id = self.task_id.clone();
        ask(
            &self.project,
            Command::SendComments { task_id },
            window,
            cx,
            |this, answer, window, cx| {
                this.comments.sending = false;
                match answer {
                    Ok(Answer::Comments { comments }) => {
                        let sent = comments.iter().rev().find_map(|item| item.sent.clone());
                        this.comments.revision += 1;
                        this.comments.set(comments);
                        if let Some(Sent::Task { id }) = sent {
                            let text = format!("Your comments are task {id}");
                            ui::notify(Level::Success, text, window, cx);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => ui::complain(error, window, cx),
                }
            },
        );
        cx.notify();
    }

    /// A comment, or the one that is being written, under its lines.
    pub(super) fn comment_card(&self, id: &ElementId, cx: &mut Context<Self>) -> AnyElement {
        let is = |name: &str| *id == ElementId::from(SharedString::from(name.to_owned()));
        if let Some(draft) = self.comments.draft.as_ref().filter(|_| is(DRAFT)) {
            return frame(cx)
                .child(ui::hint(place(draft.start, draft.end), cx))
                .child(Textarea::new(&draft.input))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(ui::main_button("keep-comment", "Comment").on_click(
                            cx.listener(|this, _, window, cx| this.keep_draft(window, cx)),
                        ))
                        .child(
                            ui::small_button("drop-comment", "Cancel").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.comments.draft = None;
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .into_any_element();
        }

        let Some(comment) = self.comments.all.iter().find(|item| is(&item.id)) else {
            return div().into_any_element();
        };
        self.written(comment, cx)
    }

    fn written(&self, comment: &Comment, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let button = |name: &str, label: &'static str| {
            ui::small_button(SharedString::from(format!("{name}-{}", comment.id)), label)
        };
        let sent = comment.sent.clone().map(|sent| {
            let label = match &sent {
                Sent::Task { id } => format!("Open {id}"),
                Sent::Conversation { .. } => "Open the chat".into(),
            };
            let id = SharedString::from(format!("sent-{}", comment.id));
            ui::small_button(id, label).on_click(cx.listener(move |_, _, _, cx| match &sent {
                Sent::Task { id } => cx.emit(OpenTask(id.clone())),
                Sent::Conversation { run_id } => cx.emit(OpenDiscussion(run_id.clone())),
            }))
        });
        let edited = comment.clone();
        let edit = button(
            "edit",
            if comment.sent.is_some() {
                "Write again"
            } else {
                "Edit"
            },
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.keep_draft(window, cx);
            let Comment {
                id,
                path,
                start,
                end,
                text,
                ..
            } = edited.clone();
            this.draft(Some(id), path.into(), start, end, &text, window, cx);
        }));
        let id = comment.id.clone();
        let delete =
            button("delete", "Delete").on_click(cx.listener(move |this, _, window, cx| {
                this.comments.all.retain(|other| other.id != id);
                this.save_comments(window, cx);
                cx.notify();
            }));
        let state = match comment.sent {
            Some(_) => ui::badge("sent", colors.green, cx),
            None => ui::badge("not sent", colors.amber, cx),
        };
        frame(cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::hint(place(comment.start, comment.end), cx))
                    .child(state)
                    .child(div().flex_1())
                    .children(sent)
                    .child(edit)
                    .child(delete),
            )
            .child(
                div()
                    .text_color(colors.bright)
                    .child(SharedString::from(comment.text.clone())),
            )
            .into_any_element()
    }

    /// How to comment, or what happens with the comments that are there.
    pub(super) fn comment_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.side != Side::Submitted {
            return None;
        }

        let colors = cx.colors();
        let unsent = self.comments.unsent();
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px(px(18.))
            .py_2()
            .border_t_1()
            .border_color(colors.border);
        if unsent == 0 {
            let hint =
                "To comment, click + beside a line. Drag over the line numbers to choose several.";
            return Some(bar.child(ui::hint(hint, cx)).into_any_element());
        }

        let count = if unsent == 1 {
            "1 comment".to_owned()
        } else {
            format!("{unsent} comments")
        };
        let bar = bar.child(ui::badge(count, colors.amber, cx));
        let status = self.status(cx);
        if status.as_deref() != Some("complete") {
            let why = match status.as_deref() {
                Some("failed") => {
                    "The task failed, so its changes are not in your files. Comments can be sent once it is done."
                }
                _ => "Comments are kept, and can be sent once the task is done.",
            };
            return Some(bar.child(ui::hint(why, cx)).into_any_element());
        }

        let sending = self.comments.sending;
        Some(
            bar.child(
                ui::hint(
                    "Nano does what they ask in one task, and the queue turns on. Or the Supervisor writes that task first, and you approve it.",
                    cx,
                )
                .flex_1()
                .min_w_0(),
            )
            .child(
                ui::small_button("discuss-comments", "Through the Supervisor").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.keep_draft(window, cx);
                        cx.emit(DiscussComments(this.task_id.clone()));
                    }),
                ),
            )
            .child(
                ui::main_button("send-comments", "Send to Nano")
                    .loading(sending)
                    .on_click(cx.listener(|this, _, window, cx| this.send_comments(window, cx))),
            )
            .into_any_element(),
        )
    }
}

fn frame(cx: &App) -> gpui::Div {
    ui::card(cx)
        .mx_3()
        .my_2()
        .max_w(px(CARD_WIDTH))
        // Words among code.
        .font_family(cx.theme().font_family.clone())
        .text_size(px(13.))
}
