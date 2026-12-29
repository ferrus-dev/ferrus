//! Merges into a worktree, in repositories of their own.

use super::*;
use std::fs;

fn repository() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    crate::git::output(&root, &["init", "-q"]).unwrap();
    // Otherwise Git for Windows may write other line ends than the tests did.
    crate::git::output(&root, &["config", "core.autocrlf", "false"]).unwrap();
    (dir, root)
}

async fn tree(root: &Path, files: &[(&str, &str)]) -> String {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::remove_file(path).unwrap();
        }
    }
    for (name, text) in files {
        fs::write(root.join(name), text).unwrap();
    }
    capture_canonical_worktree_tree(root).await.unwrap()
}

#[tokio::test]
async fn a_merge_keeps_both_sides_and_names_the_files_with_conflicts() {
    let (_dir, root) = repository();
    let base = tree(
        &root,
        &[("a", "1\n2\n3\n"), ("b", "old\n"), ("gone", "x\n")],
    )
    .await;
    let ours = tree(
        &root,
        &[("a", "1\nours\n2\n3\n"), ("b", "ours\n"), ("new", "")],
    )
    .await;
    let work = [("a", "1\n2\n3\nwork\n"), ("b", "work\n"), ("gone", "y\n")];
    let theirs = tree(&root, &work).await;
    let (merged, conflicts) = merge_with_marks(&root, &base, &ours, &theirs)
        .await
        .unwrap();
    assert_eq!(conflicts, ["b", "gone"]);

    materialize_tree(&root, &theirs, &merged).await.unwrap();
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(read("a"), "1\nours\n2\n3\nwork\n");
    assert_eq!(read("gone"), "y\n");
    assert!(root.join("new").exists());
    let text = read("b");
    assert!(text.contains("ours\n=======\nwork\n"), "{text}");

    // Now the files are compared with the project as it is, so the corrected text merges.
    let patch: String = text.lines().map(|line| format!("+{line}\n")).collect();
    let patch = format!("--- a/b\n+++ b/b\n@@ -1 +1,5 @@\n{patch}");
    assert_eq!(files_with_marks(&patch), ["b"]);
    fs::write(root.join("b"), "ours\nwork\n").unwrap();
    let corrected = capture_canonical_worktree_tree(&root).await.unwrap();
    let (again, none) = merge_with_marks(&root, &ours, &ours, &corrected)
        .await
        .unwrap();
    assert_eq!((again, none), (corrected, Vec::new()));
}

#[tokio::test]
async fn build_output_of_the_project_is_left_out() {
    let (_dir, root) = repository();
    fs::create_dir_all(root.join("web/node_modules/left")).unwrap();
    fs::write(root.join("web/node_modules/left/index.js"), "").unwrap();
    fs::write(root.join("web/index.js"), "").unwrap();
    let present = tree(&root, &[("a", "a\n")]).await;
    let kept = tree_without_build_output(&root, &present).await.unwrap();
    let names = crate::git::output(&root, &["ls-tree", "-r", "--name-only", &kept]).unwrap();
    assert_eq!(String::from_utf8(names).unwrap(), "a\nweb/index.js\n");
}

#[test]
fn only_the_marks_of_a_merge_are_looked_for() {
    let commit = "7eb6601995d9a636ad064ffff99839eb3cdb52a1";
    let text = "+++ b/doc.md\n+<<<<<<< HEAD\n+=======\n+>>>>>>> branch\n";
    assert!(files_with_marks(text).is_empty());
    // Marks that a patch removes are gone.
    assert!(files_with_marks(&format!("+++ b/a\n-<<<<<<< {commit}\n")).is_empty());
    let left = format!("+++ b/a\n+ok\n+++ b/src/c.rs\n+>>>>>>> {commit}\n+<<<<<<< {commit}\n");
    assert_eq!(files_with_marks(&left), ["src/c.rs"]);
}
