//! Tasks prepared from the milestones of a specification.

use super::*;

pub(super) const PARTS: &str = "docs/specs/parts.md";

#[test]
fn milestones_are_started_with_the_tasks_the_user_approves() {
    let project = Project::new();
    let directory = project.root.join("docs/specs");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        project.root.join(PARTS),
        "# Parts\n\n## Milestones\n\n- [ ] #1.0 One\n  - ID: m1.0\n  - Depends on: none\n\
         - [ ] #1.1 Next\n  - ID: m1.1\n  - Depends on: #1.0\n\
         - [ ] #2.0 Two\n  - ID: m2.0\n  - Depends on: none\n",
    )
    .unwrap();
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
    let start = |milestones: &[&str]| Action::StartConversation {
        kind: ConversationKind::Tasks,
        spec: Some(PARTS.into()),
        milestones: milestones.iter().map(|id| (*id).into()).collect(),
        model: None,
    };
    for (milestones, reason) in [
        (&["m1.0", "m1.1"][..], "waiting for"),
        (&["m9.9"], "no milestone m9.9"),
        (&[], "Which milestones"),
    ] {
        let refusal = bridge.call(start(milestones)).unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
    }

    let Ok(Answer::Conversation { run_id }) = bridge.call(start(&["m2.0", "m1.0"])) else {
        panic!("no conversation");
    };
    bridge
        .call(Action::SendMessage {
            run_id: run_id.clone(),
            input_id: "1".into(),
            text: "Prepare them".into(),
        })
        .unwrap();
    let mut entries = Vec::new();
    for (title, milestone) in [("# First", "m1.0"), ("# Second", "m2.0")] {
        let draft_id = loop {
            let waiting = entries.iter().find_map(|entry| match entry {
                Entry::Draft { id, text, .. } if text == title => Some((id.clone(), entry.clone())),
                _ => None,
            });
            if let Some((id, entry)) = waiting {
                let origin = Some(Origin {
                    spec_path: PARTS.into(),
                    milestone_id: milestone.into(),
                });
                let text = title.into();
                let expected = Entry::Draft {
                    id: id.clone(),
                    text,
                    origin,
                };
                assert_eq!(entry, expected);
                break id;
            }
            until(&mut bridge, &mut entries, |activity| {
                *activity == Activity::Deciding
            });
        };
        let save = Action::SaveDraft {
            run_id: run_id.clone(),
            draft_id,
        };
        assert_eq!(bridge.call(save), Ok(Answer::Done));
    }
    until(&mut bridge, &mut entries, |activity| {
        matches!(activity, Activity::Ended { .. })
    });

    let outcomes: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::DraftResult { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect();
    let queued = |id: &str| DraftOutcome::Queued { task_id: id.into() };
    assert!(matches!(&outcomes[0], DraftOutcome::Failed { text } if text.contains("m1.0")));
    assert_eq!(outcomes[1..], [queued("t-001"), queued("t-002")]);
    bridge.until(|state| state.tasks.len() == 2);
    let origins: Vec<_> = bridge
        .state
        .tasks
        .iter()
        .map(|task| (task.spec_path.as_deref(), task.milestone_id.as_deref()))
        .collect();
    assert_eq!(
        origins,
        [(Some(PARTS), Some("m1.0")), (Some(PARTS), Some("m2.0"))]
    );
    bridge.until(|state| {
        let mut chats = state.conversations.iter();
        chats.any(|chat| chat.run_id == run_id && chat.kind == ConversationKind::Tasks)
    });

    let Ok(Answer::Spec { spec }) = bridge.call(Action::ReadSpec { path: PARTS.into() }) else {
        panic!("no specification");
    };
    let work: Vec<_> = spec
        .milestones
        .iter()
        .map(|milestone| (milestone.task.as_deref(), milestone.can_start()))
        .collect();
    assert_eq!(
        work,
        [
            (Some("t-001"), false),
            (None, false),
            (Some("t-002"), false)
        ]
    );
    let refusal = bridge.call(start(&["m1.0"])).unwrap_err();
    assert!(refusal.contains("task t-001 is pending"), "{refusal}");
    assert!(bridge.close());
}
