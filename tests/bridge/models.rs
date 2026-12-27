//! Which model each role and each conversation uses.

use super::*;

/// The model of the conversation on screen, once it says something after `text` was sent.
fn ask(bridge: &mut Bridge, run_id: &str, text: &str) -> Option<ModelChoice> {
    let sent = bridge.call(Action::SendMessage {
        run_id: run_id.into(),
        input_id: text.into(),
        text: text.into(),
    });
    assert_eq!(sent, Ok(Answer::Done));
    let answered = |event: &Event| {
        matches!(event, Event::Transcript { update }
            if update.run_id == run_id
                && matches!(update.entries.last(), Some(Entry::Assistant { .. })))
    };
    match bridge.wait(answered) {
        Event::Transcript { update } => update.model,
        _ => unreachable!(),
    }
}

#[test]
fn a_role_has_its_own_model_and_a_conversation_can_change_it() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let (sender, requests) = mpsc::channel();
    let base_url = serve_models(move |choice| {
        let _ = sender.send(choice);
    });
    let asked = || requests.try_iter().collect::<Vec<_>>();
    let settings = Provider {
        supervisor: Some(choice("big", Some("high"))),
        ..provider(base_url)
    };
    let saved = bridge.call(Action::SaveProvider {
        provider: settings.clone(),
        key: KeyChange::Keep,
    });
    let Ok(Answer::Provider { provider: saved }) = saved else {
        panic!("not saved");
    };
    assert_eq!(saved.executor, settings.executor);
    assert_eq!(saved.supervisor, settings.supervisor);

    let start = |bridge: &mut Bridge, kind| {
        let started = bridge.call(Action::StartConversation {
            kind,
            spec: None,
            milestones: Vec::new(),
        });
        let Ok(Answer::Conversation { run_id }) = started else {
            panic!("no conversation: {started:?}");
        };
        run_id
    };
    let chat = start(&mut bridge, ConversationKind::Work);
    let (small, other) = (choice("small", None), choice("other", Some("low")));
    assert_eq!(ask(&mut bridge, &chat, "First"), Some(small.clone()));
    // One request calls a tool, and one answers.
    assert_eq!(asked(), [small.clone(), small.clone()]);

    let choose = |choice: &ModelChoice| Action::ChooseModel {
        run_id: chat.clone(),
        choice: choice.clone(),
    };
    for wrong in [choice(" ", None), choice("other", Some("lots"))] {
        assert!(bridge.call(choose(&wrong)).is_err());
    }
    assert_eq!(bridge.call(choose(&other)), Ok(Answer::Done));
    // The choice is known before anything is asked.
    bridge.wait(|event| {
        matches!(event, Event::Transcript { update } if update.model.as_ref() == Some(&other))
    });
    assert_eq!(ask(&mut bridge, &chat, "Second"), Some(other.clone()));
    assert_eq!(asked(), [other.clone(), other.clone()]);

    let spec = start(&mut bridge, ConversationKind::Spec);
    let big = choice("big", Some("high"));
    assert_eq!(ask(&mut bridge, &spec, "Greet"), Some(big.clone()));
    assert_eq!(asked(), [big]);

    // The choice was only for that conversation, which remembers it.
    let next = start(&mut bridge, ConversationKind::Work);
    assert_eq!(ask(&mut bridge, &next, "Third"), Some(small.clone()));
    assert_eq!(asked(), [small.clone(), small]);
    assert!(bridge.call(choose(&other)).is_err());
    // Its history comes before the answer.
    bridge.send(Action::OpenConversation { run_id: chat });
    bridge.wait(|event| {
        matches!(event, Event::Transcript { update } if update.model.as_ref() == Some(&other))
    });
    assert!(bridge.close());
}
