//! What a review says about single lines, and where those lines are in the changes it read.

use crate::comments::{self, Found};
use anyhow::{Result, ensure};
use ferrus::bridge::{Author, Comment, Line};
use serde::Deserialize;

const REMARKS: usize = 50;

/// A comment as the model writes it. It copies code better than it counts lines.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Remark {
    path: String,
    #[serde(default)]
    line: usize,
    #[serde(default)]
    end_line: Option<usize>,
    #[serde(default)]
    code: Option<String>,
    text: String,
    /// It is for the user, and the task does not correct it.
    #[serde(default)]
    note: Option<bool>,
}

pub(super) fn check(remarks: &[Remark]) -> Result<()> {
    ensure!(
        remarks.len() <= REMARKS,
        "A review takes up to {REMARKS} comments. Put the lesser ones together in the report"
    );
    for (index, remark) in remarks.iter().enumerate() {
        ensure!(
            !remark.path.trim().is_empty() && !remark.text.trim().is_empty(),
            "Comment {} has no path or no text",
            index + 1
        );
    }
    Ok(())
}

/// The remarks as they are shown before the review is saved.
pub(super) fn listed<'a>(remarks: impl IntoIterator<Item = &'a Remark>) -> String {
    let mut text = String::new();
    for remark in remarks {
        let note = if remark.is_note() { " (note)" } else { "" };
        text.push_str(&format!(
            "\n\n**`{}`**{note}\n\n{}",
            remark.at(),
            remark.text.trim()
        ));
    }
    text
}

/// Find the line of each remark in `diff`, which is about `files`. Those on files that it does not
/// show come back.
pub(super) fn place(
    remarks: Vec<Remark>,
    diff: &str,
    files: &[&str],
) -> (Vec<Comment>, Vec<Remark>) {
    let (mut placed, mut elsewhere) = (Vec::new(), Vec::new());
    let now = crate::project::timestamp();
    for remark in remarks {
        let more = remark.end_line.unwrap_or_default();
        let more = more.saturating_sub(remark.line);
        let code = remark.code.as_deref().unwrap_or_default();
        let path = remark.paths().into_iter().find(|path| files.contains(path));
        let found = path.and_then(|path| {
            comments::find(diff, path, remark.line, more, code).map(|found| (path, found))
        });
        let Some((path, found)) = found else {
            elsewhere.push(remark);
            continue;
        };

        let text = remark.text.trim();
        let (start, end, text): (Line, Line, _) = match found {
            Found::Here(start, end) => (start, end, text.to_owned()),
            // The changes do not show the line itself.
            Found::Near(line) if remark.line == 0 => (line, line, text.to_owned()),
            Found::Near(line) => (line, line, format!("On line {}: {text}", remark.line)),
        };
        placed.push(Comment {
            id: format!("r-{}", placed.len() + 1),
            path: path.to_owned(),
            start,
            end,
            text,
            quote: None,
            by: Author::Supervisor,
            note: remark.is_note(),
            written_at: Some(now.clone()),
            sent: None,
        });
    }
    (placed, elsewhere)
}

impl Remark {
    pub(super) fn is_note(&self) -> bool {
        self.note.unwrap_or_default()
    }

    fn at(&self) -> String {
        match self.line {
            0 => self.path.clone(),
            line => format!("{}:{line}", self.path),
        }
    }

    /// The path, also without what a model copies from the header of a diff.
    fn paths(&self) -> Vec<&str> {
        let path = self.path.trim();
        let bare = ["./", "a/", "b/"]
            .iter()
            .filter_map(|prefix| path.strip_prefix(prefix));
        std::iter::once(path).chain(bare).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -3,2 +3,3 @@\n three\n-four\n+FOUR\n+FIVE\n";

    #[test]
    fn remarks_are_put_at_their_lines() {
        let remarks: Vec<Remark> = serde_json::from_value(json!([
            {"path":"b/src/a.rs", "line":9, "end_line":10, "code":"FOUR", "text":"Too loud\n"},
            {"path":"src/a.rs", "line":80, "code":"gone()", "text":"Never called", "note":true},
            {"path":"src/b.rs", "line":2, "text":"Still calls the old name"},
        ]))
        .unwrap();
        check(&remarks).unwrap();
        assert_eq!(
            listed(&remarks[1..]),
            "\n\n**`src/a.rs:80`** (note)\n\nNever called\n\n**`src/b.rs:2`**\n\nStill calls the old name"
        );

        let (placed, elsewhere) = place(remarks, DIFF, &["src/a.rs"]);
        let new = |number| Line {
            before: false,
            number,
        };
        let places: Vec<_> = placed
            .iter()
            .map(|item| (&*item.path, item.start, item.end, &*item.text, item.note))
            .collect();
        assert_eq!(
            places,
            [
                ("src/a.rs", new(4), new(5), "Too loud", false),
                ("src/a.rs", new(5), new(5), "On line 80: Never called", true),
            ]
        );
        assert_eq!(elsewhere.len(), 1);
        assert_eq!(elsewhere[0].at(), "src/b.rs:2");
    }

    #[test]
    fn a_remark_needs_a_place_and_a_text() {
        let remark = |path: &str, text: &str| Remark {
            path: path.into(),
            line: 1,
            end_line: None,
            code: None,
            text: text.into(),
            note: None,
        };
        assert!(check(&[remark("a", "b")]).is_ok());
        assert!(check(&[remark("a", "b"), remark("a", " ")]).is_err());
        assert!(check(&vec![remark("a", "b"); REMARKS + 1]).is_err());
    }
}
