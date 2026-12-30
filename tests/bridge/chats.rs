//! Conversations the user puts aside, or removes for good.

use super::*;

pub(super) fn converse(bridge: &mut Bridge) -> String {
    let start = Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        milestones: Vec::new(),
    };
    let Ok(Answer::Conversation { run_id }) = bridge.call(start) else {
        panic!("no conversation");
    };
    let message = Action::SendMessage {
        run_id: run_id.clone(),
        input_id: "1".into(),
        text: "What is in ferrus.toml?".into(),
    };
    bridge.call(message).unwrap();
    until_answered(bridge, &mut Vec::new());
    run_id
}

#[test]
fn a_conversation_is_archived_and_deleted() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    bridge.set_up(&setup(serve_model()));
    let first = converse(&mut bridge);
    let second = converse(&mut bridge);
    let is = |state: &ProjectState, id: &str, live: bool, archived: bool| {
        let mut chats = state.conversations.iter();
        chats.any(|chat| chat.run_id == id && chat.live == live && chat.archived == archived)
    };
    bridge.until(|state| is(state, &first, false, false) && is(state, &second, true, false));

    // A live one ends first.
    let archive = |run_id: &str, archived| Action::ArchiveConversation {
        run_id: run_id.into(),
        archived,
    };
    assert_eq!(bridge.call(archive(&second, true)), Ok(Answer::Done));
    bridge.until(|state| is(state, &second, false, true));
    assert!(bridge.close());
    let mut bridge = Bridge::open(&project);
    bridge.until(|state| is(state, &second, false, true) && is(state, &first, false, false));
    for _ in 0..2 {
        assert_eq!(bridge.call(archive(&second, false)), Ok(Answer::Done));
    }
    bridge.until(|state| is(state, &second, false, false));

    let third = converse(&mut bridge);
    let session = |id: &str| project.root.join(".ferrus/data/nano/sessions").join(id);
    for id in [&first, &third] {
        assert!(session(id).exists());
        let run_id = id.clone();
        let deleted = bridge.call(Action::DeleteConversation { run_id });
        assert_eq!(deleted, Ok(Answer::Done));
        assert!(!session(id).exists());
    }
    bridge.until(|state| state.conversations.len() == 1);
    assert_eq!(bridge.state.conversations[0].run_id, second);
    for wrong in [&*first, "../../data", ""] {
        let run_id = wrong.to_owned();
        let refusal = bridge.call(Action::DeleteConversation { run_id });
        assert!(refusal.is_err(), "{wrong}");
    }
    assert!(session(&second).exists());
    assert!(bridge.close());
}

#[test]
fn the_run_of_a_task_is_not_a_conversation_to_delete() {
    let (project, mut bridge) = restart_tests::with_task(&setup(serve_model()));
    bridge.call(Action::SetQueue { running: true }).unwrap();
    restart_tests::ends(&mut bridge, "complete");
    let run_id = bridge.state.runs[0].id.clone();
    let session = project
        .root
        .join(".ferrus/data/nano/sessions")
        .join(&run_id);
    assert!(session.exists());
    let refusal = bridge
        .call(Action::DeleteConversation { run_id })
        .unwrap_err();
    assert!(refusal.contains("no such conversation"), "{refusal}");
    assert!(session.exists());
    assert!(bridge.close());
}

#[test]
fn a_conversation_says_why_the_server_refused_it() {
    let project = Project::new();
    let (url, _requests) = checks_tests::scripted(vec![Err(400)]);
    let mut bridge = Bridge::open(&project);
    bridge.set_up(&setup(url));
    let start = Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        milestones: Vec::new(),
    };
    let Ok(Answer::Conversation { run_id }) = bridge.call(start) else {
        panic!("no conversation");
    };
    let message = Action::SendMessage {
        run_id: run_id.clone(),
        input_id: "1".into(),
        text: "What is in ferrus.toml?".into(),
    };
    bridge.call(message).unwrap();
    let why = |entry: &Entry| matches!(entry, Entry::Failure { text } if text.contains(checks_tests::REFUSAL));
    // The session ends at once, and its last words still arrive.
    let mut entries = Vec::new();
    while !entries.iter().any(why) {
        let event = bridge.wait(|event| matches!(event, Event::Transcript { .. }));
        if let Event::Transcript { update } = event {
            entries.extend(update.entries);
        }
    }
    let kind = |entry: &Entry| matches!(entry, Entry::Failure { text } if text.ends_with("refused the request (HTTP 400)"));
    assert!(entries.iter().any(kind), "{entries:?}");

    // They are there as long as the project is open, and in no file.
    let open = Action::OpenConversation {
        run_id: run_id.clone(),
    };
    bridge.send(open);
    bridge.wait(|event| {
        matches!(event, Event::Transcript { update } if update.reset && update.entries.iter().any(why))
    });
    assert!(bridge.close());
    let session = project.root.join(".ferrus/data/nano/sessions").join(run_id);
    let journal = fs::read_to_string(session.join("events.jsonl")).unwrap();
    assert!(journal.contains("model_failed") && !journal.contains(checks_tests::REFUSAL));
}
