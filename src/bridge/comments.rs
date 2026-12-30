//! Comments on lines, and the changes and files they are on.

use serde::{Deserialize, Serialize};

/// What comments are on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Subject {
    /// What a task changed.
    Task { id: String },
    /// What all tasks of a specification had changed when it was reviewed.
    Review { id: String },
    /// The files of the project.
    Files,
}

/// What the user or a review says about some lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub path: String,
    pub start: Line,
    pub end: Line,
    pub text: String,
    /// The first lines of the place, for a comment on a file. A patch has its lines, and never
    /// changes.
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    pub by: Author,
    /// A remark for the user to know, which is not sent.
    #[serde(default)]
    pub note: bool,
    /// When it got this text. Comments from before this was kept have none, see [`Comment::time`].
    #[serde(default)]
    pub written_at: Option<String>,
    /// `None` until it is sent.
    pub sent: Option<Sent>,
}

impl Comment {
    /// How many of its lines a comment on a file keeps.
    pub const QUOTED: usize = 40;

    /// When it was written, as far as that is known.
    pub fn time(&self) -> Option<String> {
        // The window has always made the ID of a new comment from the time, in microseconds.
        let from_id = || {
            let micros = self.id.strip_prefix("c-")?.parse().ok()?;
            let time = chrono::DateTime::from_timestamp_micros(micros)?;
            Some(time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        };
        self.written_at.clone().or_else(from_id)
    }

    /// Whether it waits to be sent.
    pub fn is_open(&self) -> bool {
        self.sent.is_none() && !self.note
    }

    /// Where its lines are in a file that has changed since, by their text: the first and the last
    /// one. `None` when the file no longer has them.
    pub fn place_in(&self, text: &str) -> Option<(usize, usize)> {
        let quote: Vec<_> = self.quote.as_deref()?.lines().map(str::trim_end).collect();
        let lines: Vec<_> = text.lines().map(str::trim_end).collect();
        let starts = lines.windows(quote.len().max(1)).enumerate();
        let starts = starts.filter(|(_, lines)| *lines == quote);
        let start = starts
            .map(|(at, _)| at + 1)
            .min_by_key(|start| start.abs_diff(self.start.number))?;
        let end = start + self.end.number.saturating_sub(self.start.number);
        Some((start, end.min(lines.len())))
    }

    /// Move it to where its lines are now. Says whether the file still has them.
    pub fn follow(&mut self, text: &str) -> bool {
        let place = self.place_in(text);
        if let Some((start, end)) = place {
            self.start.number = start;
            self.end.number = end;
        }
        place.is_some()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    #[default]
    User,
    Supervisor,
}

/// A line of a file, or of a patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// The number is that of the file before the change, which is where deleted lines are.
    pub before: bool,
    /// Counted from one.
    pub number: usize,
}

/// Where a comment went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sent {
    Task {
        id: String,
        /// Which comment of the task it is, counted from one. The answer has this number.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<usize>,
    },
    Conversation {
        run_id: String,
    },
}

/// What came of a comment in a task that is complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentReply {
    /// The ID of the comment.
    pub comment: String,
    /// What Nano wrote about it, in Markdown. `None` when it wrote nothing.
    pub text: Option<String>,
    /// Nano wrote one text about all comments of the task.
    pub is_shared: bool,
    /// When Nano handed the work over.
    #[serde(default)]
    pub written_at: Option<String>,
    /// The files that the whole task changed. `None` when that is not known.
    pub changed: Option<Vec<String>>,
}

/// What a review of a whole specification found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpecReview {
    pub id: String,
    /// Markdown.
    pub report: String,
    /// The task that corrects it, if something had to be corrected.
    pub task_id: Option<String>,
    pub reviewed_at: String,
    /// How many comments on lines there are.
    pub comments: usize,
    /// Whether the changes it was about were kept.
    pub has_changes: bool,
    /// It was about work that has been archived since.
    pub earlier: bool,
}

/// A review with the changes it was about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewDetails {
    pub spec_path: String,
    pub spec_title: String,
    pub review: SpecReview,
    /// For reading, like the patch of a task.
    pub patch: Option<String>,
    pub patch_cut: bool,
    pub comments: Vec<Comment>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_follows_its_lines() {
        let line = |number| Line {
            before: false,
            number,
        };
        let mut comment = Comment {
            id: "a".into(),
            path: "a.rs".into(),
            start: line(2),
            end: line(3),
            text: "Why?".into(),
            quote: Some("  one();\n  two();".into()),
            by: Author::User,
            note: false,
            written_at: None,
            sent: None,
        };
        let place = |text: &str| comment.place_in(text);
        assert_eq!(place("{\n  one();\n  two();\n}\n"), Some((2, 3)));
        assert_eq!(place("a\nb\nc\n  one();\r\n  two();\r\n"), Some((4, 5)));
        // The nearest of several.
        let twice = "  one();\n  two();\n\n\n\n\n  one();\n  two();\n";
        assert_eq!(place(twice), Some((1, 2)));
        assert_eq!(place("  one();\n  other();\n"), None);
        assert_eq!(place(""), None);

        assert!(comment.follow("a\nb\nc\n  one();\n  two();\n"));
        assert_eq!((comment.start, comment.end), (line(4), line(5)));
        assert!(!comment.follow("nothing"));
        assert_eq!(comment.start, line(4));
    }

    #[test]
    fn an_older_comment_has_its_time_in_the_id() {
        let read = |id: &str, more: &str| {
            let line = r#"{"before":false,"number":1}"#;
            let text = format!(
                r#"{{"id":"{id}","path":"a.rs","start":{line},"end":{line},"text":"Why?","sent":null{more}}}"#
            );
            serde_json::from_str::<Comment>(&text).unwrap().time()
        };
        let time = |time: &str| Some(time.to_owned());
        assert_eq!(read("c-1766910458000000", ""), time("2025-12-28T08:27:38Z"));
        assert_eq!(read("r-1", ""), None);
        assert_eq!(read("c-new", ""), None);
        let known = r#","written_at":"2026-12-29T09:00:00Z""#;
        assert_eq!(
            read("c-1766910458000000", known),
            time("2026-12-29T09:00:00Z")
        );
    }
}
