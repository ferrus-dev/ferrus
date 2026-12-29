//! Bring the present files of the project into the worktree of a task whose work did not fit them.
//!
//! The worktree has the project as it was when the task began. A conflict cannot be corrected there: the
//! merge of an approval compares with that old state, so both sides still differ in the same places, even
//! when the Executor writes the right result. After a renewal the present files are the baseline.

use super::*;

/// What a worktree has after a renewal.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Renewal {
    /// The tree of the project that the work was merged with.
    pub(crate) baseline: String,
    /// The files in which Git left the marks of a conflict, or one of the two versions.
    pub(crate) conflicts: Vec<String>,
}

/// Merge the present files into the worktree. The caller keeps the new baseline afterwards: until then a
/// submission would only have some changes of the project twice, which merge again.
pub(crate) async fn renew_worktree(
    context: &RuntimeTaskContext,
    project_root: &Path,
    worktree: &Path,
) -> Result<Renewal> {
    let present = {
        // Another integration may still take its changes back.
        let _approval_lock = acquire_canonical_approval_lock(context).await?;
        let present = capture_canonical_worktree_tree(project_root).await?;
        tree_without_build_output(project_root, &present).await?
    };
    let baseline = task_baseline_tree(project_root, &context.task_id, true).await?;
    // Not the submission, since these files are what will be written over.
    let work = capture_canonical_worktree_tree(worktree).await?;
    let (merged, conflicts) = merge_with_marks(project_root, &baseline, &present, &work).await?;
    validate_tree_materialization(worktree, &work, &merged).await?;
    if let Err(error) = materialize_tree(worktree, &work, &merged).await {
        let partial = capture_canonical_worktree_tree(worktree).await?;
        if let Err(rollback) = materialize_tree(worktree, &partial, &work).await {
            return Err(rollback_failed(error, rollback));
        }

        return Err(error);
    }

    Ok(Renewal {
        baseline: present,
        conflicts,
    })
}

/// A new worktree does not get build output either.
async fn tree_without_build_output(project_root: &Path, tree: &str) -> Result<String> {
    let root = project_root.to_path_buf();
    let output = tokio::task::spawn_blocking(move || crate::build_output::find(&root)).await??;
    if output.is_empty() {
        return Ok(tree.to_owned());
    }

    let index = TemporaryIntegrationIndex::new();
    read_tree(project_root, index.path(), tree, false).await?;
    let removed = approval_git_command()
        .arg("-C")
        .arg(project_root)
        .env("GIT_INDEX_FILE", index.path())
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(["rm", "-r", "-q", "-f", "--cached", "--ignore-unmatch", "--"])
        .args(output)
        .output()
        .await?;
    git_success(&removed, "leave build output out of a worktree")?;
    let written = approval_git_command()
        .arg("-C")
        .arg(project_root)
        .env("GIT_INDEX_FILE", index.path())
        .arg("write-tree")
        .output()
        .await?;
    git_stdout(written, "write the present files of the project")
}

/// The merged tree, and the files with conflicts, which have the marks of Git in them.
async fn merge_with_marks(
    project_root: &Path,
    baseline: &str,
    ours: &str,
    theirs: &str,
) -> Result<(String, Vec<String>)> {
    let options = ["--name-only", "--no-messages", "-z"];
    let output = run_merge(project_root, baseline, ours, theirs, &options).await?;
    // Git reserves this code for conflicts.
    if output.status.code() != Some(1) {
        git_success(&output, "merge the project into a worktree")?;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text
        .split('\0')
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let tree = parts.next().context("Git returned no merged tree")?;
    verify_tree(project_root, tree).await?;
    Ok((tree.to_owned(), parts.map(str::to_owned).collect()))
}

/// The files in which a patch adds marks that [`renew_worktree`] left. They name a commit there, which a
/// person who writes about conflicts does not do.
pub(crate) fn files_with_marks(patch: &str) -> Vec<&str> {
    let is_commit =
        |name: &str| name.len() >= 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    let is_mark = |line: &str| {
        ["+<<<<<<< ", "+>>>>>>> "].iter().any(|mark| {
            line.strip_prefix(mark)
                .is_some_and(|name| is_commit(name.trim_end()))
        })
    };
    let mut file = "";
    let mut found = Vec::new();
    for line in patch.lines() {
        if let Some(path) = line.strip_prefix("+++ ") {
            file = path.trim_matches('"').trim_start_matches("b/");
        } else if is_mark(line) && !found.contains(&file) {
            found.push(file);
        }
    }

    found
}

#[cfg(test)]
mod tests;
