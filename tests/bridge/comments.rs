//! The user looks at what a task changed, comments on lines, and edits files.

use super::*;
use restart_tests::{details, ends, with_task};

/// Plays a Supervisor that writes the task for comments.
pub(super) fn prepared(session: &str) -> Value {
    assert!(session.contains("exactly one task") && session.contains("+half"));
    let arguments = json!({"input":{"description":"# Say it better"}}).to_string();
    json!({"tool_calls":[{"index":0, "id":"comments", "type":"function", "function":{"name":"enqueue_task", "arguments":arguments}}]})
}

fn comment(id: &str, text: &str) -> Comment {
    let line = Line {
        before: false,
        number: 1,
    };
    Comment {
        id: id.into(),
        path: "made.txt".into(),
        start: line,
        end: line,
        text: text.into(),
        sent: None,
    }
}

fn save(bridge: &mut Bridge, comments: &[Comment]) {
    let save = Action::SaveComments {
        task_id: "t-001".into(),
        comments: comments.to_vec(),
    };
    assert_eq!(bridge.call(save), Ok(Answer::Done));
}

fn send(bridge: &mut Bridge) -> Result<Answer, String> {
    let task_id = "t-001".into();
    bridge.call(Action::SendComments { task_id })
}

fn now(bridge: &mut Bridge) -> String {
    let task_id = "t-001".into();
    match bridge.call(Action::ReadCurrentChanges { task_id }) {
        Ok(Answer::Changes { patch, cut: false }) => patch,
        other => panic!("{other:?}"),
    }
}

#[test]
fn comments_become_a_task_that_the_executor_does() {
    let (project, mut bridge) = with_task(provider(serve_model()));
    let first = comment("one", "Say whole.\n\n# Not a heading");
    save(&mut bridge, std::slice::from_ref(&first));
    assert_eq!(details(&mut bridge).comments, [first.clone()]);
    let refusal = send(&mut bridge).unwrap_err();
    assert!(refusal.contains("t-001 is pending"), "{refusal}");

    bridge.call(Action::SetQueue { running: true }).unwrap();
    ends(&mut bridge, "complete");
    bridge.call(Action::SetQueue { running: false }).unwrap();
    assert!(now(&mut bridge).contains("\n+half\n"));

    // They outlive the application.
    assert!(bridge.close());
    let mut bridge = Bridge::open(&project);
    let sent = Comment {
        sent: Some(Sent::Task { id: "t-002".into() }),
        ..first
    };
    let comments = vec![sent.clone()];
    assert_eq!(send(&mut bridge), Ok(Answer::Comments { comments }));
    assert_eq!(details(&mut bridge).comments, [sent.clone()]);
    let refusal = send(&mut bridge).unwrap_err();
    assert!(refusal.contains("no comments"), "{refusal}");

    let task = fs::read_to_string(project.root.join(".ferrus/tasks/t-002.md")).unwrap();
    assert!(task.contains("Task t-001 was \"Make a file\""), "{task}");
    let end =
        "### 1. `made.txt`, line 1\n\n```diff\n+half\n```\n\n> Say whole.\n>\n> # Not a heading\n";
    assert!(task.ends_with(end), "{task}");
    bridge.until(|state| state.tasks.len() == 2 && state.tasks[1].status == "complete");
    let made = fs::read_to_string(project.root.join("made.txt")).unwrap();
    assert_eq!(made.trim(), "whole");
    let now = now(&mut bridge);
    assert!(now.contains("\n+whole\n") && !now.contains("half"), "{now}");
    let submitted = details(&mut bridge).patch.unwrap();
    assert!(submitted.contains("\n+half\n"));

    // The Supervisor can write the task instead, and the user approves it.
    save(&mut bridge, &[sent.clone(), comment("two", "Better?")]);
    let task_id = "t-001".into();
    let Ok(Answer::Conversation { run_id }) = bridge.call(Action::DiscussComments { task_id })
    else {
        panic!("no conversation");
    };
    let mut entries = Vec::new();
    bridge
        .call(Action::SendMessage {
            run_id: run_id.clone(),
            input_id: "1".into(),
            text: "Write it".into(),
        })
        .unwrap();
    until(&mut bridge, &mut entries, |activity| {
        *activity == Activity::Deciding
    });
    let draft_id = "# Say it better";
    let id = entries.iter().rev().find_map(|entry| match entry {
        Entry::Draft {
            id, text, origin, ..
        } if text == draft_id && origin.is_none() => Some(id.clone()),
        _ => None,
    });
    let save = Action::SaveDraft {
        run_id: run_id.clone(),
        draft_id: id.unwrap(),
    };
    assert_eq!(bridge.call(save), Ok(Answer::Done));
    bridge.until(|state| state.tasks.len() == 3);
    let two = Comment {
        sent: Some(Sent::Conversation { run_id }),
        ..comment("two", "Better?")
    };
    assert_eq!(details(&mut bridge).comments, [sent, two]);
    assert!(bridge.close());
}

#[test]
fn the_user_edits_a_file_and_sees_it_among_the_changes() {
    let (project, mut bridge) = with_task(provider(serve_model()));
    bridge.call(Action::SetQueue { running: true }).unwrap();
    ends(&mut bridge, "complete");
    let path = || "made.txt".to_owned();
    let Ok(Answer::File { text, digest }) = bridge.call(Action::ReadFile { path: path() }) else {
        panic!("no file");
    };
    assert_eq!(text, "half\n");
    let save = |text: &str, digest: &str| Action::SaveFile {
        path: path(),
        text: text.into(),
        digest: digest.into(),
    };
    let saved = bridge.call(save("mine\n", &digest));
    assert!(matches!(&saved, Ok(Answer::File { text, .. }) if text == "mine\n"));
    let made = fs::read_to_string(project.root.join("made.txt")).unwrap();
    assert_eq!(made, "mine\n");
    assert!(now(&mut bridge).contains("\n+mine\n"));
    let Ok(Answer::File { digest: after, .. }) = saved else {
        panic!("not saved");
    };
    let refusal = bridge.call(save(&"\u{1}".repeat(1024 * 1024 + 1), &after));
    assert!(refusal.unwrap_err().contains("larger than 1 MB"));
    let refusal = bridge.call(save("late\n", &digest)).unwrap_err();
    assert!(refusal.contains("changed by something else"), "{refusal}");
    let read = Action::ReadFile {
        path: ".ferrus/project.toml".into(),
    };
    assert!(bridge.call(read).is_err());

    // Without a trace of the files before the task there is nothing to compare with.
    fs::remove_dir_all(project.root.join(".git")).unwrap();
    bridge.call(Action::InitGit).unwrap();
    let task_id = "t-001".into();
    let refusal = bridge.call(Action::ReadCurrentChanges { task_id });
    assert!(refusal.unwrap_err().contains("no longer has the files"));
    assert!(bridge.close());
}
