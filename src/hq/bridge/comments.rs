//! The comments of the user on what a task changed, and the task that comes out of them.

use super::project::{TASKLESS, title};
use crate::{
    project::{self as runtime, TaskRecord},
    state::store,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Comment, Line, Sent};
use std::path::{Path, PathBuf};

const FILE: &str = "COMMENTS.json";
/// All of them go into one task, which Nano reads whole.
const COMMENTS: usize = 100;
const TEXT_BYTES: usize = 64 * 1024;
/// Lines of the patch that a comment brings with it.
const QUOTED: usize = 40;

const RULES: &str = "The user looked at what that task changed and wrote the comments below. Do what each of them asks, in the project as it is now.

- The quoted lines are from the changes of that task, with their numbers there. The files may have changed since, so find the place by its text
- Change nothing that no comment asks for, except what these changes need to build and to pass the checks
- If a comment is a question, or you decide against what it asks, answer it in the submission

## Acceptance criteria

- Every comment is dealt with, and the submission says how
- All checks of the project pass

## Comments
";

/// A task, and what the user wrote about its changes.
pub(super) struct Commented {
    pub task: TaskRecord,
    pub comments: Vec<Comment>,
    file: PathBuf,
    patch: String,
    title: String,
}

pub(super) async fn read(run_dir: &Path) -> Vec<Comment> {
    let text = tokio::fs::read(run_dir.join(FILE)).await.ok();
    let comments = text.and_then(|text| serde_json::from_slice(&text).ok());
    comments.unwrap_or_default()
}

/// Keep these in place of the ones that are there. `task_id` comes from the frontend.
pub(super) async fn save(task_id: &str, comments: &[Comment], data_dir: &Path) -> Result<()> {
    ensure!(
        comments.len() <= COMMENTS,
        "One task takes up to {COMMENTS} comments"
    );
    let bytes: usize = comments.iter().map(|comment| comment.text.len()).sum();
    ensure!(
        bytes <= TEXT_BYTES,
        "The comments are longer than {} KB together",
        TEXT_BYTES / 1024
    );
    let task = task(task_id).await?;
    write(&file(&task, data_dir), comments).await
}

async fn task(task_id: &str) -> Result<TaskRecord> {
    runtime::list_tasks()
        .await?
        .into_iter()
        .find(|task| task.id == task_id && task.id != TASKLESS)
        .with_context(|| format!("Task {task_id} does not exist"))
}

fn file(task: &TaskRecord, data_dir: &Path) -> PathBuf {
    runtime::artifact_run_dir(task, data_dir).join(FILE)
}

async fn write(file: &Path, comments: &[Comment]) -> Result<()> {
    let result = async {
        let text = serde_json::to_vec_pretty(comments)?;
        // A crash must not leave half of what the user wrote.
        let new = file.with_extension("json.new");
        tokio::fs::write(&new, text).await?;
        tokio::fs::rename(&new, file).await?;
        anyhow::Ok(())
    };
    result.await.context("Cannot save the comments")
}

impl Commented {
    /// The task with its comments, when there is something to send.
    pub(super) async fn open(task_id: &str, data_dir: &Path) -> Result<Self> {
        let task = task(task_id).await?;
        ensure!(
            task.status == runtime::TaskStatus::Complete.as_str(),
            "Task {task_id} is {}. Its comments can be sent once its changes are in your files.",
            task.status.replace('_', " ")
        );
        let run_dir = runtime::artifact_run_dir(&task, data_dir);
        let comments = read(&run_dir).await;
        ensure!(
            comments.iter().any(|comment| comment.sent.is_none()),
            "There are no comments to send"
        );
        let run_dir = run_dir.display().to_string();
        let text = store::read_task_at(&task.path).await.unwrap_or_default();
        Ok(Self {
            comments,
            file: file(&task, data_dir),
            patch: store::read_patch_for_run_dir(&run_dir)
                .await
                .unwrap_or_default(),
            title: title(&text).unwrap_or_else(|| task.id.clone()),
            task,
        })
    }

    /// The text of the task that does what the comments ask.
    pub(super) fn description(&self) -> String {
        let id = &self.task.id;
        let mut text = format!(
            "# Address the comments on {id}\n\nTask {id} was \"{}\". {RULES}",
            self.title
        );
        let unsent = self.comments.iter().filter(|item| item.sent.is_none());
        for (index, comment) in unsent.enumerate() {
            let Comment {
                path, start, end, ..
            } = comment;
            let place = if start == end {
                format!("line {}", numbered(start))
            } else {
                format!("lines {} to {}", numbered(start), numbered(end))
            };
            text.push_str(&format!("\n### {}. `{path}`, {place}\n\n", index + 1));
            if let Some(quote) = quote(&self.patch, path, *start, *end) {
                // Longer than any fence in the quoted lines.
                let ticks = quote.split(|c| c != '`').map(str::len).max();
                let fence = "`".repeat(ticks.unwrap_or_default().max(2) + 1);
                text.push_str(&format!("{fence}diff\n{quote}{fence}\n\n"));
            }
            for line in comment.text.trim().lines() {
                text.push_str(format!("> {line}").trim_end());
                text.push('\n');
            }
        }
        text
    }

    /// The comments went there. They stay, so the user sees what became of each.
    pub(super) async fn mark(mut self, sent: &Sent) -> Result<Vec<Comment>> {
        for comment in &mut self.comments {
            comment.sent.get_or_insert_with(|| sent.clone());
        }
        write(&self.file, &self.comments).await?;
        Ok(self.comments)
    }
}

fn numbered(line: &Line) -> String {
    if line.before {
        format!("{} before the change", line.number)
    } else {
        line.number.to_string()
    }
}

/// The lines of the patch from `start` to `end`, each with its mark.
fn quote(patch: &str, path: &str, start: Line, end: Line) -> Option<String> {
    let mut is_here = false;
    let (mut before, mut after) = (0, 0);
    // Lines of the hunk that are still to come, on both sides.
    let (mut old_left, mut new_left) = (0, 0);
    let (mut quoted, mut count) = (None::<String>, 0);
    for line in patch.lines() {
        if old_left == 0 && new_left == 0 {
            if quoted.is_some() && line.starts_with("diff --git ") {
                break;
            }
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
        let is = |wanted: Line| {
            if wanted.before {
                is_old && wanted.number == before
            } else {
                is_new && wanted.number == after
            }
        };
        if is_here {
            if quoted.is_none() && is(start) {
                quoted = Some(String::new());
            }
            if let Some(text) = &mut quoted {
                count += 1;
                if count <= QUOTED {
                    text.push_str(line);
                    text.push('\n');
                }
                if is(end) {
                    if count > QUOTED {
                        text.push_str(&format!("... {} more lines\n", count - QUOTED));
                    }
                    return quoted;
                }
            }
        }
        if is_old {
            before += 1;
            old_left -= 1;
        }
        if is_new {
            after += 1;
            new_left -= 1;
        }
    }
    quoted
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
    }

    #[test]
    fn a_task_has_only_what_was_not_sent_yet() {
        let comment = |id: &str, text: &str, sent| Comment {
            id: id.into(),
            path: "src/a.rs".into(),
            start: new(5),
            end: new(5),
            text: text.into(),
            sent,
        };
        let sent = Sent::Task { id: "t-009".into() };
        let commented = Commented {
            task: TaskRecord {
                id: "t-002".into(),
                path: ".ferrus/tasks/t-002.md".into(),
                spec_path: None,
                milestone_id: None,
                status: "complete".into(),
                paused_status: None,
                claimed_by: None,
                lease_until: None,
                last_heartbeat: None,
                check_retries: 0,
                review_cycles: 0,
                failure_reason: None,
            },
            comments: vec![
                comment("a", "Done already", Some(sent)),
                comment("b", "Why this?\n\n# Not a heading", None),
            ],
            file: PathBuf::new(),
            patch: PATCH.into(),
            title: "Keep the todos".into(),
        };
        let text = commented.description();
        assert!(text.starts_with(
            "# Address the comments on t-002\n\nTask t-002 was \"Keep the todos\". The user"
        ));
        assert!(!text.contains("Done already"));
        assert!(
            text.ends_with(
                "\n### 1. `src/a.rs`, line 5\n\n````diff\n+--- ```\n````\n\n> Why this?\n>\n> # Not a heading\n"
            ),
            "{text}"
        );
    }
}
