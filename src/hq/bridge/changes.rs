//! The files a task changed, as they are now.

use super::project::readable_patch;
use crate::{git, nano::supervisor::touched_by, project as runtime};
use anyhow::{Context, Result};
use ferrus::bridge::{Answer, PATCH_BYTES};
use std::path::{Path, PathBuf};

/// Compare them with how they were before the task. Other work may have changed them as well.
pub(super) async fn current(task_id: &str, root: PathBuf, data_dir: &Path) -> Result<Answer> {
    let task = runtime::list_tasks()
        .await?
        .into_iter()
        .find(|task| task.id == task_id)
        .with_context(|| format!("Task {task_id} does not exist"))?;
    let patch = root.join(runtime::artifact_run_dir(&task, data_dir).join("PATCH.diff"));
    let base = runtime::task_base(&root, task_id)
        .await?
        .with_context(|| format!("Git no longer has the files as they were before {task_id}"))?;
    let (patch, cut) = tokio::task::spawn_blocking(move || {
        let paths = touched_by(&root, &patch).context("Cannot read what the task changed")?;
        between(&root, &base, &paths)
    })
    .await??;
    Ok(Answer::Changes { patch, cut })
}

fn between(root: &Path, base: &str, paths: &[String]) -> Result<(String, bool)> {
    if paths.is_empty() {
        return Ok((String::new(), false));
    }

    let now = crate::repository_graph::source::capture_worktree_tree(root)?;
    let mut arguments = vec!["--literal-pathspecs", "-c", "core.quotepath=false", "diff"];
    arguments.extend(["--no-ext-diff", "--no-textconv", "--no-color", "-M"]);
    // The settings of the user may say otherwise.
    arguments.extend(["--no-relative", "--src-prefix=a/", "--dst-prefix=b/"]);
    arguments.extend([base, now.value(), "--"]);
    arguments.extend(paths.iter().map(String::as_str));
    let patch = git::output(root, &arguments)?;
    Ok(readable_patch(
        &String::from_utf8_lossy(&patch),
        PATCH_BYTES,
    ))
}
