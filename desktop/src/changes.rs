//! What a task or a specification changed, file by file: as it was handed over, with the comments on
//! it, and as the files are now, where they can be edited.

mod comments;

use crate::{
    comments::{Comments, or_nothing},
    edit::{EditFile, Edited},
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Level, Subject};
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, Global, SharedString, Subscription, Window,
    div, prelude::*, px, uniform_list,
};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    diff::{
        Diff, DiffFile, DiffFileStatus, DiffLinePosition, DiffMode, DiffParseError,
        DiffParseOptions, DiffSide, DiffState,
    },
};
use gpui_kit_assets::IconName;

const FILES_WIDTH: f32 = 250.;
const FILE_HEIGHT: f32 = 44.;
/// Of a comment among the lines.
const CARD_WIDTH: f32 = 760.;
/// Lines of an unreadable patch drawn as plain text.
const RAW_LINES: usize = 2000;

/// The layout chosen last, for the next patch that is opened.
struct Layout(DiffMode);

impl Global for Layout {}

fn layout(cx: &App) -> DiffMode {
    cx.try_global::<Layout>()
        .map_or(DiffMode::Unified, |layout| layout.0)
}

enum Content {
    Reading,
    /// No patch was saved for the task.
    Missing,
    Files(Entity<DiffState>),
    /// Shown as it is, with the reason.
    Raw(SharedString),
    /// Why there is nothing to show.
    Unknown(SharedString),
}

struct Patch {
    text: String,
    cut: bool,
    content: Content,
}

impl Patch {
    fn reading() -> Self {
        Self {
            text: String::new(),
            cut: false,
            content: Content::Reading,
        }
    }

    fn new(text: String, cut: bool, cx: &mut Context<Changes>) -> Self {
        let content = if text.is_empty() {
            Content::Missing
        } else {
            match parse(&text, cut) {
                Ok(files) => {
                    let mode = layout(cx);
                    Content::Files(cx.new(|cx| DiffState::new(files, cx).with_mode(mode)))
                }
                Err(error) => Content::Raw(error.to_string().into()),
            }
        };
        Self { text, cut, content }
    }

    fn files<'a>(&self, cx: &'a App) -> &'a [DiffFile] {
        match &self.content {
            Content::Files(state) => state.read(cx).files(),
            _ => &[],
        }
    }
}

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
        let mode = layout(cx);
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
                let unknown = |reason: SharedString| Patch {
                    content: Content::Unknown(reason),
                    ..Patch::reading()
                };
                match answer {
                    // The same patch keeps its place on the screen.
                    Ok(Answer::Changes { patch, .. })
                        if patch == this.now.text
                            && matches!(this.now.content, Content::Files(_) | Content::Raw(_)) => {}
                    Ok(Answer::Changes { patch, .. }) if patch.is_empty() => {
                        let reason = "The files are again as they were before this work.";
                        this.now = unknown(reason.into());
                    }
                    Ok(Answer::Changes { patch, cut }) => this.now = Patch::new(patch, cut, cx),
                    Ok(_) => this.now = unknown("ferrus did not return the changes".into()),
                    Err(error) => this.now = unknown(error.into()),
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
        let colors = cx.colors();
        let current = state.read(cx).mode();
        let mode = |id: &'static str, label: &'static str, mode: DiffMode| {
            let state = state.clone();
            ui::choice(id, label, current == mode).on_click(move |_, _, cx| {
                cx.set_global(Layout(mode));
                state.update(cx, |state, cx| state.set_mode(mode, cx));
            })
        };
        let step = |id: &'static str, icon: IconName, tip: &'static str, forward: bool| {
            let state = state.clone();
            Button::new(id)
                .icon(Icon::new(icon))
                .ghost()
                .small()
                .tooltip(tip)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| {
                        if forward {
                            state.next_change(cx);
                        } else {
                            state.previous_change(cx);
                        }
                    });
                })
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px(px(18.))
            .h(px(44.))
            .border_b_1()
            .border_color(colors.border)
            .when(done, |bar| bar.child(self.sides(cx)))
            .child(summary(self.shown().files(cx), cx))
            .when(self.shown().cut, |bar| {
                bar.child(ui::badge("too long, cut", colors.amber, cx))
            })
            .child(div().flex_1())
            .children(self.comment_steps(cx))
            .child(step(
                "previous-change",
                IconName::ChevronUp,
                "Previous change",
                false,
            ))
            .child(step(
                "next-change",
                IconName::ChevronDown,
                "Next change",
                true,
            ))
            .child(mode("unified", "Unified", DiffMode::Unified))
            .child(mode("split", "Split", DiffMode::Split))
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

    fn list(&self, state: &Entity<DiffState>, cx: &App) -> impl IntoElement + use<> {
        let shown = state.clone();
        // They are on the lines that were handed over.
        let comments = (self.side == Side::Submitted).then(|| self.comments.clone());
        let colors = cx.colors();
        div()
            .flex_none()
            .w(px(FILES_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(colors.border)
            .child(
                uniform_list(
                    "changed-files",
                    state.read(cx).files().len(),
                    move |range, _, cx| {
                        let files = shown.read(cx).files()[range.clone()].to_vec();
                        range
                            .zip(files)
                            .map(|(index, file)| {
                                let state = shown.clone();
                                let count = comments
                                    .as_ref()
                                    .map_or(0, |comments| comments.read(cx).count(file.path()));
                                let count = (count > 0)
                                    .then(|| ui::badge(count.to_string(), colors.amber, cx));
                                let row = file_row(index, &file, cx).children(count);
                                row.on_click(move |_, _, cx| {
                                    state.update(cx, |state, cx| {
                                        state.set_file_collapsed(file.path(), false, cx);
                                        state.scroll_to_file(file.path(), cx);
                                    });
                                })
                            })
                            .collect()
                    },
                )
                .size_full()
                .px(px(10.))
                .py(px(6.)),
            )
    }

    fn raw(&self, error: SharedString, cx: &App) -> AnyElement {
        let colors = cx.colors();
        let patch = &self.shown().text;
        let total = patch.lines().count();
        let lines = patch.lines().take(RAW_LINES).map(|line| {
            // An empty line still takes its height.
            let line = if line.is_empty() { " " } else { line };
            div().child(SharedString::from(line.to_owned()))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .child(
                ui::callout(colors.amber, cx)
                    .child(format!("These changes are shown as plain text: {error}")),
            )
            .child(
                ui::code_box("raw-patch", 10_000., cx)
                    .flex_1()
                    .min_h_0()
                    .children(lines),
            )
            .when(total > RAW_LINES, |page| {
                page.child(ui::hint(format!("{} more lines", total - RAW_LINES), cx))
            })
            .into_any_element()
    }
}

/// The files of a patch. One that was cut may end anywhere, a file header included.
fn parse(patch: &str, cut: bool) -> Result<Vec<DiffFile>, DiffParseError> {
    let options = DiffParseOptions::new().truncated_hunks(cut);
    DiffFile::parse_with(patch, options).or_else(|error| {
        let whole = patch.rfind("\ndiff --git ").filter(|_| cut);
        match whole {
            Some(end) => DiffFile::parse_with(&patch[..=end], options),
            None => Err(error),
        }
    })
}

/// How many files and lines changed.
pub fn summary(files: &[DiffFile], cx: &App) -> Div {
    let additions = files.iter().map(DiffFile::additions).sum();
    let deletions = files.iter().map(DiffFile::deletions).sum();
    let count = match files.len() {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(ui::mono(count, cx).text_color(cx.colors().text))
        .child(lines(additions, deletions, cx))
}

fn lines(additions: usize, deletions: usize, cx: &App) -> Div {
    let colors = cx.colors();
    div()
        .flex()
        .flex_none()
        .gap(px(6.))
        .when(additions > 0, |row| {
            row.child(ui::mono(format!("+{additions}"), cx).text_color(colors.green))
        })
        .when(deletions > 0, |row| {
            row.child(ui::mono(format!("-{deletions}"), cx).text_color(colors.danger))
        })
}

/// One changed file, to be clicked.
pub fn file_row(index: usize, file: &DiffFile, cx: &App) -> gpui::Stateful<Div> {
    let colors = cx.colors();
    let (folder, name) = file.path().rsplit_once('/').unwrap_or(("", file.path()));
    let note = match file.status() {
        DiffFileStatus::Added => Some(("new", colors.green)),
        DiffFileStatus::Deleted => Some(("deleted", colors.danger)),
        DiffFileStatus::Renamed => Some(("renamed", colors.teal)),
        DiffFileStatus::Copied => Some(("copy", colors.teal)),
        _ if file.is_binary() => Some(("binary", colors.dim)),
        _ => None,
    };
    div()
        .id(("changed-file", index))
        .w_full()
        .h(px(FILE_HEIGHT))
        .flex()
        .items_center()
        .gap_2()
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|row| row.bg(colors.hover))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .text_color(colors.bright)
                        .child(SharedString::from(name.to_owned())),
                )
                .when(!folder.is_empty(), |names| {
                    names.child(
                        ui::mono(folder.to_owned(), cx)
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(colors.dim),
                    )
                }),
        )
        .children(note.map(|(text, color)| ui::badge(text, color, cx)))
        .child(lines(file.additions(), file.deletions(), cx))
}

impl Changes {
    fn diff(&self, state: &Entity<DiffState>, done: bool, cx: &mut Context<Self>) -> Diff {
        let view = cx.entity();
        let diff = Diff::new(state).size_full().border_0().rounded_none();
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
            Content::Raw(error) => self.raw(error.clone(), cx),
            Content::Files(state) => {
                let several = state.read(cx).files().len() > 1;
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.toolbar(state, done, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .when(several, |page| page.child(self.list(state, cx)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .child(self.diff(state, done, cx)),
                            ),
                    )
                    .children(self.comment_bar(cx))
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ONE: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n\
        +++ b/src/a.rs\n@@ -1,2 +1,2 @@\n fn a() {}\n-old\n+new\n";
    const TWO: &str = "diff --git a/i.png b/i.png\nnew file mode 100644\nindex 0..2\n\
        GIT binary patch\n";

    #[test]
    fn a_patch_without_binary_contents_is_read_by_file() {
        let files = parse(&format!("{TWO}{ONE}"), false).unwrap();
        let seen: Vec<_> = files
            .iter()
            .map(|file| (file.path().as_ref(), file.is_binary(), file.additions()))
            .collect();
        assert_eq!(seen, [("i.png", true, 0), ("src/a.rs", false, 1)]);
        assert_eq!(files[0].status(), DiffFileStatus::Added);
    }

    #[test]
    fn a_cut_patch_is_read_as_far_as_it_goes() {
        let patch = format!("{ONE}{ONE}").replacen("a.rs", "b.rs", 4);
        // Every line it may end at after the first file.
        let ends = patch.match_indices('\n').map(|(at, _)| at + 1);
        for end in ends.filter(|end| *end >= ONE.len()) {
            let files = parse(&patch[..end], true).unwrap();
            assert!(files[0].path().as_ref() == "src/b.rs", "{end}");
        }
        assert!(parse("not a patch", true).is_err());
    }
}
