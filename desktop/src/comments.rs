//! Comments on the lines of a change or of a file: they are written beside them, kept by Ferrus, and
//! sent to Nano, or to the Supervisor first.

use crate::{
    fold::{self, Foldable, Folds},
    project::{Project, ask},
    tasks::OpenTask,
    theme::Colors,
    ui,
};
use ferrus::bridge::{
    Answer, Author, Command, Comment, CommentReply, Level, Line, Sent, Subject, Task,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Focusable, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme,
    input::{InputEvent, Textarea, TextareaState},
};
use std::collections::{BTreeMap, HashSet};

/// The Supervisor is to answer the comments, or to write a task for them.
pub struct DiscussComments(pub Subject);

/// The conversation where the comments went was asked for.
pub struct OpenDiscussion(pub String);

/// The changes of the task that a comment became.
pub struct OpenTaskChanges {
    pub task: String,
    /// Where to begin.
    pub path: Option<String>,
}

impl EventEmitter<OpenTaskChanges> for Comments {}
impl EventEmitter<DiscussComments> for Comments {}
impl EventEmitter<OpenDiscussion> for Comments {}
impl EventEmitter<OpenTask> for Comments {}

pub struct Comments {
    project: Entity<Project>,
    on: Subject,
    all: Vec<Comment>,
    draft: Option<Draft>,
    /// Those whose lines the file no longer has.
    lost: HashSet<String>,
    /// Counts the changes here, so that an answer from before one of them does not undo it.
    revision: u64,
    sending: bool,
    /// The tasks that comments became, and how far they are.
    tasks: BTreeMap<String, String>,
    replies: Vec<CommentReply>,
    folds: Folds,
    _project: Subscription,
}

impl Foldable for Comments {
    fn folds(&mut self) -> &mut Folds {
        &mut self.folds
    }
}

/// The comment being written.
struct Draft {
    /// All but the new text. It takes the place of the comment with the same ID.
    comment: Comment,
    input: Entity<TextareaState>,
    _events: Subscription,
}

/// Which lines a new comment is about.
pub struct Place {
    pub path: String,
    pub start: Line,
    pub end: Line,
    /// Their text, when they are lines of a file.
    pub quote: Option<String>,
}

impl Comments {
    pub fn new(project: Entity<Project>, on: Subject, cx: &mut Context<Self>) -> Self {
        Self {
            _project: cx.observe(&project, |this, _, cx| this.follow_tasks(cx)),
            project,
            on,
            all: Vec::new(),
            draft: None,
            lost: HashSet::new(),
            revision: 0,
            sending: false,
            tasks: BTreeMap::new(),
            replies: Vec::new(),
            folds: Folds::default(),
        }
    }

    /// The task that a comment became.
    fn task<'a>(&self, comment: &Comment, cx: &'a App) -> Option<&'a Task> {
        let Some(Sent::Task { id, .. }) = &comment.sent else {
            return None;
        };
        let state = self.project.read(cx).state.as_ref()?;
        state.tasks.iter().find(|task| task.id == *id)
    }

    /// Read the answers when another task is complete.
    fn follow_tasks(&mut self, cx: &mut Context<Self>) {
        let tasks = self.all.iter().filter_map(|item| self.task(item, cx));
        let tasks: BTreeMap<_, _> = tasks
            .map(|task| (task.id.clone(), task.status.clone()))
            .collect();
        if tasks == self.tasks {
            return;
        }

        let is_done = tasks.values().any(|status| status == DONE);
        self.tasks = tasks;
        cx.notify();
        if !is_done {
            return;
        }
        let on = self.on.clone();
        let replies = self.project.update(cx, |project, _| {
            project.request(Command::ReadReplies { on })
        });
        cx.spawn(async move |this, cx| {
            // Without them the task still has the whole answer.
            if let Ok(Answer::Replies { replies }) = replies.await {
                let _ = this.update(cx, |this, cx| {
                    this.replies = replies;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The comments as they were read. `revision` is from before that: if the user changed one
    /// since, what is here is newer.
    pub fn set(&mut self, comments: Vec<Comment>, revision: u64, cx: &mut Context<Self>) {
        if revision == self.revision && comments != self.all {
            self.all = comments;
            self.follow_tasks(cx);
            cx.notify();
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Those to be shown. The one being edited is shown as what is being written.
    pub fn shown(&self) -> impl Iterator<Item = &Comment> {
        let draft = self.draft.as_ref().map(|draft| &draft.comment);
        let replaced = draft.map(|draft| &draft.id);
        self.all
            .iter()
            .filter(move |item| Some(&item.id) != replaced)
            .chain(draft)
    }

    /// How many are on this file, for the list of files.
    pub fn count(&self, path: &str) -> usize {
        self.all.iter().filter(|item| item.path == path).count()
    }

    pub fn all(&self) -> &[Comment] {
        &self.all
    }

    /// Comments that nobody has got yet.
    pub fn open(&self) -> usize {
        self.all.iter().filter(|item| item.is_open()).count()
    }

    pub fn has_draft(&self, cx: &App) -> bool {
        let draft = self.draft.as_ref();
        draft.is_some_and(|draft| !draft.input.read(cx).value().trim().is_empty())
    }

    /// The file of the comment that is being written.
    pub fn draft_path(&self) -> Option<&str> {
        self.draft.as_ref().map(|draft| &*draft.comment.path)
    }

    pub fn is_writing(&self, id: &str) -> bool {
        let draft = self.draft.as_ref();
        draft.is_some_and(|draft| draft.comment.id == id)
    }

    /// Move the comments on this file to where their lines are in its text now.
    pub fn follow(&mut self, path: &str, text: &str, cx: &mut Context<Self>) {
        let draft = self.draft.as_mut().map(|draft| &mut draft.comment);
        let here = self.all.iter_mut().chain(draft);
        for comment in here.filter(|item| item.path == path) {
            if comment.follow(text) {
                self.lost.remove(&comment.id);
            } else {
                self.lost.insert(comment.id.clone());
            }
        }
        cx.notify();
    }

    /// Begin a comment. One that is being written is kept.
    pub fn begin(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(window, cx);
        let Place {
            path,
            start,
            end,
            quote,
        } = place;
        let comment = Comment {
            id: format!("c-{}", chrono::Utc::now().timestamp_micros()),
            path,
            start,
            end,
            text: String::new(),
            quote,
            by: Author::User,
            note: false,
            written_at: None,
            sent: None,
        };
        self.write(comment, window, cx);
    }

    fn write(&mut self, comment: Comment, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 12)
                .placeholder("What should be different here, or what is unclear")
                .default_value(comment.text.clone())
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
        self.draft = Some(Draft {
            comment,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Make a comment of what is being written, unless it is empty.
    pub fn keep_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        let text = draft.input.read(cx).value().trim().to_owned();
        if !text.is_empty() {
            let comment = Comment {
                text,
                note: false,
                written_at: Some(ui::now()),
                sent: None,
                ..draft.comment
            };
            match self.all.iter_mut().find(|other| other.id == comment.id) {
                Some(other) => *other = comment,
                None => self.all.push(comment),
            }
            self.save(window, cx);
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revision += 1;
        let save = Command::SaveComments {
            on: self.on.clone(),
            comments: self.all.clone(),
        };
        ask(&self.project, save, window, cx, |_, answer, window, cx| {
            if let Err(error) = answer {
                ui::complain(error, window, cx);
            }
        });
        cx.notify();
    }

    /// Have the Executor do what the comments ask.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(window, cx);
        self.sending = true;
        let on = self.on.clone();
        let send = Command::SendComments { on };
        ask(
            &self.project,
            send,
            window,
            cx,
            |this: &mut Self, answer, window, cx| {
                this.sending = false;
                match answer {
                    Ok(Answer::Comments { comments }) => {
                        let sent = comments.iter().rev().find_map(|item| item.sent.clone());
                        this.revision += 1;
                        this.all = comments;
                        this.follow_tasks(cx);
                        if let Some(Sent::Task { id, .. }) = sent {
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

    /// A comment, or the one that is being written.
    pub fn card(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let draft = self.draft.as_ref();
        if let Some(draft) = draft.filter(|draft| draft.comment.id == id) {
            return Some(self.form(draft, cx));
        }
        let comment = self.all.iter().find(|item| item.id == id)?.clone();
        let reply = self.reply(&comment, cx);
        Some(self.written(&comment, reply, cx))
    }

    fn form(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let Comment { start, end, .. } = draft.comment;
        let keep = ui::main_button("keep-comment", "Comment")
            .on_click(cx.listener(|this, _, window, cx| this.keep_draft(window, cx)));
        let drop =
            ui::small_button("drop-comment", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.draft = None;
                cx.notify();
            }));
        frame(cx)
            .child(ui::hint(place(start, end), cx))
            .child(Textarea::new(&draft.input))
            .child(div().flex().items_center().gap_2().child(keep).child(drop))
    }

    /// What Nano answered, and what its task changed.
    fn reply(&mut self, comment: &Comment, cx: &mut Context<Self>) -> Option<Div> {
        let task = self.task(comment, cx).filter(|task| task.status == DONE)?;
        let task = task.id.clone();
        // It may be from before the comment was written again.
        let reply = self
            .replies
            .iter()
            .find(|item| item.comment == comment.id)?;
        let CommentReply {
            text,
            is_shared,
            written_at,
            changed,
            ..
        } = reply.clone();
        let colors = cx.colors();
        let changes = changed.map(|changed| match &*changed {
            // The task may have done what other comments ask.
            [] => ui::hint(format!("{task} changed nothing."), cx).into_any_element(),
            [path, others @ ..] => {
                let name = path.rsplit('/').next().unwrap_or(path);
                let label = match others.len() {
                    0 => format!("{task} changed {name}"),
                    more => format!("{task} changed {} files", more + 1),
                };
                // The file of the comment first.
                let path = changed.iter().find(|path| **path == comment.path);
                let path = path.or(changed.first()).cloned();
                let id = SharedString::from(format!("changes-{}", comment.id));
                let open = ui::small_button(id, label)
                    .tooltip("See the changes, which are in your files")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenTaskChanges {
                            task: task.clone(),
                            path: path.clone(),
                        });
                    }));
                div().flex().child(open).into_any_element()
            }
        });
        let who = match is_shared {
            true => "Nano, about all comments of this task",
            false => "Nano",
        };
        let id = SharedString::from(format!("reply-{}", comment.id));
        let text = match text {
            Some(text) => fold::text_of(id, text, self, cx),
            None => ui::hint("Nano wrote nothing about this comment.", cx),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .pl_3()
                .border_l_2()
                .border_color(colors.accent)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(ui::caption(who, cx))
                        .children(moment(written_at.as_deref(), cx)),
                )
                .child(text)
                .children(changes),
        )
    }

    fn written(&self, comment: &Comment, reply: Option<Div>, cx: &mut Context<Self>) -> Div {
        let colors = cx.colors();
        let button = |name: &str, label: &'static str| {
            ui::small_button(SharedString::from(format!("{name}-{}", comment.id)), label)
        };
        let sent = comment.sent.clone().map(|sent| {
            let label = match &sent {
                Sent::Task { id, .. } => format!("Open {id}"),
                Sent::Conversation { .. } => "Open the chat".into(),
            };
            let id = SharedString::from(format!("sent-{}", comment.id));
            ui::small_button(id, label).on_click(cx.listener(move |_, _, _, cx| match &sent {
                Sent::Task { id, .. } => cx.emit(OpenTask(id.clone())),
                Sent::Conversation { run_id } => cx.emit(OpenDiscussion(run_id.clone())),
            }))
        });
        let id = comment.id.clone();
        let ask_too = button("ask", "Ask for it")
            .tooltip("Send it with your comments")
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(note) = this.all.iter_mut().find(|other| other.id == id) {
                    note.note = false;
                    this.save(window, cx);
                }
            }));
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
            this.write(edited.clone(), window, cx);
        }));
        let id = comment.id.clone();
        let delete =
            button("delete", "Delete").on_click(cx.listener(move |this, _, window, cx| {
                this.all.retain(|other| other.id != id);
                this.save(window, cx);
            }));
        let state = if comment.note {
            ui::badge("note", colors.dim, cx)
        } else if let Some(task) = self.task(comment, cx) {
            let color = ui::status_color(&task.status, cx);
            ui::badge(ui::task_status_name(&task.status), color, cx)
        } else if comment.sent.is_some() {
            ui::badge("sent", colors.green, cx)
        } else {
            ui::badge("not sent", colors.amber, cx)
        };
        let author =
            (comment.by == Author::Supervisor).then(|| ui::badge("Supervisor", colors.accent, cx));
        let is_lost = self.lost.contains(&comment.id);
        frame(cx)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(ui::hint(place(comment.start, comment.end), cx))
                    .children(author)
                    .child(state)
                    .children(moment(comment.time().as_deref(), cx)),
            )
            .child(
                div()
                    .text_color(colors.bright)
                    .child(SharedString::from(comment.text.clone())),
            )
            .when(is_lost, |card| {
                card.child(ui::hint("These lines have changed since.", cx))
            })
            .children(reply)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(sent)
                    .when(comment.note, |row| row.child(ask_too))
                    .child(edit)
                    .child(delete),
            )
    }

    /// How to comment, or what happens with the comments that are there. `wait` is why they cannot
    /// be sent now.
    pub fn bar(
        &self,
        how: &'static str,
        wait: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = cx.colors();
        let open = self.open();
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px(px(18.))
            .py_2()
            .border_t_1()
            .border_color(colors.border);
        if open == 0 {
            return bar.child(ui::hint(how, cx));
        }

        let count = if open == 1 {
            "1 comment".to_owned()
        } else {
            format!("{open} comments")
        };
        let bar = bar.child(ui::badge(count, colors.amber, cx).flex_none());
        if let Some(wait) = wait {
            return bar.child(ui::hint(wait, cx));
        }

        let what = "Nano makes the changes they ask for in one task, and the queue turns on. The Supervisor explains, or writes that task for you to approve.";
        bar.child(ui::hint(what, cx).flex_1().min_w_0())
            .child(
                ui::small_button("discuss-comments", "Ask the Supervisor").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.keep_draft(window, cx);
                        cx.emit(DiscussComments(this.on.clone()));
                    },
                )),
            )
            .child(
                ui::main_button("send-comments", "Send to Nano")
                    .loading(self.sending)
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
    }
}

/// The status of a task whose changes are in the project.
const DONE: &str = "complete";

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

/// When something was written.
fn moment(time: Option<&str>, cx: &App) -> Option<Div> {
    time.map(|time| ui::hint(ui::short_time(time), cx))
}

fn frame(cx: &App) -> Div {
    ui::card(cx)
        // Words among code.
        .font_family(cx.theme().font_family.clone())
        .text_size(px(13.))
}

/// The element of a comment that is gone is empty.
pub fn or_nothing(card: Option<Div>) -> AnyElement {
    card.map_or_else(|| div().into_any_element(), IntoElement::into_any_element)
}
