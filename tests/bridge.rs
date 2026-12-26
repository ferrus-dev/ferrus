//! The desktop backend as a real process: JSON lines, SQLite, and a scripted model server.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
#![cfg(feature = "bridge")]

use ferrus::bridge::{
    Activity, Answer, Command as Action, Entry, Event, ProjectState, Provider, Request, VERSION,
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
    let saved = bridge.call(Action::SaveProvider { provider });
    assert!(matches!(saved, Ok(Answer::Provider { provider }) if provider.configured));
    assert_eq!(
        bridge.call(Action::ListModels { base_url: None }),
        Ok(Answer::Models {
            models: vec!["small".into()]
        })
    );

    let Ok(Answer::Conversation { run_id }) =
        bridge.call(Action::StartConversation { model: None })
    else {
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
    let Ok(Answer::Conversation { run_id: next }) =
        bridge.call(Action::StartConversation { model: None })
    else {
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
fn a_malformed_request_ends_the_bridge() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    writeln!(bridge.child.stdin.as_mut().unwrap(), "{{\"id\":1}}").unwrap();
    assert!(!bridge.close());
}
