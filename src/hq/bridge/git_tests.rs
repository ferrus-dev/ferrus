use super::*;
use std::process::Command;

/// A repository whose commits do not depend on the settings of whoever runs the tests.
pub(super) struct Repository {
    directory: tempfile::TempDir,
    commits: std::cell::Cell<usize>,
}

impl Repository {
    pub(super) fn new() -> Self {
        let repository = Self {
            directory: tempfile::tempdir().unwrap(),
            commits: Default::default(),
        };
        repository.git(&["init", "--quiet", "--initial-branch=main"]);
        let settings = [
            ("core.autocrlf", "false"),
            ("core.hooksPath", ".git/hooks"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("user.name", "Ada"),
            ("user.email", "ada@example.invalid"),
        ];
        for (name, value) in settings {
            repository.git(&["config", name, value]);
        }
        repository
    }

    pub(super) fn root(&self) -> &Path {
        self.directory.path()
    }

    pub(super) fn git(&self, arguments: &[&str]) -> String {
        let date = format!("2026-12-29T09:{:02}:00+04:00", self.commits.get());
        let output = Command::new("git")
            .args(arguments)
            .current_dir(self.root())
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{arguments:?}: {error}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Change a file, and commit it with this message.
    pub(super) fn commit(&self, file: &str, text: &str, message: &str) -> String {
        self.commits.set(self.commits.get() + 1);
        std::fs::write(self.root().join(file), text).unwrap();
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub(super) fn history(&self) -> GitHistory {
        history(self.root(), None, 0).unwrap()
    }
}

fn subjects(history: &GitHistory) -> Vec<&str> {
    let commits = history.commits.iter();
    commits.map(|commit| &*commit.subject).collect()
}

fn names(commit: &Commit) -> Vec<(GitNameKind, &str)> {
    let names = commit.names.iter();
    names.map(|name| (name.kind, &*name.name)).collect()
}

#[test]
fn a_project_without_commits_has_an_empty_history() {
    let directory = tempfile::tempdir().unwrap();
    assert!(history(directory.path(), None, 0).is_err());

    let empty = Repository::new().history();
    assert_eq!(empty.branch.as_deref(), Some("main"));
    assert_eq!((empty.head, empty.commits.len()), (None, 0));
}

#[test]
fn a_commit_has_its_author_message_and_changes() {
    let repository = Repository::new();
    let message =
        "Add it, as one\nsubject\n\n# Why\n\n- \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}";
    let first = repository.commit("a.rs", "one\n", message);
    let second = repository.commit("a.rs", "two\n", "Change it");
    repository.git(&["tag", "--annotate", "v1", "--message", "First", &first]);
    repository.git(&["branch", "other", &first]);

    let read = repository.history();
    assert_eq!(read.head.as_ref(), Some(&second));
    assert_eq!((read.upstream, read.more), (None, false));
    let [newest, oldest] = &read.commits[..] else {
        panic!("two commits");
    };
    assert_eq!(names(newest), [(GitNameKind::Branch, "main")]);
    let expected = [(GitNameKind::Branch, "other"), (GitNameKind::Tag, "v1")];
    assert_eq!(names(oldest), expected);
    assert_eq!(newest.parents, [first.as_str()]);
    assert!(oldest.parents.is_empty() && !oldest.unpushed);
    assert_eq!(oldest.subject, "Add it, as one subject");
    assert_eq!(oldest.written_at, "2026-12-29T09:01:00+04:00");
    assert_eq!(
        (&*oldest.author, &*oldest.email),
        ("Ada", "ada@example.invalid")
    );

    let whole = commit(repository.root(), first.clone()).unwrap();
    assert_eq!(&whole.commit, oldest);
    assert_eq!(whole.body, message.split_once("\n\n").unwrap().1);
    let added = "diff --git a/a.rs b/a.rs\nnew file mode 100644\n";
    assert!(whole.patch.starts_with(added) && !whole.cut);
    let changed = commit(repository.root(), second).unwrap().patch;
    assert!(changed.ends_with("-one\n+two\n"), "{changed}");
}

#[test]
fn a_patch_is_written_alike_whatever_the_settings_are() {
    let repository = Repository::new();
    repository.commit("a.rs", "one\n", "First");
    let second = repository.commit("a.rs", "two\n", "Second");
    let before = commit(repository.root(), second.clone()).unwrap();
    let settings = [
        ("diff.noprefix", "true"),
        ("diff.external", "false"),
        ("color.ui", "always"),
        ("log.showSignature", "true"),
        ("log.decorate", "full"),
        ("format.pretty", "fuller"),
    ];
    for (name, value) in settings {
        repository.git(&["config", name, value]);
    }
    assert_eq!(commit(repository.root(), second).unwrap(), before);
}

#[test]
fn a_merge_shows_what_it_brought_to_its_branch() {
    let repository = Repository::new();
    repository.commit("a.rs", "a\n", "First");
    repository.git(&["switch", "--quiet", "--create", "side"]);
    repository.commit("b.rs", "b\n", "Side");
    repository.git(&["switch", "--quiet", "main"]);
    repository.commit("c.rs", "c\n", "Main");
    repository.git(&["merge", "--quiet", "--message", "Merge", "side"]);

    let read = repository.history();
    assert_eq!(subjects(&read), ["Merge", "Main", "Side", "First"]);
    assert_eq!(read.commits[0].parents.len(), 2);
    let merge = commit(repository.root(), read.commits[0].id.clone()).unwrap();
    assert!(merge.patch.contains("b/b.rs") && !merge.patch.contains("c.rs"));
}

#[test]
fn a_long_history_is_read_in_parts_from_the_same_commit() {
    let repository = Repository::new();
    // One process makes all of them.
    let mut commits = String::new();
    for number in 1..=COMMITS + 5 {
        let who = format!("Ada <ada@example.invalid> {number} +0000");
        let message = number.to_string();
        commits += &format!(
            "commit refs/heads/main\nauthor {who}\ncommitter {who}\ndata {}\n{message}\n",
            message.len()
        );
    }
    let import = ["fast-import", "--quiet"];
    let (imported, _) = git::run(repository.root(), &import, commits.as_bytes()).unwrap();
    assert!(imported);

    let first = repository.history();
    assert_eq!((first.commits.len(), first.more), (COMMITS, true));
    assert_eq!(first.commits[0].subject, (COMMITS + 5).to_string());
    // A commit that comes meanwhile does not move the rest.
    repository.commit("a.rs", "a\n", "New");
    let rest = history(repository.root(), first.head, COMMITS).unwrap();
    assert_eq!(subjects(&rest), ["5", "4", "3", "2", "1"]);
    assert!(!rest.more);
}

#[test]
fn a_branch_is_compared_with_the_one_on_the_server() {
    let server = Repository::new();
    server.commit("a.rs", "a\n", "First");
    let local = Repository::new();
    let address = server.root().to_str().unwrap();
    local.git(&["remote", "add", "origin", address]);
    local.git(&["fetch", "--quiet", "origin"]);
    local.git(&["reset", "--quiet", "--hard", "origin/main"]);
    assert_eq!(local.history().upstream, None);
    local.git(&["branch", "--quiet", "--set-upstream-to=origin/main"]);
    // The usual name of the main branch of a server, which is not another branch.
    local.git(&["remote", "set-head", "origin", "main"]);

    server.commit("a.rs", "b\n", "Theirs");
    local.git(&["fetch", "--quiet", "origin"]);
    local.commit("b.rs", "1\n", "Mine");
    local.commit("b.rs", "2\n", "Mine too");
    let read = local.history();
    let upstream = Upstream {
        name: "origin/main".into(),
        ahead: 2,
        behind: 1,
    };
    assert_eq!(read.upstream, Some(upstream));
    let unpushed = read.commits.iter().map(|commit| commit.unpushed);
    assert_eq!(unpushed.collect::<Vec<_>>(), [true, true, false]);

    let theirs = local.git(&["rev-parse", "origin/main"]);
    let theirs = commit(local.root(), theirs).unwrap().commit;
    assert_eq!(names(&theirs), [(GitNameKind::Remote, "origin/main")]);

    // Without a branch there is nothing to compare.
    local.git(&["checkout", "--quiet", "--detach"]);
    let detached = local.history();
    assert_eq!((detached.branch, detached.upstream), (None, None));
    assert_eq!(detached.commits.len(), 3);
}

#[test]
fn only_the_id_of_a_commit_is_taken() {
    let repository = Repository::new();
    repository.commit("a.rs", "a\n", "First");
    let target = repository.root().join("written");
    let option = format!("--output={}", target.display());
    for id in [
        &*option,
        "main",
        "HEAD",
        "",
        &"0".repeat(40),
        &"g".repeat(40),
    ] {
        assert!(commit(repository.root(), id.into()).is_err(), "{id}");
        assert!(
            history(repository.root(), Some(id.into()), 0).is_err(),
            "{id}"
        );
    }
    assert!(!target.exists());
}

#[test]
fn a_huge_commit_ends_at_a_whole_line() {
    let repository = Repository::new();
    let text = "0123456789\n".repeat(PATCH_BYTES / 10);
    let id = repository.commit("a.txt", &text, "Huge");
    let whole = commit(repository.root(), id).unwrap();
    assert!(whole.cut && whole.patch.len() <= PATCH_BYTES);
    assert!(whole.patch.ends_with("\n+0123456789\n"));
}
