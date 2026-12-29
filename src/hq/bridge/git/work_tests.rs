use super::*;
use crate::hq::bridge::git::tests::Repository;
use ferrus::bridge::ChangeKind;

#[path = "branches_tests.rs"]
mod branches_tests;
#[path = "worktrees_tests.rs"]
mod worktrees_tests;

/// A job in a repository, and the folder for the data of its project.
fn job(repository: &Repository, data: &tempfile::TempDir) -> Job {
    Job {
        root: repository.root().to_owned(),
        data_dir: data.path().to_owned(),
        stop: Cancellation::default(),
        shown: Shown::default(),
        files: Alone::default(),
        action: GitAction::Fetch,
    }
}

fn write(repository: &Repository, path: &str, text: &str) {
    let path = repository.root().join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn listed(repository: &Repository) -> Vec<ChangedFile> {
    uncommitted::read(repository.root()).unwrap().files
}

fn status(repository: &Repository) -> String {
    repository.git(&["status", "--porcelain", "--untracked-files=all"])
}

/// A bare repository, and one that has it as `origin`.
fn with_server() -> (tempfile::TempDir, Repository) {
    let server = tempfile::tempdir().unwrap();
    let local = Repository::new();
    let address = server.path().to_str().unwrap();
    local.git(&[
        "init",
        "--quiet",
        "--bare",
        "--initial-branch=main",
        address,
    ]);
    local.git(&["remote", "add", "origin", address]);
    (server, local)
}

/// Another user of the same server.
fn beside(server: &tempfile::TempDir) -> Repository {
    let other = Repository::new();
    let address = server.path().to_str().unwrap();
    other.git(&["remote", "add", "origin", address]);
    other.git(&["fetch", "--quiet", "origin"]);
    other.git(&["reset", "--quiet", "--hard", "origin/main"]);
    other.git(&["branch", "--quiet", "--set-upstream-to=origin/main"]);
    other
}

#[tokio::test]
async fn only_the_chosen_files_are_committed() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    let long = "a line\n".repeat(30);
    for (path, text) in [("old.rs", &*long), ("gone.rs", "gone\n"), ("a.rs", "a\n")] {
        write(&repository, path, text);
    }
    repository.commit("staged.rs", "before\n", "First");
    // Moved in a file manager, so Git has not been told.
    let root = repository.root();
    std::fs::rename(root.join("old.rs"), root.join("new name.rs")).unwrap();
    std::fs::remove_file(root.join("gone.rs")).unwrap();
    write(&repository, "a.rs", "b\n");
    write(&repository, "deep/[er]/\u{e9}.rs", "new\n");
    write(&repository, "left.rs", "left\n");
    write(&repository, "staged.rs", "after\n");
    write(&repository, ".ferrus/project.toml", "own\n");
    repository.git(&["add", "staged.rs"]);

    let changes = uncommitted::read(repository.root()).unwrap();
    let kinds = changes.files.iter();
    let kinds: Vec<_> = kinds.map(|file| (&*file.path, file.kind)).collect();
    use ChangeKind::{Added, Changed, Deleted, Renamed};
    let expected = [
        ("a.rs", Changed),
        ("deep/[er]/\u{e9}.rs", Added),
        ("gone.rs", Deleted),
        ("left.rs", Added),
        ("new name.rs", Renamed),
        ("staged.rs", Changed),
    ];
    assert_eq!(kinds, expected);
    assert_eq!(changes.files[4].from.as_deref(), Some("old.rs"));
    assert!(changes.patch.contains("rename to new name.rs") && !changes.patch.contains(".ferrus"));
    assert_eq!(repository.history().uncommitted, 6);
    assert_eq!(
        repository.git(&["diff", "--cached", "--name-only"]),
        "staged.rs"
    );

    let left = ["left.rs", "staged.rs"];
    let chosen = changes.files.into_iter();
    let chosen = chosen.filter(|file| !left.contains(&&*file.path)).collect();
    let message = "Choose files\n\n# Not a comment\n- one\n";
    let job = job(&repository, &data);
    let said = uncommitted::commit(&job, chosen, message).await.unwrap();
    let id = repository.git(&["rev-parse", "HEAD"]);
    assert_eq!(said, format!("Committed 4 files as {}.", &id[..8]));
    assert_eq!(
        repository.git(&["log", "-1", "--format=%B"]),
        message.trim()
    );
    assert_eq!(
        status(&repository),
        "M  staged.rs\n?? .ferrus/project.toml\n?? left.rs"
    );
}

#[tokio::test]
async fn a_file_that_changed_since_is_not_committed() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    let first = repository.commit("a.rs", "a\n", "First");
    write(&repository, "a.rs", "seen\n");
    write(&repository, "b.rs", "seen\n");
    let files = listed(&repository);
    write(&repository, "b.rs", "not seen\n");
    let job = job(&repository, &data);
    let refusal = uncommitted::commit(&job, files.clone(), "Second").await;
    assert!(
        refusal
            .unwrap_err()
            .to_string()
            .starts_with("b.rs has changed")
    );
    for (files, message) in [(files, " \n"), (Vec::new(), "Second")] {
        assert!(uncommitted::commit(&job, files, message).await.is_err());
    }
    assert_eq!(repository.git(&["rev-parse", "HEAD"]), first);
    assert_eq!(status(&repository), "M a.rs\n?? b.rs");
}

#[tokio::test]
async fn the_first_commit_can_come_from_a_folder_of_the_repository() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    write(&repository, "project/a.rs", "a\n");
    write(&repository, "beside.rs", "b\n");
    let job = Job {
        root: repository.root().join("project"),
        ..job(&repository, &data)
    };
    let changes = uncommitted::read(&job.root).unwrap();
    assert_eq!((&*changes.folder, changes.files.len()), ("project/", 2));
    assert!(changes.patch.contains("+++ b/project/a.rs"));
    let chosen = changes.files.into_iter();
    let chosen = chosen.filter(|file| file.path == "project/a.rs").collect();
    uncommitted::commit(&job, chosen, "First").await.unwrap();
    assert_eq!(status(&repository), "?? beside.rs");
}

/// Git compares seconds, so such a change has the time and the size of what was committed.
#[test]
fn a_change_in_the_second_of_a_commit_is_seen_later_too() {
    let repository = Repository::new();
    repository.commit("a.rs", "a\n", "First");
    write(&repository, "a.rs", "b\n");
    write(&repository, "new.rs", "new\n");
    std::thread::sleep(Duration::from_millis(1_100));
    let paths = listed(&repository).into_iter().map(|file| file.path);
    assert_eq!(paths.collect::<Vec<_>>(), ["a.rs", "new.rs"]);
}

#[tokio::test]
async fn files_that_ferrus_is_changing_are_left_alone() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    repository.commit("a.rs", "a\n", "First");
    write(&repository, "a.rs", "b\n");
    let job = job(&repository, &data);
    let integration = working_files(data.path(), "").await.unwrap();
    let refusal = uncommitted::commit(&job, listed(&repository), "Second").await;
    let refusal = refusal.unwrap_err().to_string();
    assert!(
        refusal.starts_with("Ferrus is working in your files"),
        "{refusal}"
    );
    drop(integration);
    uncommitted::commit(&job, listed(&repository), "Second")
        .await
        .unwrap();
}

#[tokio::test]
async fn commits_go_to_the_server_and_come_from_it() {
    let (data, (server, local)) = (tempfile::tempdir().unwrap(), with_server());
    let job = job(&local, &data);
    let refusal = synchronize::push(&job).await.unwrap_err().to_string();
    assert!(refusal.contains("no commits yet"), "{refusal}");
    local.commit("a.rs", "a\n", "First");
    assert!(synchronize::pull(&job).await.is_err());

    // A new branch gets its place on the server.
    let said = synchronize::push(&job).await.unwrap();
    assert!(said.starts_with("Pushed main to origin"), "{said}");
    let upstream = local.history().upstream.unwrap();
    assert_eq!((&*upstream.name, upstream.ahead), ("origin/main", 0));
    local.commit("a.rs", "b\n", "Second");
    let said = synchronize::push(&job).await.unwrap();
    assert_eq!(said, "Pushed 1 commit to origin/main.");
    let said = synchronize::push(&job).await.unwrap();
    assert_eq!(said, "There was nothing new to push.");

    let other = beside(&server);
    other.commit("b.rs", "b\n", "Theirs");
    other.git(&["push", "--quiet"]);
    let said = synchronize::fetch(&job).await.unwrap();
    assert_eq!(said, "origin/main has 1 commit that you do not have.");
    assert!(!local.root().join("b.rs").exists());
    // What the user is working on stays.
    write(&local, "a.rs", "mine\n");
    let said = synchronize::pull(&job).await.unwrap();
    assert_eq!(said, "Pulled 1 commit from origin/main.");
    assert!(local.root().join("b.rs").exists());
    assert_eq!(status(&local), "M a.rs");
    let said = synchronize::pull(&job).await.unwrap();
    assert_eq!(said, "You have all commits of origin/main.");
}

#[tokio::test]
async fn nothing_is_merged_or_overwritten() {
    let (data, (server, local)) = (tempfile::tempdir().unwrap(), with_server());
    let job = job(&local, &data);
    let first = local.commit("a.rs", "a\n", "First");
    synchronize::push(&job).await.unwrap();
    let other = beside(&server);
    other.commit("a.rs", "theirs\n", "Theirs");
    other.git(&["push", "--quiet"]);

    // The user would lose this text, also when Git is set to put it aside.
    local.git(&["config", "merge.autostash", "true"]);
    local.git(&["config", "pull.rebase", "true"]);
    write(&local, "a.rs", "mine\n");
    let refusal = answer(GitAction::Pull, synchronize::pull(&job).await);
    let refusal = refusal.unwrap_err().to_string();
    assert!(refusal.starts_with("Git could not pull.") && refusal.contains("a.rs"));
    assert_eq!(local.git(&["rev-parse", "HEAD"]), first);
    assert_eq!(status(&local), "M a.rs");

    let mine = local.commit("a.rs", "mine\n", "Mine");
    let refusal = synchronize::pull(&job).await.unwrap_err().to_string();
    assert!(refusal.contains("Ferrus does not merge them"), "{refusal}");
    let refusal = answer(GitAction::Push, synchronize::push(&job).await);
    let refusal = refusal.unwrap_err().to_string();
    assert!(refusal.contains("Pull first."), "{refusal}");
    assert_eq!(local.git(&["rev-parse", "HEAD"]), mine);
}

#[tokio::test]
async fn a_push_never_takes_another_branch_along() {
    let (data, (server, local)) = (tempfile::tempdir().unwrap(), with_server());
    let job = job(&local, &data);
    local.commit("a.rs", "a\n", "First");
    synchronize::push(&job).await.unwrap();
    local.git(&["config", "push.default", "matching"]);
    local.git(&["switch", "--quiet", "--create", "side"]);
    synchronize::push(&job).await.unwrap();
    // Both have something new.
    let side = local.commit("a.rs", "b\n", "Side");
    local.git(&["branch", "--quiet", "--force", "main", "side"]);
    synchronize::push(&job).await.unwrap();
    let there = |branch: &str| {
        let place = server.path().to_str().unwrap();
        local.git(&["--git-dir", place, "rev-parse", branch])
    };
    assert_eq!(there("side"), side);
    assert_ne!(there("main"), side);

    // The branch of the server has another name, so Git does not guess.
    local.git(&["switch", "--quiet", "--create", "new", "origin/main"]);
    local.git(&["config", "--unset", "push.default"]);
    local.commit("a.rs", "c\n", "New");
    assert!(synchronize::push(&job).await.is_err());
    assert_ne!(there("main"), local.git(&["rev-parse", "HEAD"]));
}

#[tokio::test]
async fn a_repository_without_a_server_says_so() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    repository.commit("a.rs", "a\n", "First");
    let job = job(&repository, &data);
    for result in [
        synchronize::fetch(&job).await,
        synchronize::push(&job).await,
    ] {
        assert!(result.unwrap_err().to_string().contains("has no server"));
    }
    repository.git(&["remote", "add", "origin", "/nowhere/at/all"]);
    let refusal = answer(GitAction::Fetch, synchronize::fetch(&job).await);
    let refusal = refusal.unwrap_err().to_string();
    assert!(refusal.contains("It said:\nfatal: "), "{refusal}");
}

#[cfg(unix)]
mod hooks {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, time::Duration, time::Instant};

    pub(super) fn hook(repository: &Repository, name: &str, script: &str) {
        let path = repository.root().join(".git/hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn a_hook_can_refuse_a_commit() {
        let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
        let first = repository.commit("a.rs", "a\n", "First");
        write(&repository, "new.rs", "new\n");
        hook(&repository, "pre-commit", "echo 'No tabs, please'; exit 1");
        let job = job(&repository, &data);
        let result = uncommitted::commit(&job, listed(&repository), "Second").await;
        let refusal = answer(GitAction::Commit, result).unwrap_err().to_string();
        assert_eq!(refusal, "Git could not commit. It said:\nNo tabs, please");
        assert_eq!(repository.git(&["rev-parse", "HEAD"]), first);
        // The index is again as it was.
        assert_eq!(status(&repository), "?? new.rs");
    }

    #[tokio::test]
    async fn a_commit_can_be_stopped() {
        let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
        repository.commit("a.rs", "a\n", "First");
        write(&repository, "new.rs", "new\n");
        hook(
            &repository,
            "pre-commit",
            "echo here > .git/began; sleep 60",
        );
        let job = job(&repository, &data);
        let began = repository.root().join(".git/began");
        let stop = async {
            while !began.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            job.stop.cancel();
            Instant::now()
        };
        let commit = uncommitted::commit(&job, listed(&repository), "Second");
        let (result, stopped) = tokio::join!(commit, stop);
        assert!(result.unwrap_err().is::<Stopped>());
        assert!(stopped.elapsed() < Duration::from_secs(5));
        assert_eq!(status(&repository), "?? new.rs");
        assert!(!repository.root().join(".git/index.lock").exists());
    }

    #[tokio::test]
    async fn a_pull_changes_the_files_whole() {
        let (data, (server, local)) = (tempfile::tempdir().unwrap(), with_server());
        let job = job(&local, &data);
        local.commit("a.rs", "a\n", "First");
        synchronize::push(&job).await.unwrap();
        let other = beside(&server);
        other.commit("b.rs", "b\n", "Theirs");
        other.git(&["push", "--quiet"]);

        hook(&local, "post-merge", "echo here > .git/began; sleep 60");
        let began = local.root().join(".git/began");
        let stop = async {
            while !began.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            job.stop.cancel();
            Instant::now()
        };
        let (result, stopped) = tokio::join!(synchronize::pull(&job), stop);
        assert_eq!(result.unwrap(), "Pulled 1 commit from origin/main.");
        assert!(stopped.elapsed() < Duration::from_secs(5));
        assert_eq!(status(&local), "");
        assert!(local.root().join("b.rs").exists());
    }

    #[tokio::test]
    async fn what_a_hook_leaves_behind_keeps_nobody_waiting() {
        let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
        write(&repository, "a.rs", "a\n");
        hook(&repository, "post-commit", "sleep 20 &");
        let job = job(&repository, &data);
        let began = Instant::now();
        let files = listed(&repository);
        uncommitted::commit(&job, files, "First").await.unwrap();
        assert!(began.elapsed() < Duration::from_secs(10));
    }
}
