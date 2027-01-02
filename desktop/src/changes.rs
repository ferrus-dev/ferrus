//! What a task or a specification changed, file by file: as it was handed over, with the comments on
//! it, and as the files are now, where they can be edited.

mod comments;

use crate::{
    comments::{Comments, or_nothing},
    edit::{EditFile, Edited},
    patch::{self, Content, Patch},
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Level, Subject};
use gpui::{
    App, Context, Div, ElementId, Entity, SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    diff::{Diff, DiffFile, DiffFileStatus, DiffLinePosition, DiffSide, DiffState},
};
use gpui_kit_assets::IconName;

/// Of a comment among the lines.
const CARD_WIDTH: f32 = 760.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    /// What was handed over. It never changes, so comments stay at their lines.
    Submitted,
    /// The same files now, compared with how they were before the work.
    Now,
}

pub struct Changes {
    project: Entity<Project>,
    subject: Subject,
    submitted: Patch,
    now: Patch,
    side: Side,
    pub comments: Entity<Comments>,
    /// The file to show once the patch is there.
    wanted: Option<String>,
    /// The comment that was looked for last.
    comment: Option<String>,
    edit: Option<(Entity<EditFile>, Subscription)>,
    _changes: [Subscription; 2],
}

impl Changes {
    pub fn new(project: Entity<Project>, subject: Subject, cx: &mut Context<Self>) -> Self {
        let comments = cx.new(|cx| Comments::new(project.clone(), subject.clone(), cx));
        Self {
            _changes: [
                // The status of the task says what can be done here.
                cx.observe(&project, |_, _, cx| cx.notify()),
                cx.observe(&comments, |_, _, cx| cx.notify()),
            ],
            project,
            subject,
            submitted: Patch::reading(),
            now: Patch::reading(),
            side: Side::Submitted,
            comments,
            wanted: None,
            comment: None,
            edit: None,
        }
    }

    /// Show another patch. The same one keeps its place on the screen.
    pub fn set(&mut self, patch: Option<String>, cut: bool, cx: &mut Context<Self>) {
        let patch = patch.unwrap_or_default();
        if patch != self.submitted.text || matches!(self.submitted.content, Content::Reading) {
            self.submitted = Patch::new(patch, cut, cx);
            cx.notify();
        }
        if let (Some(path), Content::Files(state)) = (self.wanted.take(), &self.submitted.content) {
            state.update(cx, |state, cx| state.scroll_to_file(&path, cx));
        }
    }

    /// Whether leaving would lose text of the user.
    pub fn has_unsaved_text(&self, cx: &App) -> bool {
        let edit = self.edit.as_ref();
        self.comments.read(cx).has_draft(cx)
            || edit.is_some_and(|(edit, _)| edit.read(cx).is_changed(cx))
    }

    /// The file that is edited here, when its text is not saved.
    pub fn unsaved_file(&self, cx: &App) -> Option<SharedString> {
        let (edit, _) = self.edit.as_ref()?;
        let edit = edit.read(cx);
        edit.is_changed(cx).then(|| edit.path().clone())
    }

    fn shown(&self) -> &Patch {
        match self.side {
            Side::Submitted => &self.submitted,
            Side::Now => &self.now,
        }
    }

    /// The status of the task, when it is about one.
    fn status(&self, cx: &App) -> Option<String> {
        let Subject::Task { id } = &self.subject else {
            return None;
        };
        let state = self.project.read(cx).state.as_ref()?;
        let mut tasks = state.tasks.iter();
        let task = tasks.find(|task| task.id == *id)?;
        Some(task.status.clone())
    }

    /// About to be shown, from the start or at one file.
    pub fn open(&mut self, path: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let mode = patch::layout(cx);
        if self.side == Side::Now {
            self.read_now(None, window, cx);
        }
        self.wanted = match self.shown().content {
            Content::Reading => path.map(str::to_owned),
            _ => None,
        };
        if let Content::Files(state) = &self.shown().content {
            state.update(cx, |state, cx| {
                state.set_mode(mode, cx);
                if let Some(path) = path {
                    state.set_file_collapsed(path, false, cx);
                    state.scroll_to_file(path, cx);
                }
            });
        }
    }

    fn show(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.side = side;
        self.open(None, window, cx);
        cx.notify();
    }

    /// Read the files as they are now, and show this line of them.
    fn read_now(
        &mut self,
        at: Option<(SharedString, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of = self.subject.clone();
        ask(
            &self.project,
            Command::ReadCurrentChanges { of },
            window,
            cx,
            move |this, answer, _, cx| {
                match answer {
                    // The same patch keeps its place on the screen.
                    Ok(Answer::Changes { patch, .. })
                        if patch == this.now.text
                            && matches!(this.now.content, Content::Files(_) | Content::Raw(_)) => {}
                    Ok(Answer::Changes { patch, .. }) if patch.is_empty() => {
                        let reason = "The files are again as they were before this work.";
                        this.now = Patch::unknown(reason);
                    }
                    Ok(Answer::Changes { patch, cut }) => this.now = Patch::new(patch, cut, cx),
                    Ok(_) => this.now = Patch::unknown("ferrus did not return the changes"),
                    Err(error) => this.now = Patch::unknown(error),
                }
                if let (Some((path, line)), Content::Files(state)) = (at, &this.now.content) {
                    state.update(cx, |state, cx| {
                        // Some lines before it, so that the header does not cover it.
                        let place = (line.saturating_sub(4).max(1)..=line)
                            .map(|line| {
                                DiffLinePosition::new(path.clone(), DiffSide::Modified, line)
                            })
                            .find(|line| state.has_line(line));
                        match place {
                            Some(line) => state.scroll_to_line(line, cx),
                            None => state.scroll_to_file(&path, cx),
                        }
                    });
                }
            },
        );
    }

    /// Open a file of the project where the user is looking.
    fn edit(&mut self, file: &DiffFile, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Files(state) = &self.shown().content else {
            return;
        };
        let top = state.read(cx).top_visible_line(DiffSide::Modified);
        let line = top
            .filter(|top| top.path() == file.path())
            .map(|top| top.line())
            .or_else(|| {
                let mut lines = file.source_lines();
                lines.find_map(|(at, _)| (at.side() == DiffSide::Modified).then(|| at.line()))
            });
        let (project, path, language) =
            (self.project.clone(), file.path().clone(), file.language());
        let edited = path.clone();
        let edit = cx
            .new(|cx| EditFile::new(project, path, language, line.unwrap_or(1), None, window, cx));
        let events = cx.subscribe_in(&edit, window, move |this, _, event, window, cx| {
            if matches!(event, Edited::NotSaved) {
                return;
            }
            this.edit = None;
            if let Edited::Saved { line } = event {
                ui::notify(Level::Success, "Saved in your files", window, cx);
                this.side = Side::Now;
                this.read_now(Some((edited.clone(), *line)), window, cx);
            }
            cx.notify();
        });
        self.edit = Some((edit, events));
        cx.notify();
    }

    pub fn is_saved(&self) -> bool {
        matches!(self.submitted.content, Content::Files(_) | Content::Raw(_))
    }

    pub fn files<'a>(&self, cx: &'a App) -> &'a [DiffFile] {
        self.submitted.files(cx)
    }

    /// The page without its changes keeps the way back to the others.
    fn sides(&self, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str, label: &'static str, tip: &'static str, side: Side| {
            ui::choice(id, label, self.side == side)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| this.show(side, window, cx)))
        };
        div()
            .flex()
            .gap_2()
            .child(button(
                "submitted",
                match self.subject {
                    Subject::Review { .. } => "As reviewed",
                    _ => "As submitted",
                },
                "How the files were then, with the comments",
                Side::Submitted,
            ))
            .child(button(
                "now",
                "As it is now",
                "The same files in your project, compared with how they were before this work",
                Side::Now,
            ))
    }

    fn toolbar(&self, state: &Entity<DiffState>, done: bool, cx: &mut Context<Self>) -> Div {
        patch::bar(cx)
            .when(done, |bar| bar.child(self.sides(cx)))
            .child(patch::size(self.shown(), cx))
            .child(div().flex_1())
            .children(self.comment_steps(cx))
            .children(patch::tools(state, cx))
    }

    /// The way from comment to comment, which may be far from each other.
    fn comment_steps(&self, cx: &mut Context<Self>) -> Option<Div> {
        let count = self.comments.read(cx).all().len();
        if count == 0 || self.side == Side::Now {
            return None;
        }

        let step = |id: &'static str, icon: IconName, tip: &'static str, forward: bool| {
            Button::new(id)
                .icon(Icon::new(icon))
                .ghost()
                .small()
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.next_comment(forward, cx)))
        };
        let row = div()
            .flex()
            .items_center()
            .pr_2()
            .text_color(cx.colors().dim)
            .child(Icon::new(IconName::MessageSquare).xsmall())
            .child(ui::mono(count.to_string(), cx).px_1());
        Some(
            row.child(step(
                "previous-comment",
                IconName::ChevronUp,
                "Previous comment",
                false,
            ))
            .child(step(
                "next-comment",
                IconName::ChevronDown,
                "Next comment",
                true,
            )),
        )
    }
}

impl Changes {
    fn diff(&self, state: &Entity<DiffState>, done: bool, cx: &mut Context<Self>) -> Diff {
        let view = cx.entity();
        let diff = patch::diff(state);
        let diff = if done {
            let view = view.clone();
            diff.render_header_suffix(move |file, _, _| {
                let (view, edited) = (view.clone(), file.clone());
                let id = SharedString::from(format!("edit-{}", file.path()));
                div().when(can_edit(file), |header| {
                    header.child(
                        Button::new(id)
                            .icon(Icon::new(IconName::Pencil))
                            .label("Edit")
                            .ghost()
                            .xsmall()
                            .on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.edit(&edited, window, cx));
                            }),
                    )
                })
            })
        } else {
            diff
        };
        if self.side == Side::Now {
            return diff;
        }

        let written = self.comments.clone();
        let comments = self.comments.read(cx);
        diff.annotations(comments::annotations(comments))
            .decorations(comments::decorations(comments, cx))
            .on_add_annotation(move |range, window, cx| {
                view.update(cx, |this, cx| this.comment_on(range, window, cx));
            })
            .render_annotation(move |annotation, _, cx| {
                let ElementId::Name(id) = annotation.id() else {
                    return div().into_any_element();
                };
                let card = written.update(cx, |comments, cx| comments.card(id, cx));
                or_nothing(card.map(|card| card.mx_3().my_2().max_w(px(CARD_WIDTH))))
            })
    }
}

fn can_edit(file: &DiffFile) -> bool {
    file.status() != DiffFileStatus::Deleted && !file.is_binary()
}

impl Render for Changes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((edit, _)) = &self.edit {
            return edit.clone().into_any_element();
        }

        let done = match self.subject {
            Subject::Task { .. } => self.status(cx).as_deref() == Some("complete"),
            _ => true,
        };
        let hint = |text: SharedString, cx: &mut Context<Self>| {
            let sides = (self.side == Side::Now).then(|| self.sides(cx));
            div()
                .p_6()
                .flex()
                .flex_col()
                .gap_4()
                .children(sides)
                .child(ui::hint(text, cx))
                .into_any_element()
        };
        match &self.shown().content {
            Content::Reading => hint("Reading the changes...".into(), cx),
            Content::Missing => hint("No changes were kept.".into(), cx),
            Content::Unknown(reason) => hint(reason.clone(), cx),
            Content::Raw(error) => self.shown().raw(error.clone(), cx),
            Content::Files(state) => {
                let bar = self.toolbar(state, done, cx);
                // They are on the lines that were handed over.
                let comments = (self.side == Side::Submitted).then(|| self.comments.clone());
                let marks = move |path: &str, cx: &App| {
                    let comments = comments.as_ref();
                    comments.map_or(0, |comments| comments.read(cx).count(path))
                };
                patch::page(bar, state, marks, self.diff(state, done, cx), cx)
                    .children(self.comment_bar(cx))
                    .into_any_element()
            }
        }
    }
}
