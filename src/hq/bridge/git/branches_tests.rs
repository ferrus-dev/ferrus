use super::*;
use branches::{create, read, switch};
use ferrus::bridge::{GitNameKind, Upstream};

pub(super) fn local(name: &str) -> GitName {
    let (kind, name) = (GitNameKind::Branch, name.to_owned());
    GitName { kind, name }
}

fn remote(name: &str) -> GitName {
    let (kind, name) = (GitNameKind::Remote, name.to_owned());
    GitName { kind, name }
}

fn current(repository: &Repository) -> String {
    repository.git(&["branch", "--show-current"])
}

/// What Git or Ferrus says against it.
fn refusal(result: Result<String>) -> String {
    let refusal = answer(GitAction::SwitchBranch, result);
    refusal.unwrap_err().to_string()
}

#[tokio::test]
async fn branches_are_listed_with_what_they_follow() {
    let (data, (server, repository)) = (tempfile::tempdir().unwrap(), with_server());
    let empty = read(repository.root()).unwrap();
    assert_eq!(
        (empty.current.as_deref(), empty.local.len()),
        (Some("main"), 0)
    );

    let job = job(&repository, &data);
    repository.commit("a.rs", "a\n", "First");
    synchronize::push(&job).await.unwrap();
    let other = beside(&server);
    other.git(&["switch", "--quiet", "--create", "theirs/one"]);
    other.commit("b.rs", "b\n", "Theirs");
    other.git(&["push", "--quiet", "origin", "theirs/one"]);
    synchronize::fetch(&job).await.unwrap();
    // Another name of `origin/main`, which most repositories have.
    let name = ["symbolic-ref", "refs/remotes/origin/HEAD"];
    repository.git(&[&name[..], &["refs/remotes/origin/main"]].concat());
    repository.commit("a.rs", "b\n", "Second | with a sign");
    repository.git(&["branch", "side"]);
    let beside = data.path().join("beside");
    repository.git(&[
        "worktree",
        "add",
        "--quiet",
        beside.to_str().unwrap(),
        "side",
    ]);

    let branches = read(repository.root()).unwrap();
    assert!(!branches.more);
    assert_eq!(branches.current.as_deref(), Some("main"));
    let find = |name: &str| branches.local.iter().find(|branch| branch.name == name);
    let main = find("main").unwrap();
    let there = Upstream {
        name: "origin/main".into(),
        ahead: 1,
        behind: 0,
    };
    assert_eq!((&main.upstream, &main.worktree), (&Some(there), &None));
    assert_eq!(main.subject, "Second | with a sign");
    let side = find("side").unwrap();
    assert!(side.worktree.as_ref().unwrap().ends_with("beside"));
    let there: Vec<_> = branches.remote.iter().map(|branch| &*branch.name).collect();
    assert_eq!(there, ["origin/theirs/one"]);

    // The server has removed it.
    repository.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    let branches = read(repository.root()).unwrap();
    assert!(
        branches
            .local
            .iter()
            .all(|branch| branch.upstream.is_none())
    );
}

#[tokio::test]
async fn a_switch_takes_changes_along_and_overwrites_nothing() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    let job = job(&repository, &data);
    write(&repository, "same.rs", "same\n");
    write(&repository, ".gitignore", ".env\n");
    repository.commit("a.rs", "a\n", "First");
    repository.git(&["switch", "--quiet", "--create", "side"]);
    repository.commit("a.rs", "side\n", "Side");
    repository.git(&["switch", "--quiet", "--create", "secret"]);
    write(&repository, ".env", "of the branch\n");
    repository.git(&["add", "--force", ".env"]);
    repository.git(&["commit", "--quiet", "--message", "Secret"]);
    repository.git(&["switch", "--quiet", "main"]);

    write(&repository, "same.rs", "mine\n");
    write(&repository, "new.rs", "mine\n");
    let said = switch(&job, local("side")).await.unwrap();
    assert_eq!(said, "Switched to side.");
    assert_eq!(status(&repository), "M same.rs\n?? new.rs");
    let said = switch(&job, local("side")).await.unwrap();
    assert_eq!(said, "side is checked out already.");

    write(&repository, "a.rs", "mine\n");
    let said = refusal(switch(&job, local("main")).await);
    assert!(said.starts_with("Git could not switch to the branch. It would write over"));
    assert!(said.contains("a.rs"), "{said}");
    // Git would take an ignored file for one that nobody needs.
    write(&repository, ".env", "mine\n");
    let said = refusal(switch(&job, local("secret")).await);
    assert!(said.contains(".env"), "{said}");
    let env = std::fs::read_to_string(repository.root().join(".env"));
    assert_eq!(
        (current(&repository), env.unwrap()),
        ("side".into(), "mine\n".into())
    );

    assert!(refusal(switch(&job, local("none")).await).contains("does not exist"));
    let tag = GitName {
        kind: GitNameKind::Tag,
        name: "v1".into(),
    };
    repository.git(&["tag", "v1"]);
    assert!(refusal(switch(&job, tag).await).contains("not a branch"));
}

#[tokio::test]
async fn a_pull_does_not_overwrite_an_ignored_file() {
    let (data, (server, repository)) = (tempfile::tempdir().unwrap(), with_server());
    let job = job(&repository, &data);
    let first = repository.commit(".gitignore", ".env\n", "First");
    synchronize::push(&job).await.unwrap();
    let other = beside(&server);
    write(&other, ".env", "theirs\n");
    other.git(&["add", "--force", ".env"]);
    other.git(&["commit", "--quiet", "--message", "Theirs"]);
    other.git(&["push", "--quiet"]);

    write(&repository, ".env", "mine\n");
    let said = refusal(synchronize::pull(&job).await);
    assert!(said.contains(".env"), "{said}");
    let env = std::fs::read_to_string(repository.root().join(".env"));
    assert_eq!(env.unwrap(), "mine\n");
    assert_eq!(repository.git(&["rev-parse", "HEAD"]), first);
}

#[tokio::test]
async fn a_branch_of_the_server_gets_one_here() {
    let (data, (server, repository)) = (tempfile::tempdir().unwrap(), with_server());
    let job = job(&repository, &data);
    repository.commit("a.rs", "a\n", "First");
    synchronize::push(&job).await.unwrap();
    let other = beside(&server);
    other.git(&["switch", "--quiet", "--create", "feat/theirs"]);
    other.commit("b.rs", "b\n", "Theirs");
    other.git(&["push", "--quiet", "origin", "feat/theirs"]);
    synchronize::fetch(&job).await.unwrap();

    let said = switch(&job, remote("origin/feat/theirs")).await.unwrap();
    let expected = "Switched to feat/theirs, a new branch that follows origin/feat/theirs.";
    assert_eq!(said, expected);
    let there = repository.history().upstream.unwrap();
    assert_eq!(
        (&*there.name, there.ahead, there.behind),
        ("origin/feat/theirs", 0, 0)
    );
    assert_eq!(read(repository.root()).unwrap().remote, []);
    // It is not made again, and the one that is there is not moved.
    let said = refusal(switch(&job, remote("origin/feat/theirs")).await);
    assert!(said.contains("already"), "{said}");
}

#[tokio::test]
async fn a_new_branch_begins_where_the_user_says() {
    let (data, (server, repository)) = (tempfile::tempdir().unwrap(), with_server());
    let job = job(&repository, &data);
    let said = create(&job, "first", None).await.unwrap();
    assert_eq!(said, "Created first, and switched to it.");
    create(&job, "main", None).await.unwrap();

    let first = repository.commit("a.rs", "a\n", "First");
    synchronize::push(&job).await.unwrap();
    let second = repository.commit("a.rs", "b\n", "Second");
    write(&repository, "new.rs", "mine\n");
    create(&job, " feat/here ", None).await.unwrap();
    assert_eq!(current(&repository), "feat/here");
    assert_eq!(repository.git(&["rev-parse", "HEAD"]), second);
    assert_eq!(status(&repository), "?? new.rs");

    let from = Some(remote("origin/main"));
    let said = create(&job, "feat/there", from).await.unwrap();
    assert_eq!(
        said,
        "Created feat/there from origin/main, and switched to it."
    );
    assert_eq!(repository.git(&["rev-parse", "HEAD"]), first);
    // It does not follow `main`, so a push makes a branch of its own there.
    assert_eq!(repository.history().upstream, None);
    synchronize::push(&job).await.unwrap();
    let place = server.path().to_str().unwrap();
    let there = repository.git(&["--git-dir", place, "rev-parse", "feat/there"]);
    assert_eq!(there, first);

    for name in [
        "", " ", "a b", "a..b", "-x", "HEAD", "@", "@{-1}", "a~", "a.lock", "main",
    ] {
        let result = create(&job, name, None).await;
        assert!(result.is_err(), "{name}");
    }
    assert!(create(&job, "x", Some(local("none"))).await.is_err());
    assert_eq!(current(&repository), "feat/there");
}

#[tokio::test]
async fn a_commit_without_a_branch_is_not_lost() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    let job = job(&repository, &data);
    repository.commit("a.rs", "a\n", "First");
    repository.git(&["switch", "--quiet", "--detach"]);
    // `main` has this one as well.
    switch(&job, local("main")).await.unwrap();
    repository.git(&["switch", "--quiet", "--detach"]);
    let lost = repository.commit("a.rs", "b\n", "On no branch");
    for result in [
        switch(&job, local("main")).await,
        create(&job, "other", Some(local("main"))).await,
    ] {
        assert!(refusal(result).contains("Create a branch for it first"));
    }
    create(&job, "kept", None).await.unwrap();
    switch(&job, local("main")).await.unwrap();
    assert_eq!(repository.git(&["rev-parse", "kept"]), lost);
}

#[tokio::test]
async fn a_branch_without_the_settings_of_ferrus_says_so() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    let job = job(&repository, &data);
    repository.commit("a.rs", "a\n", "First");
    repository.git(&["switch", "--quiet", "--create", "side"]);
    repository.commit("ferrus.toml", "", "Set up");
    let said = switch(&job, local("main")).await.unwrap();
    assert!(
        said.starts_with("Switched to main. It has no ferrus.toml"),
        "{said}"
    );
    let said = switch(&job, local("side")).await.unwrap();
    assert_eq!(said, "Switched to side.");
}

#[tokio::test]
async fn no_task_copies_the_files_while_git_changes_them() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    repository.commit("a.rs", "a\n", "First");
    let work = Work::default();
    let job = Job {
        files: work.files.clone(),
        ..job(&repository, &data)
    };
    let changing = job.files().await.unwrap();
    assert!(work.files().is_none());
    drop(changing);

    let copying = work.files().unwrap();
    let stopped = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        job.stop.cancel();
    };
    let (created, ()) = tokio::join!(create(&job, "side", None), stopped);
    assert!(created.unwrap_err().is::<Stopped>());
    assert_eq!(current(&repository), "main");

    // Git goes on by itself when the files are copied.
    let job = Job {
        stop: Cancellation::default(),
        ..job
    };
    let copied = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        drop(copying);
    };
    let (created, ()) = tokio::join!(create(&job, "side", None), copied);
    created.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_hook_that_fails_afterwards_is_told_apart() {
    let (data, repository) = (tempfile::tempdir().unwrap(), Repository::new());
    let job = job(&repository, &data);
    repository.commit("a.rs", "a\n", "First");
    repository.git(&["branch", "side"]);
    hooks::hook(&repository, "post-checkout", "echo 'No git-lfs'; exit 2");
    let said = refusal(switch(&job, local("side")).await);
    assert!(
        said.starts_with("Your files are changed, but a hook"),
        "{said}"
    );
    assert!(said.ends_with("It said:\nNo git-lfs"), "{said}");
    assert_eq!(current(&repository), "side");
}
