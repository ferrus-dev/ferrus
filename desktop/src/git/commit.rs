//! One commit: its message, and what it changed.

use super::{name_badge, short};
use crate::{
    patch::{self, Content, Patch},
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, CommitDetails};
use gpui::{ClipboardItem, Context, Div, Entity, SharedString, Window, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement;

/// The message leaves room for the changes.
const MESSAGE_HEIGHT: f32 = 220.;

pub struct CommitView {
    project: Entity<Project>,
    id: SharedString,
    /// Without the patch, which is beside them.
    details: Option<Result<CommitDetails, String>>,
    patch: Patch,
}

impl CommitView {
    pub fn new(
        project: Entity<Project>,
        id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            project,
            id,
            details: None,
            patch: Patch::reading(),
        };
        view.read(window, cx);
        view
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }

    pub fn short_id(&self) -> SharedString {
        short(&self.id)
    }

    /// A commit never changes, but its branches and tags do.
    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id.to_string();
        let command = Command::ReadCommit { id };
        ask(&self.project, command, window, cx, |this, answer, _, cx| {
            this.details = Some(answer.and_then(|answer| match answer {
                Answer::Commit { mut commit } => {
                    // The same patch keeps its place on the screen.
                    if matches!(this.patch.content, Content::Reading) {
                        let patch = std::mem::take(&mut commit.patch);
                        this.patch = Patch::new(patch, commit.cut, cx);
                    }
                    Ok(commit)
                }
                _ => Err("ferrus did not return the commit".into()),
            }));
        });
    }

    fn head(&self, details: &CommitDetails, cx: &Context<Self>) -> Div {
        let colors = cx.colors();
        let commit = &details.commit;
        let id = commit.id.clone();
        let copy = ui::small_button("copy-commit", self.short_id())
            .tooltip("Copy the whole ID")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
            });
        let about = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(SharedString::from(commit.author.clone()))
            .child(ui::hint(commit.email.clone(), cx))
            .child(ui::hint(ui::long_time(&commit.written_at), cx))
            .children(commit.names.iter().map(|name| name_badge(name, cx)))
            .when(commit.unpushed, |row| {
                row.child(ui::badge("not pushed", colors.amber, cx))
            })
            .child(copy);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px(px(18.))
            .py_3()
            .child(ui::heading(commit.subject.clone(), cx))
            .child(about)
            .when(commit.parents.len() > 1, |head| {
                let first = short(&commit.parents[0]);
                let text =
                    format!("A merge. Its changes are those since {first}, its first parent.");
                head.child(ui::hint(text, cx))
            })
            .when(!details.body.is_empty(), |head| {
                head.child(ui::mono(details.body.clone(), cx).pt_1())
            })
    }

    fn changes(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hint = |text: SharedString| div().p_6().child(ui::hint(text, cx)).into_any_element();
        match &self.patch.content {
            Content::Reading => hint("Reading the changes...".into()),
            Content::Missing => hint("This commit changed no files.".into()),
            Content::Unknown(reason) => hint(reason.clone()),
            Content::Raw(error) => self.patch.raw(error.clone(), cx),
            Content::Files(state) => {
                let bar = patch::bar(cx)
                    .child(patch::size(&self.patch, cx))
                    .child(div().flex_1())
                    .children(patch::tools(state, cx));
                patch::page(bar, state, |_, _| 0, patch::diff(state), cx).into_any_element()
            }
        }
    }
}

impl Render for CommitView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let page = div().size_full().flex().flex_col();
        let details = match &self.details {
            None => return page.p_6().child(ui::hint("Reading the commit...", cx)),
            Some(Err(error)) => {
                let error = SharedString::from(error);
                let callout = ui::callout(colors.danger, cx).child(error);
                return page.p_6().child(callout);
            }
            Some(Ok(details)) => details,
        };
        page.child(
            div()
                .flex_none()
                .max_h(px(MESSAGE_HEIGHT))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("commit-message")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(self.head(details, cx)),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(colors.border)
                .child(self.changes(cx)),
        )
    }
}
