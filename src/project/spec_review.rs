//! The review of a whole specification: the project before its first task, and what the review found.

use super::*;
use crate::git;

#[cfg(feature = "nano-openai")]
const REVIEWED: &str = "spec_reviewed";
pub(super) const ARCHIVED: &str = "spec_archived";

/// What a review found, as the user approved it.
#[cfg(feature = "bridge")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpecReview {
    /// The run of the session that wrote it.
    pub id: String,
    pub spec_path: String,
    pub report: String,
    /// The tree before the first task of the specification.
    pub base: Option<String>,
    /// The task that corrects what was found.
    pub task_id: Option<String>,
    pub reviewed_at: String,
    /// The specification was archived afterwards. If it is open again, this was about earlier work.
    pub archived: bool,
}

/// The patches of the tasks that changed the project for this specification since it was last
/// archived.
pub(crate) fn delivered_patches(root: &Path, tasks: &[TaskRecord]) -> Vec<(String, PathBuf)> {
    tasks
        .iter()
        .filter(|task| {
            task.status == TaskStatus::Complete.as_str()
                && registry::checkout_task_artifact_path(Path::new(&task.path))
        })
        .map(|task| {
            let run_dir = root.join(run_dir_for_task(&task.id));
            (task.id.clone(), run_dir.join("PATCH.diff"))
        })
        .filter(|(_, patch)| std::fs::metadata(patch).is_ok_and(|file| file.len() > 0))
        .collect()
}

/// Keep the project as it was before the first task of a specification changed it. `tree` is the
/// project before `task_id` did.
pub(crate) async fn keep_spec_base(
    root: &Path,
    spec_path: &str,
    task_id: &str,
    tree: &str,
) -> Result<()> {
    let tasks = list_tasks_for_spec(spec_path).await?;
    let (root, reference) = (root.to_path_buf(), base_ref(spec_path).await?);
    let (task_id, tree) = (task_id.to_owned(), tree.to_owned());
    tokio::task::spawn_blocking(move || {
        let is_first = delivered_patches(&root, &tasks)
            .iter()
            .all(|(other, _)| *other == task_id);
        // With earlier work this tree would hide it, and a review would not notice.
        if is_first {
            git::output(&root, &["update-ref", &reference.name, &tree])?;
        }
        Ok(())
    })
    .await?
}

/// The project before the first task of a specification changed it: the tree that
/// [`keep_spec_base`] kept or, for older work, the one the first task started from. `None` when Git
/// has neither.
#[cfg(feature = "nano-openai")]
pub(crate) async fn spec_base(
    root: &Path,
    spec_path: &str,
    tasks: &[TaskRecord],
) -> Result<Option<String>> {
    let database_path = current_database_path().await?;
    let (root, reference) = (root.to_path_buf(), base_ref(spec_path).await?);
    let tasks = tasks.to_vec();
    tokio::task::spawn_blocking(move || {
        for name in [&reference.name, &reference.old] {
            if let Some(tree) = tree_of(&root, name)? {
                return Ok(Some(tree));
            }
        }

        let delivered: Vec<_> = delivered_patches(&root, &tasks)
            .into_iter()
            .map(|(task_id, _)| task_id)
            .collect();
        let connection = open_runtime_database_for_read(&database_path)?;
        match first_baseline(&connection, &delivered)? {
            Some(tree) => tree_of(&root, &tree),
            None => Ok(None),
        }
    })
    .await?
}

/// The project before a completed task changed it, as far as Git still has it: the tree that the
/// worktree of its last run was made from.
#[cfg(feature = "bridge")]
pub(crate) async fn task_base(root: &Path, task_id: &str) -> Result<Option<String>> {
    let database_path = current_database_path().await?;
    let (root, task) = (root.to_path_buf(), [task_id.to_owned()]);
    tokio::task::spawn_blocking(move || {
        let connection = open_runtime_database_for_read(&database_path)?;
        match first_baseline(&connection, &task)? {
            Some(tree) => tree_of(&root, &tree),
            None => Ok(None),
        }
    })
    .await?
}

/// The same tree, if Git still has it.
#[cfg(feature = "bridge")]
pub(crate) async fn existing_tree(root: &Path, tree: String) -> Result<Option<String>> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || tree_of(&root, &tree)).await?
}

fn tree_of(root: &Path, revision: &str) -> Result<Option<String>> {
    let revision = format!("{revision}^{{tree}}");
    let arguments = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &revision,
    ];
    let (found, tree) = git::run(root, &arguments, &[])?;
    Ok(found.then(|| String::from_utf8_lossy(&tree).trim().to_owned()))
}

/// The tree that the worktree of the first completed task was made from. It has what the user had
/// then, and nothing of the other tasks, since none was complete.
#[cfg(feature = "nano-openai")]
fn first_baseline(connection: &Connection, delivered: &[String]) -> Result<Option<String>> {
    let mut completed = connection.prepare(
        "SELECT json_extract(payload_json, '$.task_id') FROM events \
         WHERE type = 'task_status_changed' \
         AND json_extract(payload_json, '$.status') = 'complete' ORDER BY id",
    )?;
    let mut rows = completed.query([])?;
    let first = loop {
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let task_id: String = row.get(0)?;
        if delivered.contains(&task_id) {
            break task_id;
        }
    };
    let baseline = connection
        .query_row(
            "SELECT json_extract(events.payload_json, '$.baseline_tree') AS tree \
             FROM events JOIN runs ON runs.id = events.run_id \
             WHERE runs.task_id = ?1 AND events.type = 'run_started' AND tree IS NOT NULL \
             ORDER BY events.id DESC LIMIT 1",
            [first],
            |row| row.get(0),
        )
        .optional()?;
    Ok(baseline)
}

pub(super) async fn forget_spec_base_best_effort(root: &Path, spec_path: &str) {
    let forgotten = async {
        let (root, reference) = (root.to_path_buf(), base_ref(spec_path).await?);
        let forget = move || {
            let kept = tree_of(&root, &reference.name)?;
            let name = kept.map_or(&reference.old, |_| &reference.name);
            // Git succeeds when there is no such reference.
            git::output(&root, &["update-ref", "-d", name])
        };
        tokio::task::spawn_blocking(forget).await?
    };
    if let Err(error) = forgotten.await {
        warn!(
            ?error,
            spec_path, "failed to forget the project before a specification"
        );
    }
}

async fn base_ref(spec_path: &str) -> Result<Reference> {
    let database_path = current_database_path().await?;
    let data_dir = database_path.parent().unwrap_or(&database_path);
    Ok(Reference::spec(data_dir, spec_path))
}

/// Why there is nothing to review for a specification, if there is not. It may still be worked on.
#[cfg(feature = "bridge")]
pub(crate) async fn spec_review_blocker(
    root: &Path,
    spec_path: &str,
    tasks: &[TaskRecord],
) -> Result<Option<String>> {
    let (workspace, linked) = (root.to_path_buf(), tasks.to_vec());
    let delivered =
        tokio::task::spawn_blocking(move || delivered_patches(&workspace, &linked)).await?;
    Ok(if delivered.is_empty() {
        Some("none of its tasks has changed the project yet".into())
    } else if spec_base(root, spec_path, tasks).await?.is_none() {
        Some("Git no longer has the project as it was before the first task".into())
    } else {
        None
    })
}

/// Where the changes and the comments of a review are kept. They outlive its conversation.
#[cfg(feature = "nano-openai")]
pub(crate) fn review_dir(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("reviews").join(id)
}

/// Record what a review found, and queue the task that corrects it. Returns the ID of the task.
/// `base` is the tree before the first task.
#[cfg(feature = "nano-openai")]
pub(crate) async fn save_spec_review(
    run_id: &str,
    spec_path: &str,
    report: &str,
    task: Option<&str>,
    base: &str,
) -> Result<Option<String>> {
    let task_id = match task {
        Some(description) => {
            let task = create_pending_task_artifact(description, Some(spec_path), None).await?;
            Some(task.id)
        }
        None => None,
    };
    let payload = serde_json::json!({
        "spec_path": spec_path,
        "report": report,
        "task_id": task_id,
        "base": base,
    });
    record_runtime_event(Some(run_id.to_owned()), REVIEWED, payload).await?;
    Ok(task_id)
}

/// The reviews of all specifications, the last one first.
#[cfg(feature = "bridge")]
pub(crate) async fn spec_reviews() -> Result<Vec<SpecReview>> {
    let database_path = current_database_path().await?;
    tokio::task::spawn_blocking(move || {
        let connection = open_runtime_database_for_read(&database_path)?;
        let mut statement = connection.prepare(
            "SELECT type, created_at, run_id, json_extract(payload_json, '$.spec_path'), \
                    json_extract(payload_json, '$.report'), \
                    json_extract(payload_json, '$.task_id'), \
                    json_extract(payload_json, '$.base') \
             FROM events WHERE type IN (?1, ?2) ORDER BY id DESC",
        )?;
        let mut rows = statement.query([REVIEWED, ARCHIVED])?;
        let (mut reviews, mut archived) = (Vec::new(), std::collections::HashSet::new());
        while let Some(row) = rows.next()? {
            let spec_path: Option<String> = row.get(3)?;
            let Some(spec_path) = spec_path else {
                continue;
            };
            if row.get::<_, String>(0)? == ARCHIVED {
                archived.insert(spec_path);
                continue;
            }

            reviews.push(SpecReview {
                id: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                reviewed_at: row.get(1)?,
                report: row.get(4)?,
                task_id: row.get(5)?,
                base: row.get(6)?,
                archived: archived.contains(&spec_path),
                spec_path,
            });
        }
        Ok(reviews)
    })
    .await?
}
