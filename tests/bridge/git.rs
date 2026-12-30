//! The Git history, while the user works in a terminal beside the window, and what Git does for them.

use super::*;
use ferrus::bridge::{
    Branches, ChangedFile, CommitDetails, GitHistory, GitName, GitNameKind, Uncommitted,
};

pub(super) fn git(project: &Project, arguments: &[&str]) {
    let settings = [
        "core.autocrlf=false",
        "commit.gpgsign=false",
        "user.name=Ada",
        "user.email=ada@example.invalid",
    ];
    let mut command = Command::new("git");
    for setting in settings {
        command.args(["-c", setting]);
    }
    let command = command.args(arguments).current_dir(&project.root);
    assert!(command.status().unwrap().success(), "{arguments:?}");
}

fn history(bridge: &mut Bridge) -> Result<GitHistory, String> {
    let (head, skip) = (None, 0);
    match bridge.call(Action::ReadHistory { head, skip })? {
        Answer::History { history } => Ok(history),
        other => panic!("{other:?}"),
    }
}

fn commit(bridge: &mut Bridge, id: &str) -> Result<CommitDetails, String> {
    match bridge.call(Action::ReadCommit { id: id.into() })? {
        Answer::Commit { commit } => Ok(commit),
        other => panic!("{other:?}"),
    }
}

#[test]
fn commits_from_a_terminal_appear_with_their_changes() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    assert!(history(&mut bridge).unwrap_err().contains("Git repository"));

    git(&project, &["init", "--quiet", "--initial-branch=main"]);
    bridge.until(|state| state.git);
    assert_eq!((&bridge.state.branch, &bridge.state.head), (&None, &None));
    assert_eq!(history(&mut bridge).unwrap().commits, []);

    git(&project, &["add", ".gitignore"]);
    git(&project, &["commit", "--quiet", "--message", "Begin"]);
    // The state says that there is something new to read.
    bridge.until(|state| state.head.is_some());
    let first = history(&mut bridge).unwrap();
    assert_eq!(first.head, bridge.state.head);
    assert_eq!(first.branch, bridge.state.branch);

    git(&project, &["rm", "--quiet", "--cached", ".gitignore"]);
    let message = ["commit", "--quiet", "--message", "Remove it\n\nFor a test."];
    git(&project, &message);
    bridge.until(|state| state.head != first.head);
    let second = history(&mut bridge).unwrap();
    assert_eq!(second.commits[1].id, first.commits[0].id);
    let read = commit(&mut bridge, &second.commits[0].id).unwrap();
    assert_eq!(read.commit, second.commits[0]);
    assert_eq!(
        (&*read.commit.subject, &*read.body),
        ("Remove it", "For a test.")
    );
    assert!(read.patch.contains("deleted file") && read.patch.ends_with("-.ferrus/\n"));

    assert!(commit(&mut bridge, "HEAD").is_err());
    assert!(bridge.close());
}

fn uncommitted(bridge: &mut Bridge) -> Uncommitted {
    match bridge.call(Action::ReadUncommitted).unwrap() {
        Answer::Uncommitted { changes } => changes,
        other => panic!("{other:?}"),
    }
}

/// What Git has done, and whether it was stopped.
pub(super) fn done(answer: Result<Answer, String>) -> Result<(String, bool), String> {
    match answer? {
        Answer::GitDone { text, stopped } => Ok((text, stopped)),
        other => panic!("{other:?}"),
    }
}

fn commit_files(files: Vec<ChangedFile>, message: &str) -> Action {
    let message = message.into();
    Action::CommitFiles { files, message }
}

#[test]
fn chosen_files_are_committed_and_pushed() {
    let project = Project::new();
    let server = tempfile::tempdir().unwrap();
    let address = server.path().to_str().unwrap();
    git(&project, &["init", "--quiet", "--initial-branch=main"]);
    git(&project, &["init", "--quiet", "--bare", address]);
    for (name, value) in [("user.name", "Ada"), ("user.email", "ada@example.invalid")] {
        git(&project, &["config", name, value]);
    }
    std::fs::write(project.root.join("chosen.rs"), "chosen\n").unwrap();
    std::fs::write(project.root.join("left.rs"), "left\n").unwrap();

    let mut bridge = Bridge::open(&project);
    let changes = uncommitted(&mut bridge);
    let all = changes.files.len();
    assert_eq!(history(&mut bridge).unwrap().uncommitted, all);
    let chosen = changes.files.into_iter();
    let chosen: Vec<_> = chosen.filter(|file| file.path == "chosen.rs").collect();
    assert_eq!(chosen.len(), 1);
    let first = commit_files(chosen.clone(), "First");
    let (text, stopped) = done(bridge.call(first)).unwrap();
    assert!(text.starts_with("Committed 1 file as ") && !stopped);
    bridge.until(|state| state.head.is_some() && state.git_work.is_none());
    let left = uncommitted(&mut bridge).files;
    assert_eq!(left.len(), all - 1);
    assert!(left.iter().any(|file| file.path == "left.rs"));
    // There is nothing of it to commit again.
    assert!(done(bridge.call(commit_files(chosen, "Again"))).is_err());

    let refusal = done(bridge.call(Action::Push)).unwrap_err();
    assert!(refusal.contains("has no server"), "{refusal}");
    git(&project, &["remote", "add", "origin", address]);
    assert_eq!(
        history(&mut bridge).unwrap().remote.as_deref(),
        Some("origin")
    );
    done(bridge.call(Action::Push)).unwrap();
    let there = history(&mut bridge).unwrap().upstream.unwrap();
    assert_eq!((&*there.name, there.ahead), ("origin/main", 0));
    for action in [Action::Fetch, Action::Pull] {
        let (text, _) = done(bridge.call(action)).unwrap();
        assert_eq!(text, "You have all commits of origin/main.");
    }
    assert!(bridge.close());
}

#[test]
fn the_model_proposes_a_message_for_the_chosen_files_and_commits_nothing() {
    let project = Project::new();
    git(&project, &["init", "--quiet", "--initial-branch=main"]);
    git(&project, &["add", ".gitignore"]);
    git(
        &project,
        &["commit", "--quiet", "--message", "chore: begin"],
    );
    std::fs::write(project.root.join("chosen.rs"), "fn chosen() {}\n").unwrap();
    std::fs::write(project.root.join("left.rs"), "fn left() {}\n").unwrap();
    let mut bridge = Bridge::open(&project);
    let changes = uncommitted(&mut bridge);
    let chosen = changes.files.iter().filter(|file| file.path == "chosen.rs");
    let files: Vec<_> = chosen.cloned().collect();
    let ask = |written: &str| Action::SuggestMessage {
        files: files.clone(),
        written: written.into(),
    };
    let refusal = bridge.call(ask("")).unwrap_err();
    assert!(refusal.contains("Settings"), "{refusal}");

    let long = "a word ".repeat(30).leak();
    let (url, requests) = checks_tests::scripted(vec![
        Ok("```\nfeat: add a function\n- It is empty\n```"),
        Ok(long),
        Ok("feat: add chosen"),
        Err(401),
    ]);
    bridge.set_up(&setup(url));
    let text = "feat: add a function\n\n- It is empty".to_owned();
    assert_eq!(bridge.call(ask("")), Ok(Answer::Suggestion { text }));
    let asked = requests.recv().unwrap();
    assert!(asked["tools"].is_null());
    let asked = asked["messages"].to_string();
    for part in ["chore: begin", "new chosen.rs", "+fn chosen() {}"] {
        assert!(asked.contains(part), "{part}: {asked}");
    }
    assert!(!asked.contains("left.rs") && !asked.contains("begun this message"));

    let text = "feat: add chosen".to_owned();
    assert_eq!(bridge.call(ask("feat: ")), Ok(Answer::Suggestion { text }));
    let asked = [(); 2].map(|()| requests.recv().unwrap()["messages"].to_string());
    assert!(asked[0].contains("begun this message:\\nfeat:"));
    assert!(asked[1].contains("was refused"));

    let refusal = bridge.call(ask("")).unwrap_err();
    assert!(refusal.contains("API key"), "{refusal}");
    let files = Vec::new();
    let written = String::new();
    let nothing = Action::SuggestMessage { files, written };
    assert!(bridge.call(nothing).is_err());
    assert_eq!(history(&mut bridge).unwrap().commits.len(), 1);
    assert!(bridge.close());
}

#[cfg(unix)]
#[test]
fn git_does_one_thing_at_a_time_and_can_be_stopped() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new();
    git(&project, &["init", "--quiet", "--initial-branch=main"]);
    for (name, value) in [
        ("user.name", "Ada"),
        ("user.email", "ada@example.invalid"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(&project, &["config", name, value]);
    }
    let hooks = project.root.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nsleep 60\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut bridge = Bridge::open(&project);
    let files = uncommitted(&mut bridge).files;
    let commit = bridge.send(commit_files(files, "First"));
    bridge.until(|state| {
        let work = state.git_work.as_ref();
        work.is_some_and(|work| work.action == ferrus::bridge::GitAction::Commit)
    });
    let refusal = done(bridge.call(Action::Fetch)).unwrap_err();
    assert!(refusal.contains("still busy"), "{refusal}");
    // The bridge answers other questions meanwhile.
    assert_eq!(history(&mut bridge).unwrap().commits, []);
    assert_eq!(bridge.call(Action::StopGit), Ok(Answer::Done));
    let stopped = done(bridge.answer(commit)).unwrap();
    assert_eq!(stopped, ("Git was stopped.".into(), true));
    bridge.until(|state| state.git_work.is_none());
    assert_eq!(bridge.state.head, None);

    // Closing the bridge does not leave Git behind.
    let files = uncommitted(&mut bridge).files;
    bridge.send(commit_files(files, "First"));
    bridge.until(|state| state.git_work.is_some());
    assert!(bridge.close());
}

fn branches(bridge: &mut Bridge) -> Branches {
    match bridge.call(Action::ReadBranches).unwrap() {
        Answer::Branches { branches } => branches,
        other => panic!("{other:?}"),
    }
}

#[test]
fn branches_are_created_and_checked_out() {
    let project = Project::new();
    git(&project, &["init", "--quiet", "--initial-branch=main"]);
    git(&project, &["add", ".gitignore"]);
    git(&project, &["commit", "--quiet", "--message", "Begin"]);
    let mut bridge = Bridge::open(&project);
    let name = "set-up".to_owned();
    let create = Action::CreateBranch { name, from: None };
    let (text, _) = done(bridge.call(create)).unwrap();
    assert_eq!(text, "Created set-up, and switched to it.");
    bridge.until(|state| state.branch.as_deref() == Some("set-up") && state.git_work.is_none());
    git(&project, &["add", "ferrus.toml"]);
    git(&project, &["commit", "--quiet", "--message", "Set up"]);

    let all = branches(&mut bridge);
    assert_eq!(
        (all.current.as_deref(), all.local.len()),
        (Some("set-up"), 2)
    );
    let switch = |name: &str| Action::SwitchBranch {
        to: GitName {
            kind: GitNameKind::Branch,
            name: name.into(),
        },
    };
    // The window goes on where the file is missing, and finds the way back.
    let (text, _) = done(bridge.call(switch("main"))).unwrap();
    assert!(text.contains("no ferrus.toml"), "{text}");
    assert!(!project.root.join("ferrus.toml").exists());
    bridge.until(|state| state.branch.as_deref() == Some("main") && state.git_work.is_none());
    done(bridge.call(switch("set-up"))).unwrap();
    bridge.until(|state| state.branch.as_deref() == Some("set-up"));
    assert!(project.root.join("ferrus.toml").exists());
    assert!(bridge.close());
}
