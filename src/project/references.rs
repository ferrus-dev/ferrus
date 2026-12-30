//! The names of the references that Ferrus keeps in a Git repository.
//!
//! All worktrees of a repository share them, and each can be a project of its own, with tasks and
//! specifications of the same names. So a name has the project in it.

use sha2::{Digest, Sha256};
use std::path::Path;

/// A reference by its present name, and by the one it had before a name had its project in it.
/// Tasks from that time may still go on. The old name can belong to another project, so it counts
/// only where the present one does not exist.
pub(crate) struct Reference {
    pub(crate) name: String,
    pub(crate) old: String,
}

impl Reference {
    /// `own` is unique in the project that has this data directory.
    fn new(data_dir: &Path, own: &str) -> Self {
        // The directory has the name of the project ID, which has only letters, digits, `-`, and `_`.
        let project = data_dir.file_name().unwrap_or_default().to_string_lossy();
        Self {
            name: format!("refs/ferrus/projects/{project}/{own}"),
            old: format!("refs/ferrus/{own}"),
        }
    }

    /// The tree that the worktree of a task was made from.
    pub(crate) fn baseline(data_dir: &Path, task_id: &str) -> Self {
        Self::new(data_dir, &format!("baselines/{task_id}"))
    }

    /// The project before the first task of a specification.
    pub(super) fn spec(data_dir: &Path, spec_path: &str) -> Self {
        let digest = Sha256::digest(spec_path.replace('\\', "/").as_bytes());
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Self::new(data_dir, &format!("specs/{digest}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_of_one_repository_do_not_share_a_name() {
        let (first, second) = (Path::new("/projects/shop-1"), Path::new("/projects/shop-2"));
        let task = Reference::baseline(first, "t-001");
        assert_eq!(task.name, "refs/ferrus/projects/shop-1/baselines/t-001");
        assert_eq!(task.old, "refs/ferrus/baselines/t-001");
        assert_ne!(task.name, Reference::baseline(second, "t-001").name);

        let path = "docs/specs/one.md";
        let spec = Reference::spec(first, path);
        assert!(spec.name.starts_with("refs/ferrus/projects/shop-1/specs/"));
        assert_eq!(
            spec.name,
            Reference::spec(first, "docs\\specs\\one.md").name
        );
        assert_ne!(spec.name, Reference::spec(second, path).name);
    }
}
