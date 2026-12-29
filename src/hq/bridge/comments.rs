//! The comments on a task, on a review, and on the files of the project, and the task that comes out
//! of them.

use super::{
    Bridge,
    project::{TASKLESS, title},
    specs,
};
use crate::{
    agents::DefinitionMode,
    comments,
    hq::agent_manager::{self, NativeDefinition},
    nano::workspace::user,
    project::{self as runtime, TaskRecord},
    state::store,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Answer, Comment, Sent, Subject};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

/// All of them go into one task, which Nano reads whole.
const COMMENTS: usize = 100;
const TEXT_BYTES: usize = 64 * 1024;

const RULES: &str = "- The files may have changed since the comments were written, so find each place by its quoted text
- Change nothing that no comment asks for, except what these changes need to build and to pass the checks
- If a comment is a question, or you decide against what it asks, change nothing for it and answer it
";

const CRITERIA: &str = "
## Acceptance criteria

- Every comment is dealt with, and the submission says how
- All checks of the project pass

## Comments
";

const DISCUSS: &str = "The comments decide what is wanted. Read the code that they are about first.
- When a comment asks a question, or for an explanation or an opinion, answer it in the chat. Name the files and lines you rely on. No task comes out of it
- When the comments ask for changes, define exactly one task that makes all of them. Keep what the user means, name the files, and ask first if a comment is unclear
- When nothing is to be changed, define no task: answer, and wait for the user
The task below is what the Executor would get without you.";

/// What the comments are on, with everything a task about them needs.
struct Commented {
    comments: Vec<Comment>,
    directory: PathBuf,
    /// `None` when they are on files, whose lines the comments have themselves.
    patch: Option<String>,
    /// The specification they belong to.
    spec_path: Option<String>,
    /// The title and the first paragraph of the task.
    beginning: String,
}

/// Where the comments are kept. The subject comes from the frontend.
async fn directory(on: &Subject, data_dir: &Path) -> Result<PathBuf> {
    Ok(match on {
        Subject::Task { id } => runtime::artifact_run_dir(&task(id).await?, data_dir),
        Subject::Review { id } => {
            let review = specs::find_review(id).await?;
            let directory = runtime::review_dir(data_dir, &review.id);
            // A review from before comments has nothing to put them on.
            ensure!(
                directory.is_dir(),
                "The changes of this review were not kept"
            );
            directory
        }
        Subject::Files => data_dir.join("files"),
    })
}

async fn task(id: &str) -> Result<TaskRecord> {
    runtime::list_tasks()
        .await?
        .into_iter()
        .find(|task| task.id == id && task.id != TASKLESS)
        .with_context(|| format!("Task {id} does not exist"))
}

pub(super) async fn read(on: &Subject, data_dir: &Path) -> Result<Vec<Comment>> {
    Ok(comments::read(&directory(on, data_dir).await?).await)
}

/// Keep these in place of the ones that are there.
pub(super) async fn save(on: &Subject, comments: &[Comment], data_dir: &Path) -> Result<()> {
    ensure!(
        comments.len() <= COMMENTS,
        "One place keeps up to {COMMENTS} comments. Delete those that are done."
    );
    let sizes = comments
        .iter()
        .map(|comment| comment.text.len() + comment.quote.as_ref().map_or(0, String::len));
    ensure!(
        sizes.sum::<usize>() <= TEXT_BYTES,
        "The comments are longer than {} KB together",
        TEXT_BYTES / 1024
    );
    comments::write(&directory(on, data_dir).await?, comments).await
}

impl Commented {
    /// The comments with their subject, when there is something to send.
    async fn open(on: &Subject, root: &Path, data_dir: &Path) -> Result<Self> {
        let directory = directory(on, data_dir).await?;
        let mut comments = comments::read(&directory).await;
        ensure!(
            comments.iter().any(Comment::is_open),
            "There are no comments to send"
        );
        let run_dir = directory.display().to_string();
        let patch = async {
            store::read_patch_for_run_dir(&run_dir)
                .await
                .unwrap_or_default()
        };
        let (patch, spec_path, beginning) = match on {
            Subject::Task { id } => {
                let task = task(id).await?;
                ensure!(
                    task.status == runtime::TaskStatus::Complete.as_str(),
                    "Task {id} is {}. Its comments can be sent once its changes are in your files.",
                    task.status.replace('_', " ")
                );
                let text = store::read_task_at(&task.path).await.unwrap_or_default();
                let title = title(&text).unwrap_or_else(|| id.clone());
                (Some(patch.await), task.spec_path, about_task(id, &title))
            }
            Subject::Review { id } => {
                let path = specs::find_review(id).await?.spec_path;
                let beginning = about_review(&path);
                (Some(patch.await), Some(path), beginning)
            }
            Subject::Files => {
                for comment in comments.iter_mut().filter(|item| item.is_open()) {
                    // The place may have moved since the comment was written.
                    if let Ok((text, _)) = user::read(root, &comment.path) {
                        comment.follow(&text);
                    }
                }
                (None, None, about_files(&comments))
            }
        };
        let spec_path = specs::open_path(spec_path.as_deref()).await;
        Ok(Self {
            comments,
            directory,
            patch,
            spec_path,
            beginning,
        })
    }

    /// The text of the task that does what the comments ask.
    fn description(&self) -> String {
        let unsent = self.comments.iter().filter(|item| item.is_open());
        let listed = comments::listed(unsent, self.patch.as_deref());
        let answers = comments::ANSWERS;
        format!("{}\n\n{RULES}{answers}\n{CRITERIA}{listed}", self.beginning)
    }

    /// The comments went there. They stay, so the user sees what became of each.
    async fn mark(mut self, sent: impl FnOnce(&mut [Comment])) -> Result<Vec<Comment>> {
        sent(&mut self.comments);
        comments::write(&self.directory, &self.comments).await?;
        Ok(self.comments)
    }
}

fn about_task(id: &str, title: &str) -> String {
    format!(
        "# Address the comments on {id}\n\nTask {id} was \"{title}\". The user looked at what it changed and wrote the comments below. Do what each of them asks, in the project as it is now. The quoted lines are from the changes of that task, with their numbers there."
    )
}

fn about_review(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    format!(
        "# Address the comments on the review of {name}\n\nThe comments below are on everything that the tasks of {path} had changed when it was reviewed. Do what each of them asks, in the project as it is now. The quoted lines are from those changes, with their numbers at the time."
    )
}

fn about_files(comments: &[Comment]) -> String {
    let unsent = comments.iter().filter(|item| item.is_open());
    let paths: BTreeSet<_> = unsent.map(|comment| &*comment.path).collect();
    let place = match paths.first() {
        Some(path) if paths.len() == 1 => (*path).to_owned(),
        _ => format!("{} files", paths.len()),
    };
    format!(
        "# Address the comments on {place}\n\nThe user read these files and wrote the comments below. Do what each of them asks."
    )
}

impl Bridge {
    /// Have the Executor do what the comments ask.
    pub(super) async fn send_comments(&mut self, on: &Subject) -> Result<Answer> {
        let commented = Commented::open(on, &self.root, &self.data_dir).await?;
        self.set_queue(true).await?;
        let task = runtime::create_pending_task_artifact(
            &commented.description(),
            commented.spec_path.as_deref(),
            None,
        )
        .await?;
        let comments = commented
            .mark(|comments| comments::mark_sent(comments, &task.id))
            .await?;
        Ok(Answer::Comments { comments })
    }

    /// Have the Supervisor answer them, or write that task for the user to approve.
    pub(super) async fn discuss_comments(&mut self, on: &Subject) -> Result<Answer> {
        let commented = Commented::open(on, &self.root, &self.data_dir).await?;
        let spec = commented.spec_path.clone();
        let origin = spec.iter().map(|path| format!("Spec path: {path}\n\n"));
        let prompt = format!(
            "{}\n{DISCUSS}\n\n{}{}",
            agent_manager::supervisor_task_prompt(),
            origin.collect::<String>(),
            commented.description()
        );
        let answer = self
            .define(&NativeDefinition {
                mode: DefinitionMode::Task,
                prompt,
                spec,
                milestones: Vec::new(),
            })
            .await?;
        if let Answer::Conversation { run_id } = &answer {
            let sent = Sent::Conversation {
                run_id: run_id.clone(),
            };
            let mark = |comments: &mut [Comment]| {
                for comment in comments.iter_mut().filter(|item| item.is_open()) {
                    comment.sent = Some(sent.clone());
                }
            };
            commented.mark(mark).await?;
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::Line;

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -4,1 +4,2 @@\n four\n+--- ```\n";

    fn comment(id: &str, path: &str, text: &str, sent: Option<Sent>) -> Comment {
        let line = Line {
            before: false,
            number: 5,
        };
        Comment {
            id: id.into(),
            path: path.into(),
            start: line,
            end: line,
            text: text.into(),
            quote: None,
            by: Default::default(),
            note: false,
            written_at: None,
            sent,
        }
    }

    #[test]
    fn a_task_has_only_what_was_not_sent_yet() {
        let sent = Sent::Task {
            id: "t-009".into(),
            number: Some(1),
        };
        let commented = Commented {
            comments: vec![
                comment("a", "src/a.rs", "Done already", Some(sent)),
                comment("b", "src/a.rs", "Why this?\n\n# Not a heading", None),
            ],
            directory: PathBuf::new(),
            patch: Some(PATCH.into()),
            spec_path: None,
            beginning: about_task("t-002", "Keep the todos"),
        };
        let text = commented.description();
        assert!(text.starts_with(
            "# Address the comments on t-002\n\nTask t-002 was \"Keep the todos\". The user"
        ));
        assert!(!text.contains("Done already") && text.contains("such as `### 1`"));
        assert!(
            text.ends_with(
                "\n### 1. `src/a.rs`, line 5\n\n````diff\n+--- ```\n````\n\n> Why this?\n>\n> # Not a heading\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_task_for_files_names_them() {
        let one = comment("a", "src/a.rs", "Why?", None);
        let other = comment("b", "src/b.rs", "Why?", None);
        let sent = Sent::Conversation { run_id: "1".into() };
        let sent = comment("c", "src/c.rs", "Why?", Some(sent));
        let title = |comments: &[Comment]| title(&about_files(comments)).unwrap();
        assert_eq!(
            title(&[one.clone(), sent]),
            "Address the comments on src/a.rs"
        );
        assert_eq!(title(&[one, other]), "Address the comments on 2 files");
    }
}
