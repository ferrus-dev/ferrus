//! The user looks at what a task changed, comments on lines, and edits files.

use super::*;
use restart_tests::{details, ends, with_task};

/// Plays a Supervisor that writes the task for comments.
pub(super) fn prepared(session: &str) -> Value {
    assert!(session.contains("exactly one task") && session.contains("+half"));
    let arguments = json!({"input":{"description":"# Say it better"}}).to_string();
    json!({"tool_calls":[{"index":0, "id":"comments", "type":"function", "function":{"name":"enqueue_task", "arguments":arguments}}]})
}

fn t_001() -> Subject {
    Subject::Task { id: "t-001".into() }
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
        quote: None,
        by: Author::User,
        note: false,
        written_at: None,
        sent: None,
    }
}

fn save(bridge: &mut Bridge, comments: &[Comment]) {
    let save = Action::SaveComments {
        on: t_001(),
        comments: comments.to_vec(),
    };
    assert_eq!(bridge.call(save), Ok(Answer::Done));
}

fn send(bridge: &mut Bridge) -> Result<Answer, String> {
    bridge.call(Action::SendComments { on: t_001() })
}

pub(super) fn replies(bridge: &mut Bridge, on: Subject) -> Vec<CommentReply> {
    match bridge.call(Action::ReadReplies { on }) {
        Ok(Answer::Replies { replies }) => replies,
        other => panic!("{other:?}"),
    }
}

fn now(bridge: &mut Bridge) -> String {
    match bridge.call(Action::ReadCurrentChanges { of: t_001() }) {
        Ok(Answer::Changes { patch, cut: false }) => patch,
        other => panic!("{other:?}"),
    }
}

#[test]
fn comments_become_a_task_that_the_executor_does() {
    let (project, mut bridge) = with_task(&setup(serve_model()));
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
        sent: Some(Sent::Task {
            id: "t-002".into(),
            number: Some(1),
        }),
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
    assert_eq!(replies(&mut bridge, t_001()), []);
    bridge.until(|state| state.tasks.len() == 2 && state.tasks[1].status == "complete");
    let read = replies(&mut bridge, t_001());
    let written_at = read[0].written_at.clone();
    assert!(written_at.as_ref().is_some_and(|time| time.ends_with('Z')));
    let reply = CommentReply {
        comment: "one".into(),
        text: Some("Says it whole.".into()),
        is_shared: false,
        written_at,
        changed: Some(vec!["made.txt".into()]),
    };
    assert_eq!(read, [reply]);
    let made = fs::read_to_string(project.root.join("made.txt")).unwrap();
    assert_eq!(made.trim(), "whole");
    let now = now(&mut bridge);
    assert!(now.contains("\n+whole\n") && !now.contains("half"), "{now}");
    let submitted = details(&mut bridge).patch.unwrap();
    assert!(submitted.contains("\n+half\n"));

    // The Supervisor can write the task instead, and the user approves it.
    save(&mut bridge, &[sent.clone(), comment("two", "Better?")]);
    let discuss = Action::DiscussComments { on: t_001() };
    let Ok(Answer::Conversation { run_id }) = bridge.call(discuss) else {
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
    let (project, mut bridge) = with_task(&setup(serve_model()));
    bridge.call(Action::SetQueue { running: true }).unwrap();
    ends(&mut bridge, "complete");
    let path = || "made.txt".to_owned();
    let Ok(Answer::File { text, digest }) = bridge.call(Action::ReadFile { path: path() }) else {
        panic!("no file");
    };
    // Git for Windows has written it.
    assert_eq!(text.replace("\r\n", "\n"), "half\n");
    let save = |text: &str, digest: &str| Action::SaveFile {
        path: path(),
        text: text.into(),
        digest: digest.into(),
    };
    let saved = bridge.call(save("mine\n", &digest));
    assert!(matches!(&saved, Ok(Answer::File { text, .. }) if text == "mine\n"));
    assert_eq!(text_of(project.root.join("made.txt")), "mine\n");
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
    let refusal = bridge.call(Action::ReadCurrentChanges { of: t_001() });
    assert!(refusal.unwrap_err().contains("no longer has the files"));
    assert!(bridge.close());
}

#[test]
fn comments_on_files_follow_their_lines_into_a_task() {
    let (project, mut bridge) = with_task(&setup(serve_model()));
    fs::create_dir(project.root.join("src")).unwrap();
    fs::write(project.root.join("src/a.rs"), "one\ntwo\nthree\n").unwrap();
    let files = bridge.call(Action::ListFiles);
    let Ok(Answer::Files { files, cut: false }) = files else {
        panic!("{files:?}");
    };
    assert!(files.iter().any(|path| path == "src/a.rs"), "{files:?}");
    assert!(!files.iter().any(|path| path.starts_with(".ferrus/data")));

    let line = |number| Line {
        before: false,
        number,
    };
    let on_file = |id: &str, number, quote: &str| Comment {
        path: "src/a.rs".into(),
        start: line(number),
        end: line(number + 1),
        quote: Some(quote.into()),
        ..comment(id, "Say more")
    };
    let comments = vec![on_file("a", 2, "two\nthree"), on_file("b", 1, "gone\ntwo")];
    let on = Subject::Files;
    let save = Action::SaveComments {
        on: on.clone(),
        comments: comments.clone(),
    };
    assert_eq!(bridge.call(save), Ok(Answer::Done));
    let read = Action::ReadComments { on: on.clone() };
    assert_eq!(bridge.call(read), Ok(Answer::Comments { comments }));

    // Two lines came before them. The other place is gone, and goes by its old number.
    fs::write(project.root.join("src/a.rs"), "new\nnew\none\ntwo\nthree\n").unwrap();
    let Ok(Answer::Comments { comments }) = bridge.call(Action::SendComments { on }) else {
        panic!("not sent");
    };
    let places: Vec<_> = comments.iter().map(|item| item.start.number).collect();
    assert_eq!(places, [4, 1]);
    assert!(comments.iter().all(|item| item.sent.is_some()));
    let task = fs::read_to_string(project.root.join(".ferrus/tasks/t-002.md")).unwrap();
    assert!(
        task.starts_with("# Address the comments on src/a.rs\n"),
        "{task}"
    );
    assert!(
        task.contains("### 1. `src/a.rs`, lines 4 to 5\n\n```\ntwo\nthree\n```\n\n> Say more\n"),
        "{task}"
    );
    assert!(bridge.close());
}
