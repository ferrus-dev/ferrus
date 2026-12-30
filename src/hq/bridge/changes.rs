//! The files that a task or a specification changed, as they are now, and the files of the project.

use super::{project::readable_patch, specs};
use crate::{git, nano::supervisor::touched_by, project as runtime};
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{Answer, PATCH_BYTES, Subject};
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};

/// Together with their names they fit an event.
const FILES: usize = 50_000;

/// How a patch is written, whatever the settings of the user say.
pub(super) const PATCH_OPTIONS: [&str; 7] = [
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "-M",
    "--no-relative",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Compare them with how they were before the work. Other work may have changed them as well.
pub(super) async fn current(of: &Subject, root: PathBuf, data_dir: &Path) -> Result<Answer> {
    let (directory, base) = match of {
        Subject::Task { id } => {
            let tasks = runtime::list_tasks().await?;
            let task = tasks.into_iter().find(|task| task.id == *id);
            let task = task.with_context(|| format!("Task {id} does not exist"))?;
            let base = runtime::task_base(&root, id).await?;
            (runtime::artifact_run_dir(&task, data_dir), base)
        }
        Subject::Review { id } => {
            let review = specs::find_review(id).await?;
            let directory = runtime::review_dir(data_dir, &review.id);
            let base = match review.base {
                Some(base) => runtime::existing_tree(&root, base).await?,
                None => None,
            };
            (directory, base)
        }
        Subject::Files => bail!("The files of the project are not a change"),
    };
    let base = base.context("Git no longer has the files as they were before this work")?;
    let patch = root.join(directory.join("PATCH.diff"));
    let (patch, cut) = tokio::task::spawn_blocking(move || {
        // Git takes an empty patch for a broken one.
        let is_empty = std::fs::metadata(&patch).is_ok_and(|file| file.len() == 0);
        let paths = match is_empty {
            true => Vec::new(),
            false => touched_by(&root, &patch).context("Cannot read what was changed")?,
        };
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
    arguments.extend(PATCH_OPTIONS);
    arguments.extend([base, now.value(), "--"]);
    arguments.extend(paths.iter().map(String::as_str));
    let patch = git::output(root, &arguments)?;
    Ok(readable_patch(
        &String::from_utf8_lossy(&patch),
        PATCH_BYTES,
    ))
}

/// The files that Git has or would add, without those that are gone.
pub(super) fn files(root: &Path) -> Result<Answer> {
    let list = |options: &[&str]| {
        let mut arguments = vec!["ls-files", "-z"];
        arguments.extend(options);
        let listed = git::output(root, &arguments)?;
        let listed = String::from_utf8_lossy(&listed).into_owned();
        anyhow::Ok(listed)
    };
    ensure!(
        git::run(root, &["rev-parse", "--git-dir"], &[])?.0,
        "The files can be listed once the project has a Git repository"
    );
    let present = list(&["--cached", "--others", "--exclude-standard"])?;
    let gone = list(&["--deleted"])?;
    let gone: HashSet<_> = gone.split_terminator('\0').collect();
    // A repository inside of this one ends with a slash. A file in a conflict is there three times.
    let files: BTreeSet<_> = present
        .split_terminator('\0')
        .filter(|path| !gone.contains(path) && !path.ends_with('/'))
        .collect();
    Ok(Answer::Files {
        cut: files.len() > FILES,
        files: files.into_iter().take(FILES).map(str::to_owned).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_are_those_that_git_does_not_ignore() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(files(root).is_err());
        let git = |arguments: &[&str]| git::output(root, arguments).unwrap();
        git(&["init", "--quiet"]);
        std::fs::create_dir(root.join("src")).unwrap();
        for name in ["src/a.rs", "gone.rs", "new \u{e9}.md", "built.o"] {
            std::fs::write(root.join(name), "text").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "*.o\n").unwrap();
        git(&["add", "src/a.rs", "gone.rs"]);
        std::fs::remove_file(root.join("gone.rs")).unwrap();

        let Answer::Files { files, cut } = files(root).unwrap() else {
            panic!("no files");
        };
        assert_eq!(files, [".gitignore", "new \u{e9}.md", "src/a.rs"]);
        assert!(!cut);
    }
}
