//! Writing, archiving, and reading specifications.

use super::*;

#[test]
fn a_specification_is_written_with_nano_and_saved_once_the_user_approves() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    assert_eq!(
        bridge.call(Action::ListSpecs),
        Ok(Answer::Specs { specs: Vec::new() })
    );
    let provider = Provider {
        base_url: serve_model(),
        model: "small".into(),
        ..Provider::default()
    };
    bridge
        .call(Action::SaveProvider {
            provider,
            key: KeyChange::Keep,
        })
        .unwrap();
    let start = |kind| Action::StartConversation {
        kind,
        spec: None,
        milestones: Vec::new(),
        model: None,
    };
    let Ok(Answer::Conversation { run_id: chat }) = bridge.call(start(ConversationKind::Work))
    else {
        panic!("no chat");
    };
    let Ok(Answer::Conversation { run_id }) = bridge.call(start(ConversationKind::Spec)) else {
        panic!("no conversation");
    };
    let say = |id: &str, text: &str| Action::SendMessage {
        run_id: run_id.clone(),
        input_id: id.into(),
        text: text.into(),
    };

    let mut entries = Vec::new();
    bridge.call(say("1", "Greet the user")).unwrap();
    until(&mut bridge, &mut entries, |activity| {
        *activity == Activity::Waiting
    });
    if !matches!(entries.last(), Some(Entry::Assistant { .. })) {
        // The session also waited for the first message.
        until(&mut bridge, &mut entries, |activity| {
            *activity == Activity::Waiting
        });
    }
    // Both conversations live side by side.
    bridge.until(|state| state.conversations.iter().filter(|chat| chat.live).count() == 2);
    let kind = |id: &str| {
        let found = bridge.state.conversations.iter();
        found.clone().find(|chat| chat.run_id == id).unwrap().kind
    };
    assert_eq!(kind(&run_id), ConversationKind::Spec);
    assert_eq!(kind(&chat), ConversationKind::Work);

    bridge.call(say("2", "English")).unwrap();
    until(&mut bridge, &mut entries, |activity| {
        *activity == Activity::Deciding
    });
    assert!(!project.root.join("docs").exists());
    // A message asks to change the draft instead of saving it.
    bridge.call(say("3", "Shorter")).unwrap();
    let count = |entries: &[Entry]| {
        let drafts = entries.iter();
        drafts
            .filter(|entry| matches!(entry, Entry::Draft { .. }))
            .count()
    };
    while count(&entries) < 2 {
        until(&mut bridge, &mut entries, |activity| {
            *activity == Activity::Deciding
        });
    }
    let drafts: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Draft { id, text, .. } => Some((id.clone(), text.clone())),
            _ => None,
        })
        .collect();
    assert!(drafts[0].1.starts_with("# Greeting"));
    assert!(drafts[1].1.starts_with("# Hi"));
    assert!(entries.contains(&Entry::DraftResult {
        id: drafts[0].0.clone(),
        outcome: DraftOutcome::Declined
    }));

    let save = |draft: usize| Action::SaveDraft {
        run_id: run_id.clone(),
        draft_id: drafts[draft].0.clone(),
    };
    assert!(bridge.call(save(0)).is_err());
    let save = save(1);
    assert_eq!(bridge.call(save.clone()), Ok(Answer::Done));
    until(&mut bridge, &mut entries, |activity| {
        matches!(activity, Activity::Ended { .. })
    });
    let Some(Entry::DraftResult {
        outcome: DraftOutcome::Saved { path },
        ..
    }) = entries.last()
    else {
        panic!("not saved: {entries:?}");
    };
    assert_eq!(
        fs::read_to_string(project.root.join(path)).unwrap(),
        drafts[1].1
    );
    assert!(bridge.call(save).is_err());

    let Ok(Answer::Specs { specs }) = bridge.call(Action::ListSpecs) else {
        panic!("no list");
    };
    assert_eq!(specs.len(), 1);
    assert_eq!(
        (specs[0].path.as_str(), specs[0].title.as_str()),
        (path.as_str(), "Hi")
    );
    assert_eq!((specs[0].completed, specs[0].milestones), (0, 1));
    assert!(specs[0].archived_at.is_none());
    bridge.until(|state| state.spec.as_ref().is_some_and(|spec| spec.path == *path));
    assert!(bridge.close());
}

const DONE: &str = "# Done\n\n## Milestones\n\n- [x] #1.0 Greet\n  - ID: m1.0\n";
const OPEN: &str = "# Open\n\n## Milestones\n\n- [ ] #1.0 Part\n  - ID: m1.0\n";

#[test]
fn a_specification_written_by_hand_follows_the_rules_and_replaces_nothing() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let Ok(Answer::SpecTemplate { text }) = bridge.call(Action::ReadSpecTemplate) else {
        panic!("no template");
    };
    assert!(text.starts_with("# ") && text.contains("## Milestones"));

    let write = |markdown: &str| Action::CreateSpec {
        markdown: markdown.into(),
    };
    for (broken, reason) in [
        ("## Milestones\n- [ ] #1.0 A\n  - ID: m1.0", "title"),
        ("# Title", "milestone"),
        ("# Title\n- [ ] #1.0 A", "ID"),
        (
            "# Title\n- [ ] #1.0 A\n  - ID: a\n- [ ] #1.1 B\n  - ID: a",
            "ID",
        ),
        ("# Title\n- [ ] #1.0 A\n  - ID: a\n## Outcome", "Outcome"),
    ] {
        let refusal = bridge.call(write(broken)).unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
    }
    assert!(bridge.call(write(&"x".repeat(SPEC_BYTES + 1))).is_err());
    assert!(!project.root.join("docs").exists());

    let mut paths = Vec::new();
    for text in [OPEN, "# Open\n\nOther\n- [ ] #1.0 Part\n  - ID: m1.0\n"] {
        let Ok(Answer::SpecCreated { path }) = bridge.call(write(text)) else {
            panic!("not saved");
        };
        assert_eq!(fs::read_to_string(project.root.join(&path)).unwrap(), text);
        bridge.until(|state| state.spec.as_ref().is_some_and(|spec| spec.path == path));
        paths.push(path);
    }
    assert_ne!(paths[0], paths[1]);
    assert_eq!(
        fs::read_to_string(project.root.join(&paths[0])).unwrap(),
        OPEN
    );
    assert!(bridge.close());
}

#[test]
fn a_completed_specification_is_archived_with_the_outcome_the_user_approves() {
    let project = Project::new();
    let specs = project.root.join("docs/specs");
    fs::create_dir_all(&specs).unwrap();
    fs::write(specs.join("done.md"), DONE).unwrap();
    let mut bridge = Bridge::open(&project);
    let provider = Provider {
        base_url: serve_model(),
        model: "small".into(),
        ..Provider::default()
    };
    bridge
        .call(Action::SaveProvider {
            provider,
            key: KeyChange::Keep,
        })
        .unwrap();
    let description = "# Greet\n\nSay hello.".into();
    bridge.call(Action::EnqueueTask { description }).unwrap();
    // Another specification is being worked on, and stays selected.
    let Ok(Answer::SpecCreated { path: current }) = bridge.call(Action::CreateSpec {
        markdown: OPEN.into(),
    }) else {
        panic!("not saved");
    };

    let blocker = |bridge: &mut Bridge, path: &str| {
        let Ok(Answer::Spec { spec }) = bridge.call(Action::ReadSpec { path: path.into() }) else {
            panic!("no specification");
        };
        spec.archive_blocker
    };
    let archive = |path: &str| Action::StartConversation {
        kind: ConversationKind::Archive,
        spec: Some(path.into()),
        milestones: Vec::new(),
        model: None,
    };
    let done = "docs/specs/done.md";
    assert!(
        blocker(&mut bridge, &current)
            .unwrap()
            .contains("incomplete")
    );
    assert!(blocker(&mut bridge, done).unwrap().contains("no task"));
    for path in [&*current, done, "ferrus.toml"] {
        assert!(bridge.call(archive(path)).is_err());
    }
    bridge.until(|state| state.conversations.is_empty());

    let database = rusqlite::Connection::open(project.root.join(".ferrus/data/ferrus.db")).unwrap();
    let link = "UPDATE tasks SET status = 'complete', spec_path = ?1, milestone_id = 'm1.0'";
    assert_eq!(database.execute(link, [done]).unwrap(), 1);
    drop(database);
    assert_eq!(blocker(&mut bridge, done), None);

    let Ok(Answer::Conversation { run_id }) = bridge.call(archive(done)) else {
        panic!("no conversation");
    };
    let mut entries = Vec::new();
    let begin = Action::SendMessage {
        run_id: run_id.clone(),
        input_id: "1".into(),
        text: "Archive it".into(),
    };
    bridge.call(begin).unwrap();
    until(&mut bridge, &mut entries, |activity| {
        *activity == Activity::Deciding
    });
    let Some(Entry::Draft { id, text, .. }) = entries.last().cloned() else {
        panic!("no draft: {entries:?}");
    };
    assert_eq!(text, "## Outcome\n\nIt greets.");
    assert_eq!(fs::read_to_string(specs.join("done.md")).unwrap(), DONE);
    bridge.until(|state| {
        state
            .conversations
            .iter()
            .any(|chat| chat.run_id == run_id && chat.kind == ConversationKind::Archive)
    });

    let save = Action::SaveDraft {
        run_id,
        draft_id: id.clone(),
    };
    bridge.call(save).unwrap();
    until(&mut bridge, &mut entries, |activity| {
        matches!(activity, Activity::Ended { .. })
    });
    let outcome = DraftOutcome::Saved { path: done.into() };
    assert_eq!(entries.last(), Some(&Entry::DraftResult { id, outcome }));
    let Ok(Answer::Spec { spec }) = bridge.call(Action::ReadSpec { path: done.into() }) else {
        panic!("no specification");
    };
    assert!(spec.archived_at.is_some() && spec.archive_blocker.is_none());
    assert!(spec.text.contains("It greets."));
    assert!(bridge.call(archive(done)).is_err());
    bridge.until(|state| state.spec.as_ref().is_some_and(|spec| spec.path == current));
    assert!(bridge.close());
}

#[test]
fn archived_specifications_are_listed_and_read_as_they_were_archived() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let spec = |title: &str, marks: &[char]| {
        let milestones: String = marks
            .iter()
            .enumerate()
            .map(|(index, mark)| format!("- [{mark}] #1.{index} Step\n  - ID: m1.{index}\n"))
            .collect();
        format!("# {title}\n\n## Milestones\n\n{milestones}")
    };
    let database = rusqlite::Connection::open(project.root.join(".ferrus/data/ferrus.db")).unwrap();
    let archive = |name: &str, closed_at: &str, text: &str| {
        let dir = project.root.join(".ferrus/data/archive/specs").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("spec.md"), text).unwrap();
        database
            .execute(
                "INSERT INTO spec_archives (spec_path, archive_dir, closed_at, task_count, run_count, outcome) VALUES (?1, ?2, ?3, 1, 1, 'Done')",
                [&format!("docs/specs/{name}.md"), &dir.display().to_string(), closed_at],
            )
            .unwrap();
    };
    let specs = project.root.join("docs/specs");
    fs::create_dir_all(&specs).unwrap();
    fs::write(specs.join("2026-01-01-new.md"), spec("New", &['x', ' '])).unwrap();
    fs::write(specs.join("2026-01-02-done.md"), spec("Edited", &['x'])).unwrap();
    fs::write(
        specs.join("2026-01-03-again.md"),
        spec("Again", &['x', ' ']),
    )
    .unwrap();
    fs::write(specs.join("notes.txt"), "not a specification").unwrap();
    let outcome = format!("{}\n## Outcome\n\nIt works.\n", spec("Done", &['x']));
    archive("2026-01-02-done", "2026-02-01T00:00:00Z", &outcome);
    archive(
        "2025-12-01-gone",
        "2026-03-01T00:00:00Z",
        &spec("Gone", &['x']),
    );
    archive(
        "2026-01-03-again",
        "2026-04-01T00:00:00Z",
        &spec("Before", &['x']),
    );

    let Ok(Answer::Specs { specs }) = bridge.call(Action::ListSpecs) else {
        panic!("no list");
    };
    let listed: Vec<_> = specs
        .iter()
        .map(|spec| {
            let archived = spec.archived_at.as_deref().map(|at| &at[..7]);
            (
                spec.title.as_str(),
                spec.completed,
                spec.milestones,
                archived,
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("Again", 1, 2, None),
            ("New", 1, 2, None),
            ("Gone", 1, 1, Some("2026-03")),
            ("Done", 1, 1, Some("2026-02")),
        ]
    );

    let path = "docs/specs/2026-01-02-done.md".to_owned();
    let Ok(Answer::Spec { spec }) = bridge.call(Action::ReadSpec { path }) else {
        panic!("not read");
    };
    assert_eq!(spec.text, outcome);
    assert!(spec.archived_at.is_some() && spec.milestones[0].completed);
    for path in [
        "ferrus.toml",
        "docs/specs/../../ferrus.toml",
        "docs/specs/notes.txt",
    ] {
        assert!(bridge.call(Action::ReadSpec { path: path.into() }).is_err());
    }
    assert!(bridge.close());
}
