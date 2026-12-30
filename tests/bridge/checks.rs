//! The checks of a project: edited, proposed by the model, and run by the user.

use super::*;

const RUST: &str = "# Rust checks\n[checks]\ncommands = [\"cargo test\"]\n";

fn toml(answer: Result<Answer, String>) -> String {
    match answer {
        Ok(Answer::Checks { toml }) => toml,
        other => panic!("{other:?}"),
    }
}

fn save(bridge: &mut Bridge, command: &str) {
    let toml = format!("[checks]\ncommands = ['{command}']\n");
    bridge.call(Action::SaveChecks { toml }).unwrap();
}

/// Wait for a run that ended like this. The one before it ended in the other way.
fn report(bridge: &mut Bridge, passed: bool) -> String {
    let result = |state: &ProjectState| {
        let run = state.check_run.as_ref();
        run.and_then(|run| run.result.clone())
    };
    bridge.until(|state| result(state).is_some_and(|result| result.passed == passed));
    result(&bridge.state).unwrap().report
}

/// What the server of `scripted` says when it does not answer.
pub(super) const REFUSAL: &str = "The fixture has no more words";

/// A server that answers with these, in this order, and notes what it was asked.
pub(super) fn scripted(answers: Vec<Result<&'static str, u16>>) -> (String, mpsc::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (asked, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for (answer, stream) in answers.into_iter().zip(listener.incoming()) {
            let mut stream = stream.unwrap();
            asked.send(request(&stream).1).unwrap();
            match answer {
                Ok(text) => stream_answer(&mut stream, &json!({ "content": text })),
                Err(status) => {
                    let body = json!({ "error": { "message": REFUSAL } }).to_string();
                    let length = body.len();
                    write!(
                        stream,
                        "HTTP/1.1 {status} No\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                    )
                    .unwrap();
                }
            }
        }
    });
    (url, requests)
}

#[test]
fn checks_are_edited_in_their_place_and_run_in_the_files_of_the_user() {
    let project = Project::new();
    let file = project.root.join("ferrus.toml");
    let before = fs::read_to_string(&file).unwrap();
    let mut bridge = Bridge::open(&project);
    let own = "[checks]\ncommands = ['echo ok']\n";
    assert_eq!(toml(bridge.call(Action::ReadChecks)), own);

    for (text, reason) in [
        ("# Rust checks", "only comments"),
        ("[checks]\ncommands = [", "TOML parse error"),
        (
            "[checks]\ncommands = []\n[limits]\n",
            "does not belong here",
        ),
    ] {
        let toml = text.into();
        let refusal = bridge.call(Action::SaveChecks { toml }).unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), before);

    let command = Action::SaveChecks {
        toml: String::new(),
    };
    assert_eq!(toml(bridge.call(command)), "[checks]\ncommands = []\n");
    bridge.until(|state| !state.has_checks);
    let refusal = bridge.call(Action::RunChecks).unwrap_err();
    assert!(refusal.contains("no checks"), "{refusal}");

    let command = Action::SaveChecks { toml: RUST.into() };
    assert_eq!(toml(bridge.call(command)), RUST);
    bridge.until(|state| state.has_checks);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(own, RUST)
    );

    save(&mut bridge, &shell("echo looked; test -f ready.txt"));
    bridge.call(Action::RunChecks).unwrap();
    let failure = report(&mut bridge, false);
    assert!(failure.contains("looked"), "{failure}");
    fs::write(project.root.join("ready.txt"), "").unwrap();
    bridge.call(Action::RunChecks).unwrap();
    assert_eq!(report(&mut bridge, true), "All checks passed.");

    save(&mut bridge, &shell("sleep 25; touch late.txt"));
    bridge.call(Action::RunChecks).unwrap();
    let running = |state: &ProjectState| {
        let run = state.check_run.as_ref();
        run.is_some_and(|run| run.result.is_none())
    };
    bridge.until(running);
    assert!(bridge.call(Action::RunChecks).is_err());
    let began = Instant::now();
    bridge.call(Action::StopChecks).unwrap();
    bridge.until(|state| state.check_run.is_none());
    assert!(began.elapsed() < Duration::from_secs(10));

    // Closing the project does not wait for the commands either.
    bridge.call(Action::RunChecks).unwrap();
    assert!(bridge.close());
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[test]
fn the_model_proposes_checks_without_thinking_and_saves_nothing() {
    let project = Project::new();
    fs::write(project.root.join("go.mod"), "module example.com/app\n").unwrap();
    let before = fs::read_to_string(project.root.join("ferrus.toml")).unwrap();
    let go = "```toml\n# Go\n[checks]\ncommands = [\"go vet ./...\"]\n```";
    let (url, requests) = scripted(vec![
        Ok(go),
        // This server has no way to turn thinking off, and its model needs a second try.
        Err(400),
        Ok("Use `cargo test`."),
        Ok(RUST),
        Err(401),
    ]);
    let mut bridge = Bridge::open(&project);
    let ask = |toml: &str| Action::SuggestChecks { toml: toml.into() };
    let refusal = bridge.call(ask("")).unwrap_err();
    assert!(refusal.contains("Settings"), "{refusal}");

    let roles = Roles {
        executor: choice("small", Some("high")),
        supervisor: Some(choice("large", Some("low"))),
        ..Roles::default()
    };
    bridge.set_up(&Setup {
        base_url: url,
        roles,
    });
    let proposed = toml(bridge.call(ask("[checks]\ncommands = []\n")));
    assert_eq!(proposed, "# Go\n[checks]\ncommands = [\"go vet ./...\"]\n");
    let asked = requests.recv().unwrap();
    assert_eq!(asked["model"], "large");
    assert_eq!(asked["reasoning_effort"], "none");
    assert!(asked["tools"].is_null());
    assert!(asked["messages"].to_string().contains("example.com/app"));

    assert_eq!(toml(bridge.call(ask("# Rust checks"))), RUST);
    let asked: Vec<_> = (0..3).map(|_| requests.recv().unwrap()).collect();
    assert!(asked[0]["messages"].to_string().contains("# Rust checks"));
    assert_eq!(asked[0]["reasoning_effort"], "none");
    assert_eq!(asked[1]["reasoning_effort"], "low");
    assert!(asked[2]["messages"].to_string().contains("was refused"));

    let refusal = bridge.call(ask("")).unwrap_err();
    assert!(refusal.contains("API key"), "{refusal}");
    assert!(refusal.contains(REFUSAL), "{refusal}");
    let after = fs::read_to_string(project.root.join("ferrus.toml")).unwrap();
    assert_eq!(after, before);
    assert!(bridge.close());
}

#[test]
fn failed_checks_are_corrected_before_other_work_and_run_again() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    save(&mut bridge, &shell("grep -q ready state.txt"));
    bridge.set_up(&setup(serve_model()));
    let refusal = bridge.call(Action::FixChecks { spec: None }).unwrap_err();
    assert!(refusal.contains("did not fail"), "{refusal}");

    fs::write(project.root.join("state.txt"), "broken\n").unwrap();
    bridge.call(Action::RunChecks).unwrap();
    report(&mut bridge, false);
    let refusal = bridge.call(Action::FixChecks { spec: None }).unwrap_err();
    assert!(refusal.contains("Git repository"), "{refusal}");
    bridge.call(Action::InitGit).unwrap();
    let description = "# Make a file".into();
    bridge.call(Action::EnqueueTask { description }).unwrap();
    // What is refused does not turn the queue on.
    bridge.until(|state| state.tasks.len() == 1);
    assert!(!bridge.state.queue_running);
    let spec = Some("docs/specs/any.md".to_owned());
    bridge
        .call(Action::FixChecks { spec: spec.clone() })
        .unwrap();
    assert!(bridge.call(Action::FixChecks { spec: None }).is_err());
    let fixing = |state: &ProjectState| {
        let run = state.check_run.as_ref();
        run.is_some_and(|run| run.fix_task.as_deref() == Some("t-002"))
    };
    bridge.until(|state| fixing(state) && state.queue_running);

    assert_eq!(report(&mut bridge, true), "All checks passed.");
    assert_eq!(bridge.state.check_run.as_ref().unwrap().fix_task, None);
    let text = fs::read_to_string(project.root.join("state.txt")).unwrap();
    assert_eq!(text.trim(), "ready");
    let first = bridge.state.runs.last().unwrap();
    assert_eq!(first.task_id, "t-002", "{:#?}", bridge.state.runs);
    let task = bridge.state.tasks.iter().find(|task| task.id == "t-002");
    assert_eq!(task.unwrap().spec_path, spec);
    // The queue goes on with what was there before.
    bridge.until(|state| state.tasks.iter().all(|task| task.status == "complete"));
    assert!(bridge.close());
}
