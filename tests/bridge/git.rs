//! The Git history, while the user works in a terminal beside the window.

use super::*;
use ferrus::bridge::{CommitDetails, GitHistory};

fn git(project: &Project, arguments: &[&str]) {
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
