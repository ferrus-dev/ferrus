//! What the Executor answered to the comments of a task, for the user to read beside them.

use super::{comments, project::TASKLESS};
use crate::{
    nano::supervisor::touched_by,
    project::{self as runtime, TaskStatus},
    state::store,
};
use anyhow::Result;
use ferrus::bridge::{Comment, CommentReply, Sent, Subject};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    path::{Path, PathBuf},
};

/// Of one answer. All of them go into one line of the protocol.
const ANSWER_BYTES: usize = 16 * 1024;

/// The answers of the tasks that are complete.
pub(super) async fn read(
    on: &Subject,
    root: PathBuf,
    data_dir: &Path,
) -> Result<Vec<CommentReply>> {
    let mut asked: BTreeMap<String, Vec<(String, Option<usize>)>> = BTreeMap::new();
    for comment in comments::read(on, data_dir).await? {
        if let Comment {
            id,
            sent: Some(Sent::Task { id: task, number }),
            ..
        } = comment
        {
            asked.entry(task).or_default().push((id, number));
        }
    }
    if asked.is_empty() {
        return Ok(Vec::new());
    }

    let mut replies = Vec::new();
    let times = runtime::submission_times().await?;
    let is_complete = |status: &str| status == TaskStatus::Complete.as_str();
    for task in runtime::list_tasks().await? {
        let asked = asked.remove(&task.id).filter(|_| task.id != TASKLESS);
        let Some(asked) = asked.filter(|_| is_complete(&task.status)) else {
            continue;
        };
        let directory = runtime::artifact_run_dir(&task, data_dir);
        let run_dir = directory.display().to_string();
        let submission = store::read_submission_for_run_dir(&run_dir).await;
        let submission = submission.unwrap_or_default();
        let (at, patch) = (root.clone(), root.join(&directory).join("PATCH.diff"));
        let changed = tokio::task::spawn_blocking(move || changed(&at, &patch)).await?;
        replies.extend(
            matched(&submission, &asked).map(|(comment, text, is_shared)| CommentReply {
                comment,
                text,
                is_shared,
                written_at: times.get(&task.id).cloned(),
                changed: changed.clone(),
            }),
        );
    }
    Ok(replies)
}

/// The files of the patch. `None` when that is not known.
fn changed(root: &Path, patch: &Path) -> Option<Vec<String>> {
    // Git takes an empty patch for a broken one.
    match std::fs::metadata(patch).ok()?.len() {
        0 => Some(Vec::new()),
        _ => touched_by(root, patch).ok(),
    }
}

/// Which part of the submission is for which comment, by the numbers these had in the task. Without
/// parts all of it is for each of them, which the flag says when there are several.
fn matched<'a>(
    submission: &str,
    asked: &'a [(String, Option<usize>)],
) -> impl Iterator<Item = (String, Option<String>, bool)> + use<'a> {
    let mut answers = answers(submission);
    let has_parts = !answers.is_empty();
    let all = cut(submission.trim());
    asked.iter().enumerate().map(move |(at, (id, number))| {
        if !has_parts {
            let text = (!all.is_empty()).then(|| all.clone());
            return (id.clone(), text, asked.len() > 1);
        }
        // Comments did not keep their numbers at first.
        let text = answers.remove(&number.unwrap_or(at + 1));
        (id.clone(), text, false)
    })
}

/// The parts of a submission, each under a line that begins with the number of its comment.
fn answers(submission: &str) -> BTreeMap<usize, String> {
    let mut answers: BTreeMap<usize, String> = BTreeMap::new();
    // The comment that the lines are for, and the level of its heading.
    let mut open: Option<(usize, usize)> = None;
    let mut fence = None;
    for line in submission.lines() {
        let marks = line.trim_start().split(|c| c != '`').next();
        let marks = marks.filter(|marks| marks.len() > 2);
        let is_code = fence.is_some() || marks.is_some();
        fence = match (fence, marks) {
            (Some(length), Some(marks)) if marks.len() >= length => None,
            (None, Some(marks)) => Some(marks.len()),
            (fence, _) => fence,
        };
        if !is_code {
            let level = line.len() - line.trim_start_matches('#').len();
            if let Some((number, rest)) = numbered(line, level > 0) {
                // The first one is the answer. A later mention is a part of what is around it.
                if let Entry::Vacant(answer) = answers.entry(number) {
                    answer.insert(rest.to_owned());
                    open = Some((number, if level == 0 { usize::MAX } else { level }));
                    continue;
                }
            } else if level > 0 && open.is_some_and(|(_, answer)| level <= answer) {
                // Something else follows, such as how to verify the work.
                open = None;
            }
        }
        if let Some(answer) = open.and_then(|(number, _)| answers.get_mut(&number)) {
            answer.push('\n');
            answer.push_str(line);
        }
    }
    for answer in answers.values_mut() {
        *answer = cut(answer.trim());
    }
    answers.retain(|_, answer| !answer.is_empty());
    answers
}

/// Reads `### 1`, and `Comment 1:`, which models also write. Returns what the line says besides.
fn numbered(line: &str, is_heading: bool) -> Option<(usize, &str)> {
    let line = line.trim_start_matches(['#', '*', '-', ' ']);
    let word = line.get(..7).filter(|word| {
        // A list of steps has numbers too.
        word.eq_ignore_ascii_case("comment")
    });
    if word.is_none() && !is_heading {
        return None;
    }

    let line = line.get(word.map_or(0, str::len)..)?;
    let line = line.trim_start_matches([' ', '#']);
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, rest) = line.split_at(digits);
    let number = number.parse().ok()?;
    if rest.starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }

    let marks = ['.', ':', ')', '*', '-', ' ', '\u{2013}', '\u{2014}'];
    let mut rest = rest.trim_start_matches(marks);
    // The place of the comment, which the user sees.
    if rest.starts_with('(')
        && let Some((_, after)) = rest.split_once(')')
    {
        rest = after.trim_start_matches(marks);
    } else if is_heading && rest.starts_with('`') {
        rest = "";
    }
    Some((number, rest))
}

fn cut(text: &str) -> String {
    if text.len() <= ANSWER_BYTES {
        return text.to_owned();
    }

    let end = text.floor_char_boundary(ANSWER_BYTES);
    format!("{}...", &text[..end])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn found(submission: &str) -> Vec<(usize, String)> {
        answers(submission).into_iter().collect()
    }

    #[test]
    fn each_comment_gets_its_part_of_the_submission() {
        let asked = "Did both.\n\n### 1\n\nDone:\n\n1. one\n2. two\n\n### 2. `src/a.rs`, line 5\nNo, since\n```\n### 1\n```\n#### Why\nIt is slow.\n\n## Verification\n\nRun it.\n";
        assert_eq!(
            found(asked),
            [
                (1, "Done:\n\n1. one\n2. two".into()),
                (
                    2,
                    "No, since\n```\n### 1\n```\n#### Why\nIt is slow.".into()
                )
            ]
        );
        // As models write it by themselves.
        let own = "Comment 1 (src/main.rs, lines 13-18): It asks for\nmore.\n**Comment 2:** Done, see comment 1.\n- Comment #10 - Why not\n# Checks\nAll pass.";
        assert_eq!(
            found(own),
            [
                (1, "It asks for\nmore.".into()),
                (2, "Done, see comment 1.".into()),
                (10, "Why not".into())
            ]
        );
        for none in [
            "",
            "Made it.",
            "1. One\n2. Two",
            "# 3rd try\nText",
            "Comments 1",
        ] {
            assert_eq!(found(none), [], "{none}");
        }
    }

    #[test]
    fn a_submission_without_parts_is_for_all_comments() {
        let asked = |numbers: &[Option<usize>]| {
            let ids = numbers.iter().zip(["a", "b", "c"]);
            let asked = ids.map(|(number, id)| (id.to_owned(), *number));
            asked.collect::<Vec<_>>()
        };
        let read = |submission: &str, numbers: &[Option<usize>]| {
            let asked = asked(numbers);
            let matched = matched(submission, &asked);
            let matched = matched.map(|(_, text, is_shared)| (text, is_shared));
            matched.collect::<Vec<_>>()
        };
        let text = |text: &str| Some(text.to_owned());
        assert_eq!(read(" Made it.\n", &[Some(1)]), [(text("Made it."), false)]);
        let both = (text("Made it."), true);
        assert_eq!(read("Made it.", &[Some(1), Some(2)]), [both.clone(), both]);
        assert_eq!(read("", &[Some(1)]), [(None, false)]);
        // The first of three was deleted, and there is no answer to the last one.
        let two = "### 1\nOne\n### 2\nTwo";
        assert_eq!(
            read(two, &[Some(2), Some(3)]),
            [(text("Two"), false), (None, false)]
        );
        // The only answer is for one of them.
        assert_eq!(
            read("### 1\nOne", &[Some(1), Some(2)]),
            [(text("One"), false), (None, false)]
        );
        assert_eq!(
            read(two, &[None, None]),
            [(text("One"), false), (text("Two"), false)]
        );
    }

    #[test]
    fn a_long_answer_ends_early() {
        let long = "\u{e9}".repeat(ANSWER_BYTES);
        let cut = cut(&long);
        assert!(cut.len() <= ANSWER_BYTES + 3 && cut.ends_with("\u{e9}..."));
    }
}
