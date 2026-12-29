//! The review of a whole specification: what its tasks changed, as one diff, and what the review
//! proposes to save.

mod remarks;

use super::*;
use crate::{comments, git};
use ferrus::bridge::Comment;
use remarks::{Remark, listed};
use serde::Serialize;
use std::{collections::HashSet, path::Path};

pub(super) const CHANGES: &str = "read_spec_changes";
pub(super) const FINISH: &str = "finish_review";

/// The file list and one page of the diff fit a tool result together, which is 32 KiB at most.
const LIST_BYTES: usize = 8 * 1024;
const PAGE_BYTES: usize = 20 * 1024;
/// A longer change of one file is generated or moved, and is left out like a binary file.
const FILE_LINES: u64 = 5_000;
const LINE_BYTES: usize = 1_000;
/// Pathspecs that go to Git in one command line.
const BATCH: usize = 200;
const LOCK_FILES: [&str; 11] = [
    "Cargo.lock",
    "Gemfile.lock",
    "bun.lock",
    "composer.lock",
    "flake.lock",
    "go.sum",
    "package-lock.json",
    "pnpm-lock.yaml",
    "poetry.lock",
    "uv.lock",
    "yarn.lock",
];

pub(super) fn changes_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: CHANGES.into(),
        description: "Read everything the finished tasks of this specification changed, as one diff from the project before the first task to the project now. Without an offset the diff is taken anew: the changed files, each with the offset where its diff starts, and the first page. next_offset continues the diff, and is null at its end. Lock files, binary files, and very long changes are listed and left out of the diff.".into(),
        input_schema: json!({"type":"object","properties":{
            "offset":{"type":"integer","minimum":0,"description":"Where to go on reading"}
        },"additionalProperties":false}),
    }
}

pub(super) const FINISH_DESCRIPTION: &str = "Propose the finished review of the specification. The host shows it to the user, saves it once the user confirms, and queues fix_task with it.";
pub(super) const FINISH_SCHEMA: &str = r##"{
    "type": "object",
    "properties": {
        "report": {
            "type": "string",
            "description": "The review in Markdown"
        },
        "comments": {
            "type": "array",
            "description": "The findings, each at its line. The user sees them in the changes, and the host adds them to fix_task",
            "items": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "line": {"type": "integer", "description": "The line in the file as it is now"},
                    "end_line": {"type": "integer", "description": "The last line, when it is about several"},
                    "code": {"type": "string", "description": "The text of that line, copied exactly. The host finds the place by it"},
                    "text": {"type": "string", "description": "What is wrong, and what follows from it"},
                    "note": {"type": "boolean", "description": "true when it is for the user only and fix_task does not correct it"}
                },
                "required": ["path", "line", "code", "text"],
                "additionalProperties": false
            }
        },
        "fix_task": {
            "type": "string",
            "description": "One complete task in Markdown that corrects what must be corrected. Leave it out when nothing must be"
        }
    },
    "required": ["report"],
    "additionalProperties": false
}"##;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Review {
    pub report: String,
    #[serde(default)]
    comments: Option<Vec<Remark>>,
    #[serde(default)]
    pub fix_task: Option<String>,
    /// What the review read. The comments are on its lines.
    #[serde(skip)]
    changes: Changes,
}

/// What the session adds to the task of a review.
const TASK_COMMENTS: &str = "

## Comments of the review

This task corrects each of them. The quoted lines are from the changes of the specification, with their numbers at the time of the review. Find the place by its text.
";

impl Review {
    pub(super) fn parse(arguments: &Value) -> Result<Self> {
        let mut review: Self = serde_json::from_value(arguments.clone())?;
        ensure!(!review.report.trim().is_empty(), "The report is empty");
        remarks::check(review.remarks())?;
        // Models also say with an empty text that there is nothing to correct.
        review.fix_task = review.fix_task.filter(|task| !task.trim().is_empty());
        Ok(review)
    }

    fn remarks(&self) -> &[Remark] {
        self.comments.as_deref().unwrap_or_default()
    }

    pub(super) fn preview(&self) -> String {
        let mut text = self.report.clone();
        if !self.remarks().is_empty() {
            text.push_str("\n\nComments:");
            text.push_str(&listed(self.remarks()));
        }
        if let Some(task) = &self.fix_task {
            text.push_str(&format!("\n\nTask to queue:\n\n{task}"));
        }
        text
    }

    /// Take what the session has read. A review that says nothing about lines may have read
    /// nothing, and its changes are kept all the same.
    pub(super) async fn attach(
        &mut self,
        taken: &mut Option<Changes>,
        scope: &Scope,
    ) -> Result<()> {
        self.changes = match taken.take() {
            Some(changes) => changes,
            None => Changes::take(scope).await?,
        };
        Ok(())
    }

    pub(super) async fn save(self, scope: &Scope) -> Result<Value> {
        let spec_path = scope.spec_path.clone();
        let spec_path = spec_path.context("The review is not for a specification")?;
        let run_id = scope.binding.run_id();
        let diff = &self.changes.diff;
        let files: Vec<_> = self.changes.files.iter().map(|file| &*file.path).collect();
        let (mut placed, elsewhere) =
            remarks::place(self.comments.unwrap_or_default(), diff, &files);
        let mut report = self.report;
        if !elsewhere.is_empty() {
            report.push_str("\n\n## Outside of the changes");
            report.push_str(&listed(&elsewhere));
        }
        let to_correct = placed.iter().filter(|comment| comment.is_open());
        let mut to_do = comments::listed(to_correct, Some(diff));
        let elsewhere = listed(elsewhere.iter().filter(|remark| !remark.is_note()));
        if !elsewhere.is_empty() {
            to_do.push_str("\n### In files that the specification did not change");
            to_do.push_str(&elsewhere);
            to_do.push('\n');
        }
        let task = self.fix_task.map(|mut task| {
            if !to_do.is_empty() {
                task.truncate(task.trim_end().len());
                task.push_str(TASK_COMMENTS);
                if placed.iter().any(Comment::is_open) {
                    task.push_str(&format!("\n{}\n", comments::ANSWERS));
                }
                task.push_str(&to_do);
            }
            task
        });

        let directory = project::review_dir(scope.binding.data_dir(), run_id);
        let base = self.changes.base.clone();
        let root = scope.binding.project_root().to_path_buf();
        let patch = tokio::task::spawn_blocking(move || self.changes.patch(&root)).await??;
        comments::write(&directory, &placed).await?;
        tokio::fs::write(directory.join("PATCH.diff"), patch).await?;
        let task_id =
            project::save_spec_review(run_id, &spec_path, &report, task.as_deref(), &base).await?;
        if let Some(id) = &task_id {
            comments::mark_sent(&mut placed, id);
            // The review is saved. Without this the comments only look as if nobody had them.
            if let Err(error) = comments::write(&directory, &placed).await {
                tracing::warn!(?error, "failed to mark the comments of a review");
            }
        }
        let message = match &task_id {
            Some(id) => format!("Review saved, and task {id} queued."),
            None => "Review saved.".into(),
        };
        Ok(
            json!({"status":"definition_saved", "message":message, "reviewed":spec_path, "task_id":task_id, "review_id":run_id}),
        )
    }
}

/// The comments in the arguments of a call that proposes a review, as the user reads them.
#[cfg(feature = "bridge")]
pub(crate) fn listed_comments(arguments: &Value) -> Option<String> {
    let remarks = Vec::<Remark>::deserialize(arguments.get("comments")?).ok()?;
    (!remarks.is_empty()).then(|| listed(&remarks))
}

/// What the tasks of a specification changed in the project, all together.
#[derive(Debug, Clone, Default)]
pub(super) struct Changes {
    files: Vec<File>,
    diff: String,
    /// The trees of the project before the first task, and when the changes were read.
    base: String,
    now: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct File {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    renamed_from: Option<String>,
    added: u64,
    deleted: u64,
    /// Where its part of the diff starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    left_out: Option<&'static str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    #[serde(default)]
    offset: Option<usize>,
}

impl Page {
    pub(super) fn parse(arguments: &Value) -> Result<Self, ToolError> {
        serde_json::from_value(arguments.clone()).map_err(|_| ToolError::InvalidArguments)
    }
}

/// Answer a call of [`CHANGES`]. `taken` is the diff that offsets are for.
pub(super) async fn read_changes(
    taken: &mut Option<Changes>,
    scope: &Scope,
    arguments: &Value,
    stop: &Cancellation,
) -> ToolOutcome {
    let page = match Page::parse(arguments) {
        Ok(page) => page,
        Err(error) => return ToolOutcome::Failed(error),
    };
    if page.offset.is_none() || taken.is_none() {
        let now = tokio::select! {
            biased;
            _ = stop.cancelled() => return ToolOutcome::Failed(ToolError::Interrupted),
            now = Changes::take(scope) => now,
        };
        match now {
            Ok(now) => *taken = Some(now),
            Err(error) => {
                return ToolOutcome::Failed(ToolError::Lifecycle(json!({
                    "code":"spec_changes_unavailable",
                    "message":super::super::conversation::display_text(&format!("{error:#}"), 1024)
                })));
            }
        }
    }
    match taken.get_or_insert_default().page(&page) {
        Ok(page) => ToolOutcome::Success(page),
        Err(error) => ToolOutcome::Failed(error),
    }
}

impl Changes {
    async fn take(scope: &Scope) -> Result<Self> {
        let spec_path = scope
            .spec_path
            .as_deref()
            .context("The review is not for a specification")?;
        // During an integration the project has work that may still be taken back.
        let _lock = crate::server::tools::approve::acquire_canonical_approval_lock_at(
            &scope.binding.data_dir().join("canonical-approval.lock"),
            scope.binding.run_id(),
        )
        .await?;
        let tasks = project::list_tasks_for_spec(spec_path).await?;
        let root = scope.binding.project_root().to_path_buf();
        let base = project::spec_base(&root, spec_path, &tasks)
            .await?
            .context("Git no longer has the project as it was before the first task")?;
        tokio::task::spawn_blocking(move || {
            let mut touched = HashSet::new();
            for (task, patch) in project::delivered_patches(&root, &tasks) {
                touched.extend(
                    touched_by(&root, &patch)
                        .with_context(|| format!("Cannot read what {task} changed"))?,
                );
            }
            Self::between(&root, &base, &touched)
        })
        .await?
    }

    /// The user and other tasks may have changed more than `touched` since then.
    fn between(root: &Path, base: &str, touched: &HashSet<String>) -> Result<Self> {
        let now = crate::repository_graph::source::capture_worktree_tree(root)?;
        let now = now.value().to_owned();
        let mut files = counted(&diff(root, base, &now, &["--numstat", "-z"], &[])?)?;
        files.retain(|file| {
            touched.contains(&file.path)
                || file
                    .renamed_from
                    .as_ref()
                    .is_some_and(|from| touched.contains(from))
        });

        let shown = files.iter().filter(|file| file.left_out.is_none());
        let shown = patch(root, base, &now, shown)?;
        let text: String = shown.split_inclusive('\n').map(shortened).collect();

        let starts: std::collections::HashMap<_, _> = std::iter::once(0)
            .chain(text.match_indices("\ndiff --git ").map(|(at, _)| at + 1))
            .filter_map(|at| Some((text[at..].lines().next()?, at)))
            .collect();
        for file in &mut files {
            let from = file.renamed_from.as_ref().unwrap_or(&file.path);
            let header = format!("diff --git a/{from} b/{}", file.path);
            file.offset = starts.get(&*header).copied();
        }
        Ok(Self {
            files,
            diff: text,
            base: base.to_owned(),
            now,
        })
    }

    /// The same changes for the user, with what the model did not get at the end.
    fn patch(&self, root: &Path) -> Result<String> {
        let part = |left_out: bool| {
            let files = self.files.iter();
            let files = files.filter(|file| file.left_out.is_some() == left_out);
            patch(root, &self.base, &self.now, files)
        };
        Ok(part(false)? + &part(true)?)
    }

    fn page(&self, page: &Page) -> Result<Value, ToolError> {
        let offset = page.offset.unwrap_or(0);
        if offset > self.diff.len() {
            return Err(ToolError::Arguments {
                message: format!(
                    "The diff has {} bytes. Its offsets come from the list of files or from next_offset",
                    self.diff.len()
                ),
            });
        }

        let start = self.diff.floor_char_boundary(offset);
        let rest = &self.diff[start..];
        let (_, fits) = commands::output::fit(rest.as_bytes(), PAGE_BYTES, false);
        // A page ends with a line, unless one line fills it.
        let end = match rest[..fits].rfind('\n') {
            Some(line) if fits < rest.len() => line + 1,
            _ => fits,
        };
        let next = start + end;
        let mut value = json!({
            "offset":start,
            "text":&rest[..end],
            "next_offset":(next < self.diff.len()).then_some(next),
            "total_bytes":self.diff.len(),
        });
        if page.offset.is_none() {
            let mut listed = Vec::new();
            let mut bytes = 0;
            for file in &self.files {
                bytes += json!(file).to_string().len() + 1;
                if bytes > LIST_BYTES {
                    break;
                }
                listed.push(file);
            }
            if listed.len() < self.files.len() {
                value["files_not_listed"] = (self.files.len() - listed.len()).into();
            }
            value["files"] = json!(listed);
        }
        Ok(value)
    }
}

/// What Git says about two trees, whatever the settings of the user are: the headers lead to the
/// offsets.
fn diff(root: &Path, base: &str, now: &str, options: &[&str], paths: &[&str]) -> Result<Vec<u8>> {
    let mut arguments = vec!["--literal-pathspecs", "-c", "core.quotepath=false", "diff"];
    arguments.extend(["--no-ext-diff", "--no-textconv", "--no-color", "-M"]);
    arguments.extend(["--no-relative", "--src-prefix=a/", "--dst-prefix=b/"]);
    arguments.extend(options);
    arguments.extend([base, now, "--"]);
    arguments.extend(paths);
    git::output(root, &arguments)
}

fn patch<'a>(
    root: &Path,
    base: &str,
    now: &str,
    files: impl Iterator<Item = &'a File>,
) -> Result<String> {
    let files: Vec<_> = files.collect();
    let mut text = String::new();
    for batch in files.chunks(BATCH) {
        let paths: Vec<_> = batch
            .iter()
            .flat_map(|file| file.renamed_from.iter().chain([&file.path]))
            .map(String::as_str)
            .collect();
        let part = diff(root, base, now, &["--patch", "--full-index"], &paths)?;
        text.push_str(&String::from_utf8_lossy(&part));
    }
    Ok(text)
}

/// The paths in a patch, those that it renamed away included.
pub(crate) fn touched_by(root: &Path, patch: &Path) -> Result<Vec<String>> {
    let text = std::fs::read(patch)?;
    // Git for Windows does not open the paths that canonicalizing gives, so it does not get one.
    let (succeeded, listed) = git::run(root, &["apply", "--numstat", "-z", "-"], &text)?;
    anyhow::ensure!(succeeded, "Git cannot read {}", patch.display());
    let mut paths: Vec<_> = counted(&listed)?
        .into_iter()
        .map(|file| file.path)
        .collect();
    paths.extend(
        String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|line| line.strip_prefix("rename from "))
            .map(str::to_owned),
    );
    Ok(paths)
}

/// Reads `--numstat -z`: two counts and a path, or an empty path and then both names of a rename.
fn counted(listed: &[u8]) -> Result<Vec<File>> {
    let text = String::from_utf8_lossy(listed);
    let mut fields = text.split('\0');
    let mut files = Vec::new();
    while let Some(field) = fields.next().filter(|field| !field.is_empty()) {
        let mut parts = field.splitn(3, '\t');
        let (added, deleted, path) = (parts.next(), parts.next(), parts.next());
        let (added, deleted, path) = added
            .zip(deleted)
            .zip(path)
            .map(|((added, deleted), path)| (added, deleted, path))
            .context("Git listed a change without its counts")?;
        let (renamed_from, path) = if path.is_empty() {
            let from = fields.next().context("Git listed half of a rename")?;
            let to = fields.next().context("Git listed half of a rename")?;
            (Some(from.to_owned()), to)
        } else {
            (None, path)
        };
        // Of a binary file there are no counts.
        let counts = added.parse::<u64>().ok().zip(deleted.parse::<u64>().ok());
        let (added, deleted) = counts.unwrap_or_default();
        let name = path.rsplit('/').next().unwrap_or(path);
        files.push(File {
            path: path.to_owned(),
            renamed_from,
            added,
            deleted,
            offset: None,
            left_out: if counts.is_none() {
                Some("binary")
            } else if LOCK_FILES.contains(&name) {
                Some("lock file")
            } else if added.saturating_add(deleted) > FILE_LINES {
                Some("too long")
            } else {
                None
            },
        });
    }
    Ok(files)
}

fn shortened(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() <= LINE_BYTES {
        return line.into();
    }

    let end = line.floor_char_boundary(LINE_BYTES);
    let left = line.len() - end;
    format!("{} [{left} more bytes in this line]\n", &line[..end]).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn tree(root: &Path) -> String {
        let tree = crate::repository_graph::source::capture_worktree_tree(root).unwrap();
        tree.value().to_owned()
    }

    fn page(arguments: Value) -> Page {
        Page::parse(&arguments).unwrap()
    }

    fn numbered(count: usize) -> String {
        (0..count).map(|line| format!("line {line}\n")).collect()
    }

    #[test]
    fn one_diff_has_what_the_tasks_changed_and_nothing_else() {
        let directory = tempfile::tempdir().unwrap();
        let root = &directory.path().canonicalize().unwrap();
        git::output(root, &["init", "-q"]).unwrap();
        write(root, "src/old name.rs", &numbered(20));
        write(root, "src/lib.rs", "one\n");
        write(root, "notes.md", "mine\n");
        let base = tree(root);

        // The first task adds a file, and the second one changes it again and moves another.
        write(root, "src/lib.rs", "two\n");
        write(root, "src/new.rs", "draft\n");
        let first = tree(root);
        write(root, "src/new.rs", "final\n");
        write(root, "src/moved.rs", &numbered(20));
        std::fs::remove_file(root.join("src/old name.rs")).unwrap();
        write(root, "Cargo.lock", "[[package]]\n");
        write(root, "logo.bin", "\0\0");
        write(root, "data.json", &format!("{}\n", "x".repeat(3_000)));
        write(root, "table.csv", &numbered(6_000));
        let second = tree(root);
        write(root, "notes.md", "mine, changed meanwhile\n");

        let mut touched = HashSet::new();
        for (from, to) in [(&base, &first), (&first, &second)] {
            let patch = root.parent().unwrap().join(format!("{to}.patch"));
            let text = git::output(root, &["diff", "--binary", "-M", from, to]).unwrap();
            std::fs::write(&patch, text).unwrap();
            touched.extend(touched_by(root, &patch).unwrap());
            std::fs::remove_file(patch).unwrap();
        }
        assert!(touched.contains("src/old name.rs"));

        git::output(root, &["config", "diff.noprefix", "true"]).unwrap();
        let changes = Changes::between(root, &base, &touched).unwrap();
        let listed: Vec<_> = changes
            .files
            .iter()
            .map(|file| (&*file.path, file.left_out, file.offset.is_some()))
            .collect();
        assert_eq!(
            listed,
            [
                ("Cargo.lock", Some("lock file"), false),
                ("data.json", None, true),
                ("logo.bin", Some("binary"), false),
                ("src/lib.rs", None, true),
                ("src/moved.rs", None, true),
                ("src/new.rs", None, true),
                ("table.csv", Some("too long"), false),
            ]
        );
        assert_eq!(
            changes.files[4].renamed_from.as_deref(),
            Some("src/old name.rs")
        );
        assert!(changes.diff.contains("+final") && !changes.diff.contains("draft"));
        assert!(!changes.diff.contains("mine") && !changes.diff.contains("[[package]]"));
        assert!(changes.diff.contains("more bytes in this line]"));

        let first = changes.page(&page(json!({}))).unwrap();
        assert_eq!(first["files"].as_array().unwrap().len(), 7);
        assert_eq!(first["next_offset"], Value::Null);
        let at = changes.files[3].offset.unwrap();
        let from = changes.page(&page(json!({"offset":at}))).unwrap();
        let text = from["text"].as_str().unwrap();
        assert!(text.starts_with("diff --git a/src/lib.rs b/src/lib.rs"));
        assert!(from.get("files").is_none());
        assert!(changes.page(&page(json!({"offset":1_000_000}))).is_err());
    }

    #[test]
    fn pages_follow_each_other_and_fit_a_tool_result() {
        let file = |index: usize| File {
            path: format!("src/a/long/path/to/file_{index}.rs"),
            renamed_from: None,
            added: 1,
            deleted: 1,
            offset: Some(0),
            left_out: None,
        };
        let changes = Changes {
            files: (0..500).map(file).collect(),
            diff: "+\t\"\u{1f980}\"\n".repeat(20_000),
            ..Changes::default()
        };
        let mut offset = None;
        let mut text = String::new();
        loop {
            let page = changes.page(&page(json!({"offset":offset}))).unwrap();
            assert!(serde_json::to_vec(&page).unwrap().len() < 31 * 1024);
            assert_eq!(page["files_not_listed"].is_null(), offset.is_some());
            text.push_str(page["text"].as_str().unwrap());
            match page["next_offset"].as_u64() {
                Some(next) => offset = Some(next),
                None => break,
            }
        }
        assert_eq!(text, changes.diff);
    }

    #[test]
    fn a_review_may_have_a_task_and_must_have_a_report() {
        let review = Review::parse(&json!({"report":"# Good", "fix_task":" "})).unwrap();
        assert_eq!(review.fix_task, None);
        let review = Review::parse(&json!({"report":"# Bad", "fix_task":"# Fix"})).unwrap();
        assert!(review.preview().ends_with("Task to queue:\n\n# Fix"));
        assert!(Review::parse(&json!({"report":""})).is_err());

        let comment = json!({"path":"a.rs", "line":2, "code":"x()", "text":"Never called"});
        let review = json!({"report":"# Bad", "comments":[comment], "fix_task":null});
        let review = Review::parse(&review).unwrap();
        let preview = "# Bad\n\nComments:\n\n**`a.rs:2`**\n\nNever called";
        assert_eq!(review.preview(), preview);
        assert!(Review::parse(&json!({"report":"# Good", "comments":null})).is_ok());
        let nothing = json!({"path":"a.rs", "line":2, "code":"x()", "text":""});
        assert!(Review::parse(&json!({"report":"# Bad", "comments":[nothing]})).is_err());
    }
}
