use super::*;
use ferrus::bridge::{GitNameKind, Worktree, WorktreeKind};
use worktrees::{create, read, remove};

fn there(name: &str) -> WorktreeStart {
    let (kind, name) = (GitNameKind::Branch, name.to_owned());
    WorktreeStart::Branch {
        of: GitName { kind, name },
    }
}

fn new(name: &str, from: Option<GitName>) -> WorktreeStart {
    let name = name.into();
    WorktreeStart::New { name, from }
}

/// What Git or Ferrus says against it.
fn refusal(action: GitAction, result: Result<String>) -> String {
    answer(action, result).unwrap_err().to_string()
}

/// A path as Git lists it.
fn listed(path: &Path) -> String {
    let path = path.to_str().unwrap();
    match cfg!(windows) {
        true => path.trim_start_matches(r"\\?\").replace('\\', "/"),
        false => path.to_owned(),
    }
}

/// A repository with a commit, the data directory of its project among those of others, and a folder
/// for its worktrees.
struct Place {
    repository: Repository,
    job: Job,
    folder: tempfile::TempDir,
    _data: tempfile::TempDir,
}

impl Place {
    fn new(repository: Repository, action: GitAction) -> Self {
        let data = tempfile::tempdir().unwrap();
        let mut job = job(&repository, &data);
        job.data_dir = data.path().join("projects/shop-1");
        job.action = action;
        std::fs::create_dir_all(&job.data_dir).unwrap();
        Self {
            repository,
            job,
            folder: tempfile::tempdir().unwrap(),
            _data: data,
        }
    }

    fn path(&self, name: &str) -> String {
        listed(&self.folder.path().canonicalize().unwrap().join(name))
    }

    fn list(&self) -> Vec<Worktree> {
        read(self.repository.root(), &self.job.data_dir)
            .unwrap()
            .list
    }

    fn paths(&self) -> Vec<String> {
        let list = self.list().into_iter().skip(1);
        list.map(|worktree| worktree.path).collect()
    }

    fn is_branch(&self, name: &str) -> bool {
        let list = self.repository.git(&["branch", "--list", name]);
        !list.is_empty()
    }
}

fn place(action: GitAction) -> Place {
    let repository = Repository::new();
    write(&repository, ".gitignore", ".ferrus/\n.env\n");
    repository.commit("a.rs", "a\n", "First");
    Place::new(repository, action)
}

#[tokio::test]
async fn worktrees_are_listed_with_what_they_are_for() {
    let place = place(GitAction::CreateWorktree);
    let (repository, job) = (&place.repository, &place.job);
    let (side, moved) = (place.path("side"), place.path("moved"));
    create(job, &side, new("side", None)).await.unwrap();
    create(job, &moved, new("moved", None)).await.unwrap();
    std::fs::rename(&moved, place.path("elsewhere")).unwrap();
    repository.git(&["worktree", "lock", "--reason", "on a disk", &side]);
    let project = "project_id = \"side-2\"\nname = \"side\"\ndata_dir = \"/none\"\n";
    std::fs::create_dir_all(place.folder.path().join("side/.ferrus")).unwrap();
    std::fs::write(
        place.folder.path().join("side/.ferrus/project.toml"),
        project,
    )
    .unwrap();
    // Those of another project in the same repository are of Ferrus as well.
    let other = job
        .data_dir
        .parent()
        .unwrap()
        .join("side-2/worktrees/t-001");
    let task = ["worktree", "add", "--quiet", "--detach"];
    repository.git(&[&task[..], &[other.to_str().unwrap()]].concat());

    let found = read(repository.root(), &job.data_dir).unwrap();
    let main = &found.list[0];
    assert!(main.is_here && main.kind == WorktreeKind::Main);
    assert_eq!(main.branch.as_deref(), Some("main"));
    let root = repository.root().canonicalize().unwrap();
    assert_eq!(found.name, root.file_name().unwrap().to_str().unwrap());
    let beside = std::path::Path::new(&found.beside).canonicalize().unwrap();
    assert_eq!(Some(&*beside), root.parent());
    assert_eq!((&*found.folder, &found.base), ("", &None));

    let find = |branch: Option<&str>| {
        let mut list = found.list.iter();
        list.find(|worktree| worktree.branch.as_deref() == branch)
            .unwrap()
    };
    let side = find(Some("side"));
    assert_eq!(side.locked.as_deref(), Some("on a disk"));
    assert_eq!(side.project.as_deref(), Some("side-2"));
    assert!(side.kind == WorktreeKind::Linked && !side.is_here && !side.gone);
    assert!(find(Some("moved")).gone);
    let task = WorktreeKind::Task {
        project: "side-2".into(),
        id: "t-001".into(),
    };
    assert_eq!(find(None).kind, task);

    // The other one sees itself as the place where it is, and the same main one.
    let there = read(Path::new(&side.path), &job.data_dir).unwrap();
    let here: Vec<_> = there.list.iter().filter(|one| one.is_here).collect();
    assert_eq!((here.len(), &here[0].path), (1, &side.path));
    assert_eq!((there.name, there.beside), (found.name, found.beside));
}

#[tokio::test]
async fn a_worktree_gets_a_new_branch_or_one_that_exists() {
    let (server, repository) = with_server();
    let first = repository.commit("a.rs", "a\n", "First");
    let place = Place::new(repository, GitAction::CreateWorktree);
    let (repository, job) = (&place.repository, &place.job);
    synchronize::push(job).await.unwrap();
    let other = beside(&server);
    other.git(&["switch", "--quiet", "--create", "theirs/one"]);
    let theirs = other.commit("b.rs", "b\n", "Theirs");
    other.git(&["push", "--quiet", "origin", "theirs/one"]);
    synchronize::fetch(job).await.unwrap();
    let name = ["symbolic-ref", "refs/remotes/origin/HEAD"];
    repository.git(&[&name[..], &["refs/remotes/origin/main"]].concat());
    let present = repository.commit("a.rs", "b\n", "Second");
    repository.git(&["branch", "side", &first]);
    // A tag of the same name is another place.
    repository.git(&["tag", "side"]);
    write(repository, "a.rs", "not committed\n");

    let base = read(repository.root(), &job.data_dir).unwrap().base;
    let remote = |name: &str| GitName {
        kind: GitNameKind::Remote,
        name: name.into(),
    };
    assert_eq!(base, Some(remote("origin/main")));
    let of = remote("origin/theirs/one");
    let cases = [
        ("a", there("side"), "side", &first),
        ("b", WorktreeStart::Branch { of }, "theirs/one", &theirs),
        ("c d", new("fix/here", None), "fix/here", &present),
        ("e", new("fix/base", base), "fix/base", &first),
    ];
    for (folder, start, branch, commit) in cases {
        let path = place.path(folder);
        let said = create(job, &path, start).await.unwrap();
        assert_eq!(said, format!("Created {path} with {branch}."));
        let git = |arguments: &[&str]| repository.git(&[&["-C", &path], arguments].concat());
        assert_eq!(git(&["branch", "--show-current"]), branch);
        assert_eq!(git(&["rev-parse", "HEAD"]), **commit);
        assert_eq!(git(&["status", "--porcelain"]), "");
        let follows = ["for-each-ref", "--format=%(upstream:short)"];
        let follows = git(&[&follows[..], &[&format!("refs/heads/{branch}")]].concat());
        let expected = if folder == "b" {
            "origin/theirs/one"
        } else {
            ""
        };
        assert_eq!(follows, expected);
    }
    // Nothing happened to the files of this one.
    assert_eq!(status(repository), "M a.rs");
}

#[tokio::test]
async fn nothing_is_left_of_a_worktree_that_was_refused() {
    let place = place(GitAction::CreateWorktree);
    let (repository, job) = (&place.repository, &place.job);
    std::fs::create_dir(place.path("full")).unwrap();
    std::fs::write(place.path("full/notes"), "mine").unwrap();
    let inside = repository
        .root()
        .join("inside")
        .to_str()
        .unwrap()
        .to_owned();
    let own = job.data_dir.join("worktrees/t-9");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    let cases = [
        ("side".to_owned(), "whole path"),
        (place.path("none/side"), "does not exist"),
        (place.path("full"), "There is something in"),
        (inside, "is a worktree itself"),
        (
            own.to_str().unwrap().to_owned(),
            "Ferrus keeps its own files there",
        ),
    ];
    for (path, reason) in cases {
        let result = create(job, &path, new("side", None)).await;
        let refusal = refusal(GitAction::CreateWorktree, result);
        assert!(refusal.contains(reason), "{path}: {refusal}");
        assert!(!place.is_branch("side"));
    }
    assert_eq!(
        std::fs::read_to_string(place.path("full/notes")).unwrap(),
        "mine"
    );
    let cases = [
        (new("two words", None), "cannot be the name of a branch"),
        (new("main", None), "There is a branch main already"),
        (
            new("side", Some(branches_tests::local("none"))),
            "does not exist any more",
        ),
        (there("none"), "does not exist any more"),
        (there("main"), "main"),
    ];
    for (start, reason) in cases {
        let result = create(job, &place.path("side"), start).await;
        let refusal = refusal(GitAction::CreateWorktree, result);
        assert!(refusal.contains(reason), "{refusal}");
    }
    // The present branch is in use, and stays.
    assert!(place.is_branch("main") && !place.is_branch("side"));
    assert!(!Path::new(&place.path("side")).exists());
    assert_eq!(place.paths(), [""; 0]);

    // Without a commit there is nothing to check out.
    let empty = Place::new(Repository::new(), GitAction::CreateWorktree);
    let result = create(&empty.job, &empty.path("side"), new("side", None)).await;
    let refusal = refusal(GitAction::CreateWorktree, result);
    assert!(refusal.contains("Commit something first"), "{refusal}");
}

#[tokio::test]
async fn a_worktree_goes_and_its_branch_stays() {
    let place = place(GitAction::RemoveWorktree);
    let (repository, job) = (&place.repository, &place.job);
    let path = place.path("with space");
    create(job, &path, new("side", None)).await.unwrap();
    std::fs::write(place.path("with space/new.rs"), "new\n").unwrap();
    let refused = refusal(GitAction::RemoveWorktree, remove(job, &path).await);
    assert!(
        refused.contains("is not committed. Commit it there"),
        "{refused}"
    );
    assert!(Path::new(&path).join("new.rs").exists());

    std::fs::remove_file(place.path("with space/new.rs")).unwrap();
    std::fs::write(place.path("with space/.env"), "ignored\n").unwrap();
    let said = remove(job, &path).await.unwrap();
    assert_eq!(
        said,
        format!("Removed {path}. The branch side is still there.")
    );
    assert!(!Path::new(&path).exists() && place.is_branch("side"));

    // One that somebody has deleted is only forgotten.
    let gone = place.path("gone");
    create(job, &gone, there("side")).await.unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    let again = create(job, &gone, new("again", None)).await;
    let again = refusal(GitAction::CreateWorktree, again);
    assert!(again.ends_with("Forget it first."), "{again}");
    assert!(!place.is_branch("again"));
    remove(job, &gone).await.unwrap();
    assert_eq!(place.paths(), [""; 0]);
    let again = refusal(GitAction::RemoveWorktree, remove(job, &gone).await);
    assert_eq!(again, "This worktree does not exist any more");
    assert!(repository.root().join("a.rs").exists());
}

#[tokio::test]
async fn some_worktrees_are_not_removed() {
    let place = place(GitAction::RemoveWorktree);
    let (repository, job) = (&place.repository, &place.job);
    let add = |path: &str| {
        repository.git(&["worktree", "add", "--quiet", "--detach", path]);
    };
    let (locked, lost, gone) = (place.path("locked"), place.path("lost"), place.path("gone"));
    let task = listed(&job.data_dir.canonicalize().unwrap().join("worktrees/t-007"));
    for path in [&locked, &lost, &gone, &task] {
        add(path);
    }
    repository.git(&["worktree", "lock", &locked]);
    for path in [&lost, &gone] {
        let commit = ["commit", "--quiet", "--allow-empty", "--message=Lost"];
        repository.git(&[&["-C", path], &commit[..]].concat());
    }
    std::fs::remove_dir_all(&gone).unwrap();

    let main = &place.list()[0].path;
    let cases = [
        (&**main, "has the repository itself"),
        (&task, "Nano works on t-007 in this folder"),
        (&locked, "The worktree is locked."),
        (&lost, "is on no branch, and would be lost"),
        (&gone, "is on no branch, and would be lost"),
    ];
    for (path, reason) in cases {
        let refusal = refusal(GitAction::RemoveWorktree, remove(job, path).await);
        assert!(refusal.contains(reason), "{refusal}");
    }
    assert_eq!(place.list().len(), 5);

    // The folders of its tasks would be left without a project.
    let project = "project_id = \"shop-1\"\nname = \"shop\"\ndata_dir = \"/none\"\n";
    let other = place.path("other");
    create(job, &other, new("other", None)).await.unwrap();
    std::fs::create_dir(place.path("other/.ferrus")).unwrap();
    std::fs::write(place.path("other/.ferrus/project.toml"), project).unwrap();
    let refused = refusal(GitAction::RemoveWorktree, remove(job, &other).await);
    assert!(refused.starts_with("Nano has begun t-007 in"), "{refused}");

    // Nor what another one has in it, which only a terminal can make.
    let (outer, inner) = (place.path("outer"), place.path("outer/.env"));
    create(job, &outer, new("outer", None)).await.unwrap();
    add(&inner);
    let refused = refusal(GitAction::RemoveWorktree, remove(job, &outer).await);
    assert!(refused.starts_with("Another worktree is in"), "{refused}");
    assert!(Path::new(&inner).join("a.rs").exists());
    remove(job, &inner).await.unwrap();
    remove(job, &outer).await.unwrap();

    // Nor the one that the project is in, from there.
    let mut there = self::job(repository, &place._data);
    (there.root, there.data_dir) = (lost.clone().into(), job.data_dir.clone());
    let refusal = self::refusal(GitAction::RemoveWorktree, remove(&there, &lost).await);
    assert!(
        refusal.contains("This project is in the folder"),
        "{refusal}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_hook_that_fails_does_not_hide_the_worktree() {
    let place = place(GitAction::CreateWorktree);
    let (repository, job) = (&place.repository, &place.job);
    hooks::hook(repository, "post-checkout", "echo 'No tool'; exit 3");
    let path = place.path("side");
    let result = create(job, &path, new("side", None)).await;
    let refusal = refusal(GitAction::CreateWorktree, result);
    let expected = "is there, but a hook of the repository failed. It said:";
    assert!(
        refusal.contains(expected) && refusal.contains("No tool"),
        "{refusal}"
    );
    assert_eq!(place.paths(), [path]);

    // Stopped while only the hook is left, so all of it is there.
    let started = place.path("started");
    let slow = format!("touch '{started}'; sleep 30");
    hooks::hook(repository, "post-checkout", &slow);
    let path = place.path("other");
    let stop = async {
        while !Path::new(&started).exists() {
            tokio::time::sleep(LOOK).await;
        }
        job.stop.cancel();
    };
    let (result, ()) = tokio::join!(create(job, &path, new("other", None)), stop);
    result.unwrap();
    assert!(Path::new(&path).join("a.rs").exists() && place.is_branch("other"));
}
