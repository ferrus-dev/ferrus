//! The desktop backend as a real process: JSON lines, SQLite, and a scripted model server.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
#![cfg(feature = "bridge")]

use ferrus::bridge::{
    Activity, Answer, Command as Action, ConversationKind, DraftOutcome, Entry, Event, KeyChange,
    ProjectState, Provider, Request, SPEC_BYTES, Secret, VERSION,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(30);

struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
    settings: PathBuf,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let data = root.join(".ferrus/data");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(root.join(".ferrus/tasks")).unwrap();
        let write = |path: PathBuf, value: Value| {
            fs::write(path, toml::to_string(&value).unwrap()).unwrap();
        };
        write(
            root.join(".ferrus/project.toml"),
            json!({"project_id":"bridge", "name":"test", "data_dir":data}),
        );
        write(
            data.join("project.toml"),
            json!({"id":"bridge", "name":"test", "workspace_dir":root, "ferrus_dir":root.join(".ferrus"), "created_at":"2026-09-19T00:00:00Z", "last_opened_at":"2026-09-19T00:00:00Z", "version":1}),
        );
        fs::write(
            root.join("ferrus.toml"),
            "[checks]\ncommands = ['echo ok']\n[limits]\nmax_check_retries = 3\nmax_review_cycles = 3\nmax_feedback_lines = 30\nwait_timeout_secs = 1\n",
        )
        .unwrap();
        Self {
            _dir: dir,
            settings: root.join("settings/nano.toml"),
            root,
        }
    }
}

struct Bridge {
    child: Child,
    events: mpsc::Receiver<Event>,
    next_id: u64,
    state: ProjectState,
}

impl Bridge {
    fn open(project: &Project) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ferrus"))
            .arg("bridge")
            .current_dir(&project.root)
            .env("FERRUS_NANO_CONFIG", &project.settings)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines() {
                let event = serde_json::from_str(&line.unwrap()).unwrap();
                if sender.send(event).is_err() {
                    break;
                }
            }
        });
        let mut bridge = Self {
            child,
            events,
            next_id: 0,
            state: ProjectState::default(),
        };
        let hello = bridge.wait(|event| matches!(event, Event::Hello { .. }));
        assert!(matches!(hello, Event::Hello { protocol, .. } if protocol == VERSION));
        bridge.wait(|event| matches!(event, Event::Project { .. }));
        bridge
    }

    fn wait(&mut self, accept: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let event = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("no such event");
            if let Event::Project { state } = &event {
                self.state = state.clone();
            }
            if accept(&event) {
                return event;
            }
        }
    }

    /// Wait for a state. It may have come already, while something else was awaited.
    fn until(&mut self, accept: impl Fn(&ProjectState) -> bool) {
        while !accept(&self.state) {
            self.wait(|event| matches!(event, Event::Project { .. }));
        }
    }

    fn call(&mut self, command: Action) -> Result<Answer, String> {
        self.next_id += 1;
        let id = self.next_id;
        let line = serde_json::to_string(&Request { id, command }).unwrap();
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
        match self.wait(|event| matches!(event, Event::Reply { id: reply, .. } if *reply == id)) {
            Event::Reply { result, .. } => result,
            _ => unreachable!(),
        }
    }

    fn close(mut self) -> bool {
        drop(self.child.stdin.take());
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.success();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn request(stream: &TcpStream) -> (String, Value) {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (first, serde_json::from_slice(&body).unwrap_or_default())
}

/// Plays the model of a specification session: a question, a draft, and a changed draft.
fn specification(body: &Value) -> Option<Value> {
    let tools = body["tools"].as_array()?;
    if !tools
        .iter()
        .any(|tool| tool["function"]["name"] == "create_spec")
    {
        return None;
    }

    assert!(tools.iter().all(|tool| tool["function"]["name"] != "exec"));
    let message = body["messages"]
        .as_array()?
        .iter()
        .rfind(|message| message["role"] == "user")?["content"]
        .to_string();
    let draft = |title: &str| {
        let markdown = format!(
            "# {title}\n\n## Milestones\n\n- [ ] #1.0 Greet\n  - ID: m1.0\n  - Depends on: none\n"
        );
        let arguments = json!({ "markdown": markdown }).to_string();
        json!({"tool_calls":[{"index":0, "id":title, "type":"function", "function":{"name":"create_spec", "arguments":arguments}}]})
    };
    Some(if message.contains("Shorter") {
        draft("Hi")
    } else if message.contains("English") {
        draft("Greeting")
    } else {
        json!({"content":"In which language?"})
    })
}

/// Plays the model of an archive session, which has the Outcome ready at once.
fn outcome(body: &Value) -> Option<Value> {
    let tools = body["tools"].as_array()?;
    tools
        .iter()
        .find(|tool| tool["function"]["name"] == "archive_spec")?;
    let start = body["messages"].to_string();
    assert!(start.contains("Spec path: docs/specs/done.md") && start.contains("t-001"));
    let input = json!({"spec_path":"docs/specs/done.md", "outcome":"## Outcome\n\nIt greets."});
    let arguments = json!({ "input": input }).to_string();
    Some(
        json!({"tool_calls":[{"index":0, "id":"outcome", "type":"function", "function":{"name":"archive_spec", "arguments":arguments}}]}),
    )
}

fn stream_answer(stream: &mut TcpStream, delta: &Value) {
    let finish = if delta["content"].is_null() {
        "tool_calls"
    } else {
        "stop"
    };
    let chunk = json!({"choices":[{"index":0, "delta":delta, "finish_reason":finish}]});
    let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

/// Lists one model, and answers each message by reading a file and then in words.
fn serve_model() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let (first, body) = request(&stream);
            let (kind, body) = if first.starts_with("GET /v1/models") {
                let models = json!({"data":[{"id":"small"},{"id":"text-embedding"}]});
                ("application/json", models.to_string())
            } else {
                if let Some(answer) = specification(&body).or_else(|| outcome(&body)) {
                    stream_answer(&mut stream, &answer);
                    continue;
                }

                let answered = body["messages"]
                    .as_array()
                    .unwrap()
                    .last()
                    .is_some_and(|message| message["role"] == "tool");
                let delta = if answered {
                    json!({"content":"It holds the checks."})
                } else {
                    json!({"tool_calls":[{"index":0, "id":"one", "type":"function", "function":{"name":"read_file", "arguments":"{\"path\":\"ferrus.toml\"}"}}]})
                };
                let finish = if answered { "stop" } else { "tool_calls" };
                let chunk = json!({"choices":[{"index":0, "delta":delta, "finish_reason":finish}]});
                (
                    "text/event-stream",
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                )
            };
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    url
}

#[test]
fn opening_a_project_starts_nothing_and_the_queue_waits_for_the_graph() {
    let project = Project::new();
    let before = fs::read_to_string(project.root.join("ferrus.toml")).unwrap();
    let mut bridge = Bridge::open(&project);
    assert!(!bridge.state.queue_running && !bridge.state.graph_enabled);
    assert!(bridge.state.runs.is_empty() && bridge.state.conversations.is_empty());

    let task = Action::EnqueueTask {
        description: "# Say hello\n\nPrint it.".into(),
    };
    assert_eq!(bridge.call(task), Ok(Answer::Done));
    bridge.wait(|event| matches!(event, Event::Project { state } if state.tasks.len() == 1));
    assert_eq!(bridge.state.tasks[0].title, "Say hello");
    assert_eq!(bridge.state.tasks[0].status, "pending");

    let start = Action::SetQueue {
        running: true,
        model: None,
    };
    let refusal = bridge.call(start.clone()).unwrap_err();
    assert!(refusal.contains("repository graph"), "{refusal}");
    assert_eq!(
        fs::read_to_string(project.root.join("ferrus.toml")).unwrap(),
        before
    );

    assert_eq!(bridge.call(Action::EnableGraph), Ok(Answer::Done));
    bridge.wait(|event| matches!(event, Event::Project { state } if state.graph_enabled));
    let refusal = bridge.call(start).unwrap_err();
    assert!(refusal.contains("model provider"), "{refusal}");
    assert!(bridge.close());
}

#[test]
fn a_conversation_runs_from_settings_to_history() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let provider = Provider {
        base_url: serve_model(),
        model: "small".into(),
        ..Provider::default()
    };
    let saved = bridge.call(Action::SaveProvider {
        provider,
        key: KeyChange::Keep,
    });
    assert!(matches!(saved, Ok(Answer::Provider { provider }) if provider.configured));
    assert_eq!(
        bridge.call(Action::ListModels {
            base_url: None,
            key: None,
        }),
        Ok(Answer::Models {
            models: vec!["small".into()]
        })
    );

    let Ok(Answer::Conversation { run_id }) = bridge.call(Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        model: None,
    }) else {
        panic!("no conversation");
    };
    let message = |id: &str, text: String| Action::SendMessage {
        run_id: run_id.clone(),
        input_id: id.into(),
        text,
    };
    assert!(bridge.call(message("long", "x".repeat(64 * 1024))).is_err());
    let sent = bridge.call(message("first", "What is in ferrus.toml?".into()));
    assert_eq!(sent, Ok(Answer::Done));

    let mut entries = Vec::new();
    while !matches!(entries.last(), Some(Entry::Assistant { .. })) {
        let event = bridge.wait(|event| matches!(event, Event::Transcript { .. }));
        if let Event::Transcript { update } = event {
            assert!(update.live, "{update:?}");
            entries.extend(update.entries);
        }
    }
    assert!(matches!(&entries[0], Entry::User { text } if text.starts_with("What")));
    assert!(matches!(&entries[1], Entry::ToolCall { name, .. } if name == "read_file"));
    assert!(
        matches!(&entries[2], Entry::ToolResult { failed: false, text, .. } if text.contains("[checks]"))
    );
    assert_eq!(entries.len(), 4);

    // The next conversation takes the place of this one.
    let Ok(Answer::Conversation { run_id: next }) = bridge.call(Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        model: None,
    }) else {
        panic!("no second conversation");
    };
    assert_ne!(next, run_id);
    let cancel = Action::CancelConversation { run_id: next };
    assert_eq!(bridge.call(cancel), Ok(Answer::Done));
    bridge.wait(|event| {
        matches!(event, Event::Transcript { update } if matches!(update.activity, Activity::Ended { .. }))
    });
    assert!(bridge.call(message("late", "More".into())).is_err());
    assert!(bridge.close());

    // Another window finds the same conversation, whole and read-only.
    let mut bridge = Bridge::open(&project);
    let past = bridge.state.conversations[0].clone();
    assert_eq!((past.run_id.as_str(), past.live), (run_id.as_str(), false));
    assert_eq!(past.title.as_deref(), Some("What is in ferrus.toml?"));
    let open = Action::OpenConversation { run_id };
    writeln!(
        bridge.child.stdin.as_mut().unwrap(),
        "{}",
        serde_json::to_string(&Request {
            id: 9,
            command: open
        })
        .unwrap()
    )
    .unwrap();
    let event = bridge.wait(|event| matches!(event, Event::Transcript { .. }));
    assert!(
        matches!(event, Event::Transcript { update } if update.reset && update.entries == entries && !update.live)
    );
    assert!(bridge.close());
}

#[test]
fn a_key_opens_its_server_and_is_never_read_back() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let lines = BufReader::new(&stream).lines().map(Result::unwrap);
            let head: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
            let known = head
                .iter()
                .any(|line| line.eq_ignore_ascii_case("authorization: bearer fixture-key"));
            let (status, body) = if known {
                ("200 OK", r#"{"data":[{"id":"hosted"}]}"#)
            } else {
                ("401 Unauthorized", "{}")
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let list = |key: Option<&str>| Action::ListModels {
        base_url: Some(base_url.clone()),
        key: key.map(|key| Secret(key.into())),
    };
    let models = Ok(Answer::Models {
        models: vec!["hosted".into()],
    });
    let refusal = bridge.call(list(None)).unwrap_err();
    assert!(refusal.contains("asks for an API key"), "{refusal}");
    let refusal = bridge.call(list(Some("wrong-key"))).unwrap_err();
    assert!(refusal.contains("did not accept"), "{refusal}");
    assert!(!refusal.contains("wrong-key"));
    assert_eq!(bridge.call(list(Some("fixture-key"))), models);

    let mut save = |base_url: &str, key| {
        let provider = Provider {
            base_url: base_url.into(),
            model: "hosted".into(),
            ..Provider::default()
        };
        let saved = bridge.call(Action::SaveProvider { provider, key });
        let saved = serde_json::to_string(&saved.unwrap()).unwrap();
        assert!(!saved.contains("fixture-key"));
        (saved.contains(r#""has_key":true"#), bridge.call(list(None)))
    };
    let key = KeyChange::Set(Secret("fixture-key".into()));
    assert_eq!(save(&base_url, key), (true, models.clone()));
    assert_eq!(save(&base_url, KeyChange::Keep), (true, models));
    let (has_key, listed) = save("https://elsewhere.example/v1", KeyChange::Keep);
    assert!(!has_key && listed.is_err());
    assert!(bridge.close());
}

/// Collect the transcript until the session does `activity`.
fn until(bridge: &mut Bridge, entries: &mut Vec<Entry>, accept: impl Fn(&Activity) -> bool) {
    loop {
        let event = bridge.wait(|event| matches!(event, Event::Transcript { .. }));
        if let Event::Transcript { update } = event {
            entries.extend(update.entries);
            if accept(&update.activity) {
                return;
            }
        }
    }
}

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
            Entry::Draft { id, text } => Some((id.clone(), text.clone())),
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
    let Some(Entry::Draft { id, text }) = entries.last().cloned() else {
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

#[test]
fn a_malformed_request_ends_the_bridge() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    writeln!(bridge.child.stdin.as_mut().unwrap(), "{{\"id\":1}}").unwrap();
    assert!(!bridge.close());
}
