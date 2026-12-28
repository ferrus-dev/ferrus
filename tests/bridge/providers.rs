//! Several providers in one project, with a service played here.

use super::*;

/// Anthropic, with one model that says hello, or Copilot for a plan that may not choose, which picks the same
/// model. `note` learns what it is asked.
fn serve_claude(note: impl Fn(String, Value) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let (first, body) = request(&stream);
            let (kind, answer) = if first.starts_with("GET /models") {
                let models = json!({ "data": [{
                    "id": "claude-fixture", "model_picker_enabled": false, "auto": true,
                    "supported_endpoints": ["/responses", "/v1/messages"],
                    "capabilities": { "supports": { "tool_calls": true } },
                    "billing": { "token_prices": { "batch_size": 1000 } },
                }] });
                ("application/json", models.to_string())
            } else if first.starts_with("POST /auto") {
                let pick = json!({
                    "session_token": "fixture-session", "expires_at": 9_999_999_999_u64,
                    "selected_model": { "id": "claude-fixture" },
                });
                ("application/json", pick.to_string())
            } else if first.starts_with("GET ") {
                let models = json!({ "data": [{
                    "id": "claude-fixture", "display_name": "Claude Fixture", "max_tokens": 64000,
                    "capabilities": { "effort": { "low": { "supported": true } } },
                }] });
                ("application/json", models.to_string())
            } else {
                let events = [
                    json!({ "type": "message_start", "message": { "usage": { "input_tokens": 5, "output_tokens": 1 } } }),
                    json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
                    json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Hello from Claude." } }),
                    json!({ "type": "content_block_stop", "index": 0 }),
                    json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 4 } }),
                    json!({ "type": "message_stop" }),
                ];
                let event = |event: &Value| {
                    format!(
                        "event: {}\ndata: {event}\n\n",
                        event["type"].as_str().unwrap()
                    )
                };
                ("text/event-stream", events.iter().map(event).collect())
            };
            note(first, body);
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len()).unwrap();
        }
    });
    url
}

/// The next answer in the conversation, and the model that it has then.
fn ask(bridge: &mut Bridge, run_id: &str, text: &str) -> (String, Option<ModelChoice>) {
    let sent = bridge.call(Action::SendMessage {
        run_id: run_id.into(),
        input_id: text.into(),
        text: text.into(),
    });
    assert_eq!(sent, Ok(Answer::Done));
    loop {
        let event = bridge.wait(|event| matches!(event, Event::Transcript { .. }));
        if let Event::Transcript { update } = event
            && let Some(Entry::Assistant { text, .. }) = update.entries.last()
        {
            return (text.clone(), update.model);
        }
    }
}

#[test]
fn a_chat_goes_from_a_server_to_a_service_and_back() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let local = bridge.set_up(&setup(serve_model()));
    let (sender, asked) = mpsc::channel();
    let claude = Provider {
        kind: ProviderKind::Anthropic,
        base_url: serve_claude(move |first, body| {
            let _ = sender.send((first, body));
        }),
        ..Provider::default()
    };
    let refusal = bridge.save_provider(claude.clone(), KeyChange::Keep);
    assert_eq!(refusal, Err("Anthropic needs a key".into()));
    let key = KeyChange::Set(Secret("fixture-key".into()));
    let service = bridge.save_provider(claude, key).unwrap();
    let settings = bridge
        .models(Action::ListModels { provider: None })
        .unwrap();
    let models: Vec<_> = settings
        .providers
        .iter()
        .map(|own| &own.models[0])
        .collect();
    assert_eq!(models[0].id, "small");
    assert_eq!(models[0].levels, None);
    assert_eq!(models[1].name.as_deref(), Some("Claude Fixture"));
    assert_eq!(models[1].levels.as_deref().unwrap(), ["low"]);
    // What they listed is there before they are asked again.
    let kept = bridge.models(Action::ReadModels).unwrap();
    assert_eq!(kept.providers, settings.providers);

    let Ok(Answer::Conversation { run_id }) = bridge.call(Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        milestones: Vec::new(),
    }) else {
        panic!("no conversation");
    };
    let small = ModelChoice {
        provider: local.clone(),
        ..choice("small", None)
    };
    let hosted = ModelChoice {
        provider: service.clone(),
        ..choice("claude-fixture", Some("low"))
    };
    let (_, model) = ask(&mut bridge, &run_id, "First");
    assert_eq!(model.as_ref(), Some(&small));
    let choose = |choice: &ModelChoice| Action::ChooseModel {
        run_id: run_id.clone(),
        choice: choice.clone(),
    };
    let gone = ModelChoice {
        provider: "gone".into(),
        ..small.clone()
    };
    assert!(bridge.call(choose(&gone)).is_err());
    assert_eq!(bridge.call(choose(&hosted)), Ok(Answer::Done));
    let (text, model) = ask(&mut bridge, &run_id, "Second");
    assert_eq!((&*text, model), ("Hello from Claude.", Some(hosted)));
    let (first, body) = asked.try_iter().last().unwrap();
    assert!(first.starts_with("POST /v1/messages"), "{first}");
    assert_eq!(body["model"], "claude-fixture");
    assert_eq!(
        body["max_tokens"].as_u64().map(|most| most <= 64_000),
        Some(true)
    );
    // It has the whole conversation, with what the tools of the other model said.
    assert!(body["messages"].to_string().contains("tool_result"));
    assert_eq!(bridge.call(choose(&small)), Ok(Answer::Done));
    let (_, model) = ask(&mut bridge, &run_id, "Third");
    assert_eq!(model, Some(small));

    let remove = |id: &str| Action::RemoveProvider { id: id.into() };
    let refusal = bridge.models(remove(&local)).unwrap_err();
    assert!(refusal.starts_with("The Executor uses"), "{refusal}");
    assert_eq!(bridge.models(remove(&service)).unwrap().providers.len(), 1);
    assert!(bridge.close());

    // No file of the project says where its models are from, or has a key.
    let addresses = settings.providers.iter().map(|own| own.base_url.as_str());
    let secrets: Vec<_> = addresses.chain(["fixture-key"]).collect();
    let mut folders = vec![project.root.join(".ferrus")];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            files += 1;
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            for secret in &secrets {
                assert!(!text.contains(secret), "{secret} is in {}", path.display());
            }
        }
    }
    assert!(files > 3);
}

#[test]
fn copilot_picks_the_model_for_a_plan_that_may_not_choose() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let (sender, asked) = mpsc::channel();
    let copilot = Provider {
        kind: ProviderKind::GithubCopilot,
        base_url: serve_claude(move |first, body| {
            let _ = sender.send((first, body));
        }),
        ..Provider::default()
    };
    let key = KeyChange::Set(Secret("fixture-key".into()));
    let id = bridge.save_provider(copilot, key).unwrap();
    let settings = bridge
        .models(Action::ListModels { provider: None })
        .unwrap();
    let models: Vec<_> = settings.providers[0]
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(models, ["auto"]);
    let auto = ModelChoice {
        provider: id,
        ..choice("auto", None)
    };
    let roles = Roles {
        executor: auto.clone(),
        ..Roles::default()
    };
    bridge.models(Action::SaveRoles { roles }).unwrap();
    let Ok(Answer::Conversation { run_id }) = bridge.call(Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        milestones: Vec::new(),
    }) else {
        panic!("no conversation");
    };
    for text in ["First", "Second"] {
        let (answer, model) = ask(&mut bridge, &run_id, text);
        assert_eq!(
            (&*answer, model),
            ("Hello from Claude.", Some(auto.clone()))
        );
    }
    let asked: Vec<_> = asked.try_iter().collect();
    let paths: Vec<_> = asked
        .iter()
        .filter_map(|(first, _)| first.split_whitespace().nth(1))
        .collect();
    // It picks once for the conversation.
    assert_eq!(paths, ["/models", "/auto", "/v1/messages", "/v1/messages"]);
    assert_eq!(asked[1].1["prompt"], "First");
    assert_eq!(asked[2].1["model"], "claude-fixture");
    assert!(bridge.close());
}

#[test]
fn a_project_has_the_server_of_the_user_until_it_has_its_own() {
    let project = Project::new();
    let url = serve_model();
    let settings = project.settings.parent().unwrap();
    fs::create_dir_all(settings).unwrap();
    let text = format!("base_url = {url:?}\nmodel = 'small'\nsession_minutes = 5\n");
    fs::write(&project.settings, &text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(settings, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&project.settings, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let sealed = project.root.join(".ferrus/data/models.sealed");
    let mut bridge = Bridge::open(&project);
    let own = bridge
        .models(Action::ListModels { provider: None })
        .unwrap();
    assert!(own.is_ready() && !own.saved && !sealed.exists());
    assert_eq!(own.providers[0].models[0].id, "small");
    let Ok(Answer::Conversation { run_id }) = bridge.call(Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        milestones: Vec::new(),
    }) else {
        panic!("no conversation");
    };
    let (_, model) = ask(&mut bridge, &run_id, "First");
    assert_eq!(model, Some(choice("small", None)));
    let other = ModelChoice {
        provider: "another".into(),
        ..choice("other", None)
    };
    let choose = |choice: &ModelChoice| Action::ChooseModel {
        run_id: run_id.clone(),
        choice: choice.clone(),
    };
    let refusal = bridge.call(choose(&other)).unwrap_err();
    assert!(refusal.contains("start a new chat"), "{refusal}");

    // Any change makes the settings the project's own, and leaves those of the user alone.
    let roles = Roles {
        session_minutes: Some(9),
        ..own.roles.clone()
    };
    let saved = bridge.models(Action::SaveRoles { roles }).unwrap();
    assert!(saved.saved && sealed.exists());
    assert_eq!(saved.providers, {
        let mut providers = own.providers;
        providers[0].models.clear();
        providers
    });
    assert_eq!(fs::read_to_string(&project.settings).unwrap(), text);
    // The chat goes on, but it does not know other providers.
    let (_, model) = ask(&mut bridge, &run_id, "Second");
    assert_eq!(model, Some(choice("small", None)));
    let refusal = bridge.call(choose(&other)).unwrap_err();
    assert!(refusal.contains("start a new chat"), "{refusal}");
    assert_eq!(bridge.call(choose(&saved.roles.executor)), Ok(Answer::Done));
    assert!(bridge.close());
}

#[test]
fn a_build_that_github_does_not_know_says_so() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let finish = Action::FinishSignIn {
        provider: Provider::default(),
    };
    let refusal = bridge.call(finish).unwrap_err();
    assert!(refusal.contains("Start the sign-in first"), "{refusal}");
    let refusal = bridge.call(Action::StartSignIn).unwrap_err();
    assert!(refusal.contains("Use a token"), "{refusal}");
    assert_eq!(bridge.call(Action::StopSignIn), Ok(Answer::Done));
    assert!(bridge.close());
}
