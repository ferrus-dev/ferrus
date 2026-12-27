//! The comments at their lines in a patch.

use super::{Changes, Content, Side};
use crate::{
    comments::{Comments, Place},
    theme::Colors,
};
use ferrus::bridge::{Comment, Line, Subject};
use gpui::{App, Context, SharedString, Window};
use gpui_component::diff::{
    DiffAnnotation, DiffDecoration, DiffLinePosition, DiffLineRange, DiffSide,
};

/// Where the comments are shown: under the last line of each.
pub(super) fn annotations(comments: &Comments) -> Vec<DiffAnnotation> {
    let shown = comments.shown();
    shown
        .map(|item| {
            let id = SharedString::from(item.id.clone());
            DiffAnnotation::line(id, position(&item.path, item.end))
        })
        .collect()
}

/// The lines they are about.
pub(super) fn decorations(comments: &Comments, cx: &App) -> Vec<DiffDecoration> {
    let color = cx.colors().accent.opacity(0.16);
    let open = comments.shown().filter(|item| item.is_open());
    open.map(|item| {
        let path = SharedString::from(item.path.clone());
        let range = DiffLineRange::new(path, side(item.start), item.start.number, item.end.number);
        DiffDecoration::new(range.with_end_side(side(item.end))).with_background(color)
    })
    .collect()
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

impl Changes {
    /// Begin a comment on these lines.
    pub(super) fn comment_on(
        &mut self,
        range: &DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = Place {
            path: range.path().to_string(),
            start: line(range.side(), range.start()),
            end: line(range.end_side(), range.end()),
            quote: None,
        };
        self.comments
            .update(cx, |comments, cx| comments.begin(place, window, cx));
    }

    /// Show the next comment, in the order of the files and their lines.
    pub(super) fn next_comment(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Content::Files(state) = &self.submitted.content else {
            return;
        };
        let files = state.read(cx).files();
        let file = |path: &str| files.iter().position(|file| **file.path() == *path);
        let comments = self.comments.read(cx);
        let mut all: Vec<&Comment> = comments.all().iter().collect();
        all.sort_by_key(|item| (file(&item.path), item.end.number, item.end.before));
        let count = all.len();
        let at = self
            .comment
            .as_ref()
            .and_then(|id| all.iter().position(|item| item.id == *id));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => count.saturating_sub(1),
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        };
        let Some(comment) = all.get(next) else {
            return;
        };
        self.comment = Some(comment.id.clone());
        // A line before it shows that the comment belongs to it.
        let before = Line {
            number: comment.start.number.saturating_sub(1),
            ..comment.start
        };
        let places = [before, comment.start, comment.end].map(|line| position(&comment.path, line));
        let path = comment.path.clone();
        state.update(cx, |state, cx| {
            state.set_file_collapsed(&path, false, cx);
            let place = places.into_iter().find(|place| state.has_line(place));
            if let Some(place) = place {
                state.scroll_to_line(place, cx);
            }
        });
    }

    /// How to comment, or what happens with the comments that are there.
    pub(super) fn comment_bar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.side != Side::Submitted {
            return None;
        }

        let wait = match self.status(cx).as_deref() {
            Some("complete") => None,
            Some("failed") => Some(
                "The task failed, so its changes are not in your files. Comments can be sent once it is done.",
            ),
            _ if matches!(self.subject, Subject::Review { .. }) => None,
            _ => Some("Comments are kept, and can be sent once the task is done."),
        };
        let how =
            "To comment, click + beside a line. Drag over the line numbers to choose several.";
        let bar = |comments: &mut Comments, cx: &mut Context<Comments>| comments.bar(how, wait, cx);
        Some(self.comments.update(cx, bar))
    }
}
