//! The files that differ from the last commit, and the choice of those for the next one.

use super::work;
use crate::{
    patch::{self, Content, Patch},
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, ChangeKind, ChangedFile, Command, Uncommitted};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, SharedString, Subscription, Window, div,
    prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable,
    checkbox::Checkbox,
    input::{Textarea, TextareaState},
};
use std::{collections::HashSet, ops::Range};

const FILES_WIDTH: f32 = 300.;

/// The user wants to commit the chosen files. Text of them may not be saved yet.
pub struct AskToCommit;

/// They are in the history now, as this says.
pub struct Committed(pub SharedString);

impl EventEmitter<AskToCommit> for UncommittedView {}
impl EventEmitter<Committed> for UncommittedView {}

pub struct UncommittedView {
    project: Entity<Project>,
    /// Without the patch, which is beside them.
    changes: Option<Result<Uncommitted, String>>,
    patch: Patch,
    /// The files that are not for the next commit. A file is chosen until the user says otherwise.
    left_out: HashSet<String>,
    message: Entity<TextareaState>,
    /// The model of the Supervisor writes the message.
    suggesting: bool,
    committing: bool,
    problem: Option<SharedString>,
    _events: [Subscription; 2],
}

impl UncommittedView {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder("What this commit changes, and why")
        });
        Self {
            _events: [
                // Git may be busy with something else.
                cx.observe(&project, |_, _, cx| cx.notify()),
                cx.observe(&message, |_, _, cx| cx.notify()),
            ],
            project,
            changes: None,
            patch: Patch::reading(),
            left_out: HashSet::new(),
            message,
            suggesting: false,
            committing: false,
            problem: None,
        }
    }

    /// Whether leaving the application would lose a message.
    pub fn has_unsaved_text(&self, cx: &App) -> bool {
        !self.message.read(cx).value().trim().is_empty()
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = Command::ReadUncommitted;
        ask(&self.project, command, window, cx, |this, answer, _, cx| {
            this.changes = Some(answer.and_then(|answer| match answer {
                Answer::Uncommitted { mut changes } => {
                    let patch = std::mem::take(&mut changes.patch);
                    // The same patch keeps its place on the screen.
                    if patch != this.patch.text || matches!(this.patch.content, Content::Reading) {
                        this.patch = Patch::new(patch, changes.cut, cx);
                    }
                    Ok(changes)
                }
                _ => Err("ferrus did not return the changes".into()),
            }));
        });
    }

    fn files(&self) -> &[ChangedFile] {
        match &self.changes {
            Some(Ok(changes)) => &changes.files,
            _ => &[],
        }
    }

    fn is_chosen(&self, file: &ChangedFile) -> bool {
        !self.left_out.contains(&file.path)
    }

    /// Whether a file of the project is chosen. Git counts from the top of the repository.
    pub fn is_for_commit(&self, path: &str) -> bool {
        let Some(Ok(changes)) = &self.changes else {
            return false;
        };
        let is_same = |file: &ChangedFile| file.path.strip_prefix(&changes.folder) == Some(path);
        self.chosen().any(is_same)
    }

    /// The files for the next commit.
    fn chosen(&self) -> impl Iterator<Item = &ChangedFile> {
        self.files().iter().filter(|file| self.is_chosen(file))
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = Command::CommitFiles {
            files: self.chosen().cloned().collect(),
            message: self.message.read(cx).value().to_string(),
        };
        self.committing = true;
        self.problem = None;
        ask(
            &self.project,
            command,
            window,
            cx,
            move |this, answer, window, cx| {
                this.committing = false;
                match answer {
                    Ok(Answer::GitDone {
                        text,
                        stopped: false,
                    }) => {
                        this.message
                            .update(cx, |message, cx| message.set_value("", window, cx));
                        cx.emit(Committed(text.into()));
                    }
                    Ok(Answer::GitDone { text, .. }) => this.problem = Some(text.into()),
                    Ok(_) => this.problem = Some("ferrus did not say what it did".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
                this.read(window, cx);
            },
        );
        cx.notify();
    }

    /// Nothing is committed. The text stays when there is no answer.
    fn suggest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = Command::SuggestMessage {
            files: self.chosen().cloned().collect(),
            written: self.message.read(cx).value().to_string(),
        };
        self.suggesting = true;
        self.problem = None;
        ask(
            &self.project,
            command,
            window,
            cx,
            |this, answer, window, cx| {
                this.suggesting = false;
                match answer {
                    Ok(Answer::Suggestion { text }) => this
                        .message
                        .update(cx, |message, cx| message.set_value(text, window, cx)),
                    Ok(_) => this.problem = Some("ferrus did not return a message".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
            },
        );
        cx.notify();
    }

    /// The message and the choice stay as they are.
    fn is_busy(&self) -> bool {
        self.committing || self.suggesting
    }

    /// Why nothing can be committed now.
    fn obstacle(&self, cx: &App) -> Option<&'static str> {
        if self.chosen().next().is_none() {
            Some("Choose the files for the commit.")
        } else if self.message.read(cx).value().trim().is_empty() {
            Some("Write a message first.")
        } else if !self.committing && work::action(&self.project, cx).is_some() {
            Some("Git is still busy.")
        } else {
            None
        }
    }

    fn form(&self, cx: &mut Context<Self>) -> Div {
        let count = self.chosen().count();
        let label = match count {
            1 => "Commit 1 file".to_owned(),
            count => format!("Commit {count} files"),
        };
        let busy = self.is_busy();
        let obstacle = self.obstacle(cx).filter(|_| !busy);
        let suggest = ui::small_button("suggest-message", "Suggest")
            .tooltip("The Supervisor's model writes the message from the chosen changes. If you have begun one, it goes on from there.")
            .loading(self.suggesting)
            .disabled(busy || count == 0)
            .on_click(cx.listener(|this, _, window, cx| this.suggest(window, cx)));
        let commit = ui::main_button("commit", label)
            .loading(self.committing)
            .disabled(busy || obstacle.is_some())
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AskToCommit)));
        let progress = work::progress(&self.project, cx).filter(|_| self.committing);
        let problem = self.problem.as_ref().map(|problem| {
            let close = cx.listener(|this, _, _, cx| {
                this.problem = None;
                cx.notify();
            });
            work::problem(problem, close, cx)
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .px(px(18.))
            .py_3()
            .child(Textarea::new(&self.message).disabled(busy))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_3()
                    .children(progress.map(|progress| progress.flex_1().min_w_0()))
                    .children(obstacle.map(|obstacle| ui::hint(obstacle, cx)))
                    .when(self.suggesting, |row| {
                        row.child(ui::hint("The Supervisor's model reads the changes...", cx))
                    })
                    .child(suggest)
                    .child(commit),
            )
            .children(problem)
    }

    fn choose_all(&mut self, all: bool) {
        self.left_out = match all {
            true => HashSet::new(),
            false => self.files().iter().map(|file| file.path.clone()).collect(),
        };
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.colors();
        let (all, chosen) = (self.files().len(), self.chosen().count());
        let more = matches!(&self.changes, Some(Ok(changes)) if changes.more);
        let every = Checkbox::new("choose-all")
            .checked(chosen == all)
            .disabled(self.is_busy())
            .accessibility_label("Choose all files")
            .on_change(cx.listener(|this, all: &bool, _, cx| {
                this.choose_all(*all);
                cx.notify();
            }));
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px(px(18.))
            .h(px(36.))
            .child(every)
            .child(ui::hint(format!("{chosen} of {all} files"), cx))
            .when(more, |head| {
                head.child(ui::badge("there are more", colors.amber, cx))
            });
        let rows = uniform_list("uncommitted", all, cx.processor(Self::rows));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(FILES_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(colors.border)
            .child(head)
            .child(rows.flex_1().min_h_0().px(px(10.)).pb(px(6.)))
    }

    fn rows(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let files = self.files().get(range.clone()).unwrap_or_default();
        let rows = range
            .zip(files)
            .map(|(index, file)| self.row(index, file, cx));
        rows.collect()
    }

    fn row(&self, index: usize, file: &ChangedFile, cx: &Context<Self>) -> Div {
        let colors = cx.colors();
        let note = match file.kind {
            ChangeKind::Added => Some(("new", colors.green)),
            ChangeKind::Deleted => Some(("deleted", colors.danger)),
            ChangeKind::Renamed => Some(("renamed", colors.teal)),
            ChangeKind::Changed => None,
        };
        let mut shown = self.patch.files(cx).iter();
        let shown = shown.find(|shown| *shown.path() == file.path);
        let (path, chosen) = (file.path.clone(), file.path.clone());
        let row = patch::path_row(index, &file.path, note, shown, cx)
            .flex_1()
            .min_w_0()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Content::Files(state) = &this.patch.content {
                    patch::go_to(state, &path, cx);
                }
            }));
        let choose = Checkbox::new(("choose", index))
            .checked(self.is_chosen(file))
            .disabled(self.is_busy())
            .accessibility_label(file.path.clone())
            .on_change(cx.listener(move |this, is_chosen: &bool, _, cx| {
                match is_chosen {
                    true => this.left_out.remove(&chosen),
                    false => this.left_out.insert(chosen.clone()),
                };
                cx.notify();
            }));
        div()
            .flex()
            .items_center()
            .w_full()
            .pl(px(8.))
            .child(choose)
            .child(row)
    }

    fn changes(&self, cx: &mut Context<Self>) -> AnyElement {
        let hint = |text: SharedString| div().p_6().child(ui::hint(text, cx)).into_any_element();
        let bar = patch::bar(cx)
            .border_t_1()
            .child(patch::size(&self.patch, cx))
            .child(div().flex_1());
        let (bar, content) = match &self.patch.content {
            Content::Reading | Content::Missing => (bar, hint("There is no text to show.".into())),
            Content::Unknown(reason) => (bar, hint(reason.clone())),
            Content::Raw(error) => (bar, self.patch.raw(error.clone(), cx)),
            Content::Files(state) => (
                bar.children(patch::tools(state, cx)),
                patch::diff(state).into_any_element(),
            ),
        };
        patch::columns(bar, Some(self.list(cx)), content).into_any_element()
    }
}

impl Render for UncommittedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().size_full().flex().flex_col();
        match &self.changes {
            None => page
                .p_6()
                .child(ui::hint("Comparing with the last commit...", cx)),
            Some(Err(error)) => {
                let error = SharedString::from(error);
                page.p_6()
                    .child(ui::callout(cx.colors().danger, cx).child(error))
            }
            Some(Ok(changes)) if changes.files.is_empty() => page.p_6().child(ui::hint(
                "Everything is committed. Changes appear here.",
                cx,
            )),
            Some(Ok(_)) => page
                .child(self.form(cx))
                .child(div().flex_1().min_h_0().child(self.changes(cx))),
        }
    }
}
