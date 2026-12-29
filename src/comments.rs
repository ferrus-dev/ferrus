//! Comments on lines of a change or of a file: where they are kept, the lines they are about, and how
//! a task reads them. The user writes them in the desktop application, the Supervisor in a review.

use anyhow::{Context, Result};
use ferrus::bridge::{Comment, Line, Sent};
use std::path::Path;

const FILE: &str = "COMMENTS.json";
/// Quoted of one line.
const LINE_CHARS: usize = 400;

#[cfg(feature = "bridge")]
pub(crate) async fn read(directory: &Path) -> Vec<Comment> {
    let text = tokio::fs::read(directory.join(FILE)).await.ok();
    let comments = text.and_then(|text| serde_json::from_slice(&text).ok());
    comments.unwrap_or_default()
}

pub(crate) async fn write(directory: &Path, comments: &[Comment]) -> Result<()> {
    let result = async {
        let text = serde_json::to_vec_pretty(comments)?;
        let file = directory.join(FILE);
        // A crash must not leave half of what the user wrote.
        let new = file.with_extension("json.new");
        tokio::fs::create_dir_all(directory).await?;
        tokio::fs::write(&new, text).await?;
        tokio::fs::rename(&new, file).await?;
        anyhow::Ok(())
    };
    result.await.context("Cannot save the comments")
}

/// How the submission of a task with comments answers them. The numbers are those of [`listed`].
pub(crate) const ANSWERS: &str = "- Begin the submission with an answer to each comment, under a heading with its number, such as `### 1`: what you did, or why not. The user reads it beside the comment, so write only what matters there";

/// The open ones went into this task, in the order in which [`listed`] has them.
pub(crate) fn mark_sent(comments: &mut [Comment], task_id: &str) {
    let open = comments.iter_mut().filter(|comment| comment.is_open());
    for (index, comment) in open.enumerate() {
        comment.sent = Some(Sent::Task {
            id: task_id.to_owned(),
            number: Some(index + 1),
        });
    }
}

/// Each comment with its place and the lines it is about, which are in `patch` or in the comment.
pub(crate) fn listed<'a>(
    comments: impl IntoIterator<Item = &'a Comment>,
    patch: Option<&str>,
) -> String {
    let mut text = String::new();
    for (index, comment) in comments.into_iter().enumerate() {
        let Comment { path, .. } = comment;
        text.push_str(&format!(
            "\n### {}. `{path}`, {}\n\n",
            index + 1,
            place(comment)
        ));
        let quoted = match patch {
            Some(patch) => quote(patch, path, comment.start, comment.end),
            None => comment.quote.as_ref().map(|quote| {
                let quote: Vec<_> = quote.lines().collect();
                let all = comment.end.number.saturating_sub(comment.start.number) + 1;
                cut(&quote, all.max(quote.len()))
            }),
        };
        if let Some(quote) = quoted {
            // Longer than any fence in the quoted lines.
            let ticks = quote.split(|c| c != '`').map(str::len).max();
            let fence = "`".repeat(ticks.unwrap_or_default().max(2) + 1);
            let language = patch.map_or("", |_| "diff");
            text.push_str(&format!("{fence}{language}\n{quote}{fence}\n\n"));
        }
        for line in comment.text.trim().lines() {
            text.push_str(format!("> {line}").trim_end());
            text.push('\n');
        }
    }
    text
}

/// Which lines a comment is about, in words.
pub(crate) fn place(comment: &Comment) -> String {
    let (start, end) = (&comment.start, &comment.end);
    if start == end {
        format!("line {}", numbered(start))
    } else {
        format!("lines {} to {}", numbered(start), numbered(end))
    }
}

fn numbered(line: &Line) -> String {
    if line.before {
        format!("{} before the change", line.number)
    } else {
        line.number.to_string()
    }
}

/// The first of `all` lines.
fn cut(lines: &[&str], all: usize) -> String {
    let shown = lines.len().min(Comment::QUOTED);
    let mut text = String::new();
    for line in &lines[..shown] {
        // Of generated code the beginning is enough to find the place.
        text.extend(line.chars().take(LINE_CHARS));
        text.push('\n');
    }
    if all > shown {
        text.push_str(&format!("... {} more lines\n", all - shown));
    }
    text
}

/// The lines of the patch from `start` to `end`, each with its mark.
fn quote(patch: &str, path: &str, start: Line, end: Line) -> Option<String> {
    let lines = lines(patch, path);
    let first = lines.iter().position(|line| line.is(start))?;
    let rest = &lines[first..];
    let count = rest.iter().position(|line| line.is(end));
    let quoted: Vec<_> = rest[..count.map_or(rest.len(), |last| last + 1)]
        .iter()
        .map(|line| line.text)
        .collect();
    Some(cut(&quoted, quoted.len()))
}

/// A line of a patch. One that did not change has a number on both sides.
struct PatchLine<'a> {
    before: Option<usize>,
    after: Option<usize>,
    /// With its mark.
    text: &'a str,
}

impl PatchLine<'_> {
    fn is(&self, line: Line) -> bool {
        let number = if line.before { self.before } else { self.after };
        number == Some(line.number)
    }

    fn line(&self) -> Line {
        Line {
            before: self.after.is_none(),
            number: self.after.or(self.before).unwrap_or_default(),
        }
    }
}

/// What a patch shows of one file.
fn lines<'a>(patch: &'a str, path: &str) -> Vec<PatchLine<'a>> {
    let mut found = Vec::new();
    let mut is_here = false;
    let (mut before, mut after) = (0, 0);
    // Lines of the hunk that are still to come, on both sides.
    let (mut old_left, mut new_left) = (0, 0);
    for line in patch.lines() {
        if old_left == 0 && new_left == 0 {
            if let Some(name) = line.strip_prefix("--- ") {
                is_here = is_name(name, path);
            } else if let Some(name) = line.strip_prefix("+++ ") {
                // A renamed file goes by its new name, a deleted one by its old name.
                is_here = is_name(name, path) || is_here && name == "/dev/null";
            } else if let Some(((old, old_count), (new, new_count))) = hunk(line) {
                (before, old_left) = (old, old_count);
                (after, new_left) = (new, new_count);
            }
            continue;
        }

        let (is_old, is_new) = match line.as_bytes().first() {
            Some(b'-') => (true, false),
            Some(b'+') => (false, true),
            Some(b'\\') => continue,
            _ => (true, true),
        };
        if is_here {
            found.push(PatchLine {
                before: is_old.then_some(before),
                after: is_new.then_some(after),
                text: line,
            });
        }
        if is_old {
            before += 1;
            old_left = old_left.saturating_sub(1);
        }
        if is_new {
            after += 1;
            new_left = new_left.saturating_sub(1);
        }
    }
    found
}

/// Where a line of code is in a patch.
#[derive(Debug, PartialEq)]
pub(crate) enum Found {
    Here(Line, Line),
    /// The patch does not show it. This is the nearest line that it has of the file.
    Near(Line),
}

/// Look for `code`, which should be the text of line `number`: a model copies better than it counts.
/// `more` lines after it belong to the same place. `None` when the patch has no lines of the file.
pub(crate) fn find(
    patch: &str,
    path: &str,
    number: usize,
    more: usize,
    code: &str,
) -> Option<Found> {
    let lines = lines(patch, path);
    let code = code.lines().map(str::trim).find(|line| !line.is_empty());
    // It may have copied the mark as well.
    let unmarked = code.map(|code| code.trim_start_matches(['+', '-']).trim());
    let is_code = |line: &PatchLine| {
        let text = line.text.get(1..).unwrap_or_default().trim();
        !text.is_empty() && (Some(text) == code || Some(text) == unmarked)
    };
    let distance = |line: &PatchLine| {
        let place = line.line();
        // Among equal ones, the present state of the file goes first.
        (place.number.abs_diff(number), place.before)
    };
    let nearest = |lines: &mut dyn Iterator<Item = (usize, &PatchLine)>| {
        lines
            .min_by_key(|(_, line)| distance(line))
            .map(|(at, _)| at)
    };
    let is_there = |line: &PatchLine| {
        line.is(Line {
            before: false,
            number,
        })
    };
    let first = nearest(&mut lines.iter().enumerate().filter(|(_, line)| is_code(line)))
        .or_else(|| lines.iter().position(is_there));
    let Some(first) = first else {
        let near = nearest(&mut lines.iter().enumerate())?;
        return Some(Found::Near(lines[near].line()));
    };

    let start = lines[first].line();
    let last = Line {
        number: start.number + more,
        ..start
    };
    let end = lines[first..].iter().find(|line| line.is(last));
    Some(Found::Here(start, end.map_or(start, PatchLine::line)))
}

/// Whether a header of the patch names this file.
fn is_name(header: &str, path: &str) -> bool {
    // A name with spaces has a tab after it.
    let name = header.trim_end_matches('\t');
    let name = match name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
    {
        Some(quoted) => unescaped(quoted),
        None => name.to_owned(),
    };
    let bare = name.strip_prefix("a/").or(name.strip_prefix("b/"));
    // Git can be set to write no prefixes.
    bare == Some(path) || name == path
}

/// Git writes the bytes of names outside ASCII as octal numbers.
fn unescaped(name: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = name.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'\\' {
            bytes.push(*first);
            continue;
        }
        let digits = rest
            .get(..3)
            .and_then(|digits| std::str::from_utf8(digits).ok());
        if let Some(byte) = digits.and_then(|digits| u8::from_str_radix(digits, 8).ok()) {
            bytes.push(byte);
            rest = &rest[3..];
        } else if let [escaped, tail @ ..] = rest {
            bytes.push(match escaped {
                b't' => b'\t',
                b'n' => b'\n',
                other => *other,
            });
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The first line and the number of lines on both sides of `@@ -1,2 +1,3 @@`.
fn hunk(line: &str) -> Option<((usize, usize), (usize, usize))> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |text: &str| {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some((range(old)?, range(new)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -3,4 +3,5 @@ fn main() {\n three\n-four\n-five\n+FOUR\n+--- ```\n+FIVE\n six\ndiff --git a/old b/old\ndeleted file mode 100644\n--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n\\ No newline at end of file\n";

    fn old(number: usize) -> Line {
        Line {
            before: true,
            number,
        }
    }

    fn new(number: usize) -> Line {
        Line {
            before: false,
            number,
        }
    }

    #[test]
    fn a_comment_brings_the_lines_it_is_about() {
        let quote = |path, start, end| quote(PATCH, path, start, end);
        assert_eq!(quote("src/a.rs", new(3), new(3)).unwrap(), " three\n");
        assert_eq!(
            quote("src/a.rs", old(5), new(5)).unwrap(),
            "-five\n+FOUR\n+--- ```\n"
        );
        assert_eq!(quote("src/a.rs", new(7), new(7)).unwrap(), " six\n");
        assert_eq!(quote("old", old(1), old(1)).unwrap(), "-gone\n");
        assert_eq!(quote("src/a.rs", new(99), new(99)), None);
        assert_eq!(quote("other", new(3), new(3)), None);
    }

    #[test]
    fn names_are_found_as_git_writes_them() {
        assert!(is_name("b/src/a.rs", "src/a.rs") && is_name("src/a.rs", "src/a.rs"));
        assert!(is_name("b/two words\t", "two words"));
        assert!(is_name("\"b/\\303\\251 \\\"x\\\".md\"", "\u{e9} \"x\".md"));
        assert!(!is_name("/dev/null", "src/a.rs") && !is_name("b/src/a.rs", "a.rs"));

        let patch = "--- a/old name\t\n+++ b/new name\t\n@@ -1 +1 @@\n-1\n+2\n";
        assert_eq!(
            quote(patch, "new name", old(1), new(1)).unwrap(),
            "-1\n+2\n"
        );
    }

    #[test]
    fn a_long_quote_says_how_much_is_missing() {
        let lines: String = (1..=100).map(|line| format!("+{line}\n")).collect();
        let patch = format!("--- /dev/null\n+++ b/new\n@@ -0,0 +1,100 @@\n{lines}");
        let quote = quote(&patch, "new", new(11), new(100)).unwrap();
        assert!(quote.starts_with("+11\n") && quote.ends_with("+50\n... 50 more lines\n"));
        let long = "x".repeat(LINE_CHARS + 1);
        assert_eq!(cut(&[&long], 1).len(), LINE_CHARS + 1);
    }

    #[test]
    fn code_is_found_where_the_model_miscounted() {
        let find = |number, more, code: &str| find(PATCH, "src/a.rs", number, more, code);
        let here = |start, end| Some(Found::Here(start, end));
        assert_eq!(find(90, 0, "  FOUR"), here(new(4), new(4)));
        assert_eq!(find(4, 2, "+FOUR\n+--- ```"), here(new(4), new(6)));
        // A deleted line, and an end that the patch does not show.
        assert_eq!(find(4, 0, "- four"), here(old(4), old(4)));
        assert_eq!(find(7, 50, "six"), here(new(7), new(7)));
        // Without its text, the number has to do.
        assert_eq!(find(5, 0, "no such line"), here(new(5), new(5)));
        assert_eq!(find(5, 0, ""), here(new(5), new(5)));
        assert_eq!(find(400, 0, "far()"), Some(Found::Near(new(7))));
        assert_eq!(super::find(PATCH, "other.rs", 1, 0, "six"), None);
    }

    #[test]
    fn a_comment_on_a_file_quotes_the_file() {
        let comment = Comment {
            id: "a".into(),
            path: "src/a.rs".into(),
            start: new(5),
            end: new(6),
            text: "Why this?\n\n# Not a heading".into(),
            quote: Some("let fence = \"```\";\nfive".into()),
            by: Default::default(),
            note: false,
            written_at: None,
            sent: None,
        };
        let long = Comment {
            start: new(1),
            end: new(100),
            ..comment.clone()
        };
        assert_eq!(
            listed([&comment], None),
            "\n### 1. `src/a.rs`, lines 5 to 6\n\n````\nlet fence = \"```\";\nfive\n````\n\n> Why this?\n>\n> # Not a heading\n"
        );
        assert!(listed([&long], None).contains("five\n... 98 more lines\n````"));
    }
}
