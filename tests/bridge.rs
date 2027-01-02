//! The desktop backend as a real process: JSON lines, SQLite, and a scripted model server.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
#![cfg(feature = "bridge")]

use ferrus::bridge::{
    Activity, Answer, Author, Command as Action, Comment, CommentReply, ConversationKind,
    DraftOutcome, Entry, Event, GraphSwitch, KeyChange, Limit, Line, ModelChoice, ModelSettings,
    Origin, ProjectState, Provider, ProviderKind, Request, ReviewDetails, Roles, SPEC_BYTES,
    Secret, Sent, SpecDetails, Subject, TaskDetails, UsageOf, UsageReport, UsageSource, UsedBy,
    UsedPart, VERSION,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, PoisonError, mpsc},
    time::{Duration, Instant},
};

const GRAPH_ON: Action = Action::SetGraph {
    switch: GraphSwitch::Enabled,
    on: true,
};

/// Windows takes much longer to start a process.
const PATIENCE: Duration = Duration::from_secs(if cfg!(windows) { 120 } else { 30 });

struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
    settings: PathBuf,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = real(dir.path());
        // What `ferrus init` writes.
        fs::write(root.join(".gitignore"), ".ferrus/\n").unwrap();
        register(&root, &root.join(".ferrus/data"), "bridge");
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

/// A folder without links, and in the form that Git lists it in. The long form of Windows is not for Git.
fn real(folder: &Path) -> PathBuf {
    let path = folder.canonicalize().unwrap();
    match cfg!(windows) {
        true => {
            let path = path.to_str().unwrap();
            path.trim_start_matches(r"\\?\").replace('\\', "/").into()
        }
        false => path,
    }
}

/// What a file says. Git for Windows ends the lines in its own way, unless the user has set it up otherwise.
fn text_of(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

/// The command for a script of a POSIX shell. Windows has that shell with Git, but `cmd` would read the script first
/// and take some of its signs for its own. So it only gets the name of a file.
fn shell(script: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};

    if !cfg!(windows) {
        return script.to_owned();
    }
    let mut hasher = DefaultHasher::new();
    script.hash(&mut hasher);
    let folder = env!("CARGO_TARGET_TMPDIR").replace('\\', "/");
    let path = format!("{folder}/{:x}.sh", hasher.finish());
    if !Path::new(&path).exists() {
        let mut new = tempfile::NamedTempFile::new_in(&folder).unwrap();
        new.write_all(script.as_bytes()).unwrap();
        // Another test may have been faster with the same one.
        let _ = new.persist_noclobber(&path);
    }
    format!("sh {path}")
}

/// Have a folder as a project, with its data there.
fn register(root: &Path, data: &Path, id: &str) {
    fs::create_dir_all(data).unwrap();
    fs::create_dir_all(root.join(".ferrus/tasks")).unwrap();
    let write = |path: PathBuf, value: Value| {
        fs::write(path, toml::to_string(&value).unwrap()).unwrap();
    };
    write(
        root.join(".ferrus/project.toml"),
        json!({"project_id":id, "name":"test", "data_dir":data}),
    );
    write(
        data.join("project.toml"),
        json!({"id":id, "name":"test", "workspace_dir":root, "ferrus_dir":root.join(".ferrus"), "created_at":"2026-09-19T00:00:00Z", "last_opened_at":"2026-09-19T00:00:00Z", "version":1}),
    );
}

struct Bridge {
    child: Child,
    events: mpsc::Receiver<Event>,
    /// What came while an answer or a state was awaited. Which of them is first depends on the computer.
    early: VecDeque<Event>,
    next_id: u64,
    state: ProjectState,
}

impl Bridge {
    fn open(project: &Project) -> Self {
        Self::start(project, None)
    }

    /// With another variable in the environment, such as `PATH`.
    fn start(project: &Project, variable: Option<(&str, &std::ffi::OsStr)>) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ferrus"))
            .arg("bridge")
            .current_dir(&project.root)
            .env("FERRUS_NANO_CONFIG", &project.settings)
            // The Keychain of whoever runs the tests is not theirs to use.
            .env(
                "FERRUS_VAULT_KEY_FILE",
                project.root.join("settings/vault.key"),
            )
            .env("FERRUS_GITHUB_CLIENT_ID", "")
            .envs(variable)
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
            early: VecDeque::new(),
            next_id: 0,
            state: ProjectState::default(),
        };
        let hello = bridge.wait(|event| matches!(event, Event::Hello { .. }));
        assert!(matches!(hello, Event::Hello { protocol, .. } if protocol == VERSION));
        bridge.wait(|event| matches!(event, Event::Project { .. }));
        bridge
    }

    fn models(&mut self, action: Action) -> Result<ModelSettings, String> {
        match self.call(action)? {
            Answer::Models { settings } => Ok(*settings),
            other => panic!("{other:?}"),
        }
    }

    /// Save a provider, and return its ID.
    fn save_provider(&mut self, provider: Provider, key: KeyChange) -> Result<String, String> {
        let id = provider.id.clone();
        let settings = self.models(Action::SaveProvider { provider, key })?;
        let saved = settings.providers.last().unwrap().id.clone();
        Ok(if id.is_empty() { saved } else { id })
    }

    /// Add this server, and let the roles use it. The result is its ID.
    fn set_up(&mut self, setup: &Setup) -> String {
        let provider = Provider {
            base_url: setup.base_url.clone(),
            ..Provider::default()
        };
        let id = self.save_provider(provider, KeyChange::Keep).unwrap();
        let mut roles = setup.roles.clone();
        for choice in [Some(&mut roles.executor), roles.supervisor.as_mut()] {
            choice.into_iter().for_each(|own| own.provider = id.clone());
        }
        let saved = self.models(Action::SaveRoles {
            roles: roles.clone(),
        });
        assert_eq!(saved.unwrap().roles, roles);
        id
    }

    /// The next event, whatever it is.
    fn next(&mut self, deadline: Instant) -> Event {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(event) = self.events.recv_timeout(left) else {
            panic!("no such event in {:#?}", self.state);
        };
        if let Event::Project { state } = &event {
            self.state = state.clone();
        }
        if let Event::Notice { text, .. } = &event {
            // Shown when the test fails.
            println!("{text}");
        }
        event
    }

    /// Wait for an event, and leave out those before it.
    fn wait(&mut self, accept: impl Fn(&Event) -> bool) -> Event {
        while let Some(event) = self.early.pop_front() {
            if accept(&event) {
                return event;
            }
        }

        let deadline = Instant::now() + PATIENCE;
        loop {
            let event = self.next(deadline);
            if accept(&event) {
                return event;
            }
        }
    }

    /// Wait for a state. It may have come already, while something else was awaited.
    fn until(&mut self, accept: impl Fn(&ProjectState) -> bool) {
        while !accept(&self.state) {
            let event = self.next(Instant::now() + PATIENCE);
            self.early.push_back(event);
        }
    }

    fn send(&mut self, command: Action) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let line = serde_json::to_string(&Request { id, command }).unwrap();
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
        id
    }

    fn call(&mut self, command: Action) -> Result<Answer, String> {
        let id = self.send(command);
        self.answer(id)
    }

    /// Wait for the answer to a request that was sent.
    fn answer(&mut self, id: u64) -> Result<Answer, String> {
        let is_reply =
            |event: &Event| matches!(event, Event::Reply { id: reply, .. } if *reply == id);
        let deadline = Instant::now() + PATIENCE;
        loop {
            let early = self.early.iter().position(is_reply);
            let early = early.and_then(|at| self.early.remove(at));
            if let Some(Event::Reply { result, .. }) = early {
                return result;
            }
            let event = self.next(deadline);
            self.early.push_back(event);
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

/// What a server is asked. Its headers are in lower case.
struct Asked {
    first: String,
    headers: String,
    body: Value,
}

/// What it answers.
struct Reply {
    status: u16,
    kind: &'static str,
    body: String,
}

impl Reply {
    fn json(status: u16, body: impl ToString) -> Self {
        Self {
            status,
            kind: "application/json",
            body: body.to_string(),
        }
    }

    fn events(body: String) -> Self {
        Self {
            status: 200,
            kind: "text/event-stream",
            body,
        }
    }
}

/// Read what a server is asked. `None` when whoever asked has gone, as a session that was stopped does.
fn request(stream: &TcpStream) -> Option<Asked> {
    let mut lines = BufReader::new(stream);
    let mut line = || {
        let mut line = String::new();
        // At the end nothing comes, again and again.
        let is_line = lines.read_line(&mut line).is_ok_and(|bytes| bytes > 0);
        is_line.then_some(line)
    };
    let first = line()?;
    let mut headers = String::new();
    while let Some(header) = Some(line()?).filter(|header| header != "\r\n") {
        headers.push_str(&header.to_lowercase());
    }
    let mut lengths = headers.lines();
    let length = lengths.find_map(|header| header.strip_prefix("content-length:"));
    let mut body = vec![0; length.map_or(0, |length| length.trim().parse().unwrap())];
    lines.read_exact(&mut body).ok()?;
    Some(Asked {
        first,
        headers,
        body: serde_json::from_slice(&body).unwrap_or_default(),
    })
}

/// Play a server, and return its address. It answers one question at a time, but a connection that says nothing, or
/// that closes too early, does not keep it from the others.
fn serve(answer: impl FnMut(Asked) -> Reply + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(Mutex::new(answer));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let answer = answer.clone();
            std::thread::spawn(move || {
                let Some(asked) = request(&stream) else {
                    return;
                };
                let reply = answer.lock().unwrap_or_else(PoisonError::into_inner)(asked);
                let Reply { status, kind, body } = reply;
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Fixture\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    address
}

/// A session that is stopped closes its connection at any point, and a client may open one ahead that it never uses.
#[test]
fn a_server_of_the_tests_outlives_whoever_does_not_ask() {
    let address = serve(|asked| {
        assert_eq!(asked.body["n"], 1, "a wrong question");
        Reply::json(200, "{}")
    });
    let address = address.trim_start_matches("http://");
    let ask = |text: &str| {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        stream
    };
    let post = |body: &str| {
        let length = body.len();
        ask(&format!(
            "POST / HTTP/1.1\r\nContent-Length: {length}\r\n\r\n{body}"
        ))
    };
    let _silent = ask("");
    drop(ask(""));
    drop(ask("POST / HTTP/1.1\r\nContent-Le"));
    drop(ask("POST / HTTP/1.1\r\nContent-Length: 90\r\n\r\n{"));
    let read = |mut stream: TcpStream| {
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    };
    assert_eq!(read(post("{\"n\":2}")), "");
    assert!(read(post("{\"n\":1}")).starts_with("HTTP/1.1 200 "));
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

/// Plays the model of a session that prepares tasks. It forgets the milestone of the first one.
fn prepared_task(body: &Value) -> Option<Value> {
    let tools = body["tools"].as_array()?;
    tools
        .iter()
        .find(|tool| tool["function"]["name"] == "enqueue_task")?;
    let session = body["messages"].to_string();
    if session.contains("# Address the comments on") {
        return Some(comments_tests::prepared(&session));
    }
    assert!(session.contains("Milestone ID: m1.0") && session.contains("Milestone ID: m2.0"));
    assert!(!session.contains("Milestone ID: m1.1"));
    let input = if !session.contains("This session is for spec_path") {
        json!({"description":"# Lost"})
    } else if !session.contains("definition_saved") {
        json!({"description":"# First", "spec_path":tasks_tests::PARTS, "milestone_id":"m1.0"})
    } else {
        json!({"description":"# Second", "spec_path":tasks_tests::PARTS, "milestone_id":"m2.0"})
    };
    let id = input["description"].clone();
    let arguments = json!({ "input": input }).to_string();
    Some(
        json!({"tool_calls":[{"index":0, "id":id, "type":"function", "function":{"name":"enqueue_task", "arguments":arguments}}]}),
    )
}

fn stream_answer(delta: &Value) -> Reply {
    let finish = if delta["content"].is_null() {
        "tool_calls"
    } else {
        "stop"
    };
    let chunk = json!({"choices":[{"index":0, "delta":delta, "finish_reason":finish}]});
    let usage = json!({"choices":[], "usage":{"prompt_tokens":1000, "completion_tokens":20, "total_tokens":1020, "prompt_tokens_details":{"cached_tokens":600}}});
    Reply::events(format!(
        "data: {chunk}\n\ndata: {usage}\n\ndata: [DONE]\n\n"
    ))
}

/// A server, and what its models do.
#[derive(Clone)]
struct Setup {
    base_url: String,
    roles: Roles,
}

/// One model for everything.
fn setup(base_url: String) -> Setup {
    let roles = Roles {
        executor: choice("small", None),
        ..Roles::default()
    };
    Setup { base_url, roles }
}

fn choice(model: &str, effort: Option<&str>) -> ModelChoice {
    ModelChoice {
        provider: String::new(),
        model: model.into(),
        reasoning_effort: effort.map(str::to_owned),
    }
}

/// Lists one model, and answers each message by reading a file and then in words.
fn serve_model() -> String {
    serve_models(|_| {})
}

/// The same server. `note` learns which model each request asks for.
fn serve_models(note: impl Fn(ModelChoice) + Send + 'static) -> String {
    let address = serve(move |Asked { first, body, .. }| {
        if first.starts_with("GET /v1/models") {
            return Reply::json(
                200,
                json!({"data":[{"id":"small"},{"id":"text-embedding"}]}),
            );
        }

        note(choice(
            body["model"].as_str().unwrap(),
            body["reasoning_effort"].as_str(),
        ));
        if let Some(answer) = specification(&body)
            .or_else(|| outcome(&body))
            .or_else(|| prepared_task(&body))
            .or_else(|| review_tests::review(&body))
            .or_else(|| restart_tests::work(&body))
        {
            return stream_answer(&answer);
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
        Reply::events(format!("data: {chunk}\n\ndata: [DONE]\n\n"))
    });
    format!("{address}/v1")
}

#[test]
fn opening_a_project_starts_nothing_and_the_queue_waits_for_its_setup() {
    let project = Project::new();
    let before = fs::read_to_string(project.root.join("ferrus.toml")).unwrap();
    let mut bridge = Bridge::open(&project);
    assert!(!bridge.state.queue_running && !bridge.state.graph.enabled);
    assert!(bridge.state.has_checks);
    assert!(bridge.state.runs.is_empty() && bridge.state.conversations.is_empty());

    let task = Action::EnqueueTask {
        description: "# Say hello\n\nPrint it.".into(),
    };
    assert_eq!(bridge.call(task), Ok(Answer::Done));
    bridge.wait(|event| matches!(event, Event::Project { state } if state.tasks.len() == 1));
    assert_eq!(bridge.state.tasks[0].title, "Say hello");
    assert_eq!(bridge.state.tasks[0].status, "pending");

    let start = Action::SetQueue { running: true };
    assert!(!bridge.state.git);
    let refusal = bridge.call(start.clone()).unwrap_err();
    assert!(refusal.contains("Git repository"), "{refusal}");
    assert_eq!(bridge.call(Action::InitGit), Ok(Answer::Done));
    bridge.until(|state| state.git);
    let config = project.root.join(".git/config");
    let written = fs::read_to_string(&config).unwrap();
    // A repository that is there stays as it is.
    fs::write(&config, format!("{written}[user]\n\tname = Someone\n")).unwrap();
    assert_eq!(bridge.call(Action::InitGit), Ok(Answer::Done));
    assert!(fs::read_to_string(&config).unwrap().contains("Someone"));

    let refusal = bridge.call(start).unwrap_err();
    assert!(refusal.contains("Choose a model"), "{refusal}");
    assert_eq!(
        fs::read_to_string(project.root.join("ferrus.toml")).unwrap(),
        before
    );

    assert_eq!(bridge.call(GRAPH_ON), Ok(Answer::Done));
    bridge.until(|state| state.graph.enabled);
    assert!(bridge.close());
}

#[test]
fn a_conversation_runs_from_settings_to_history() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let id = bridge.set_up(&setup(serve_model()));
    let listed = bridge.models(Action::ListModels { provider: Some(id) });
    let models = listed.unwrap().providers.remove(0).models;
    let ids: Vec<_> = models.iter().map(|model| &*model.id).collect();
    assert_eq!(ids, ["small"]);

    let Ok(Answer::Conversation { run_id }) = bridge.call(Action::StartConversation {
        kind: ConversationKind::Work,
        spec: None,
        milestones: Vec::new(),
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
        milestones: Vec::new(),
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
    let address = serve(|asked| {
        if asked
            .headers
            .contains("authorization: bearer fixture-key\r\n")
        {
            Reply::json(200, r#"{"data":[{"id":"hosted"}]}"#)
        } else {
            Reply::json(401, "{}")
        }
    });
    let base_url = format!("{address}/v1");
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    let list = |bridge: &mut Bridge| {
        let listed = bridge.models(Action::ListModels { provider: None });
        let provider = listed.unwrap().providers.remove(0);
        let ids = provider.models.into_iter().map(|model| model.id);
        (ids.collect::<Vec<_>>(), provider.problem)
    };
    let server = |id: &str, base_url: &str| Provider {
        id: id.into(),
        base_url: base_url.into(),
        ..Provider::default()
    };
    let new = server("", &base_url);
    let id = bridge.save_provider(new, KeyChange::Keep).unwrap();
    let (models, problem) = list(&mut bridge);
    assert!(models.is_empty() && problem.unwrap().contains("asks for an API key"));

    let mut save = |base_url: &str, key| {
        let provider = server(&id, base_url);
        let saved = bridge.models(Action::SaveProvider { provider, key });
        let saved = serde_json::to_string(&saved.unwrap()).unwrap();
        assert!(!saved.contains("fixture-key") && !saved.contains("wrong-key"));
        (saved.contains(r#""has_key":true"#), list(&mut bridge))
    };
    let set = |key: &str| KeyChange::Set(Secret(key.into()));
    let (_, (_, problem)) = save(&base_url, set("wrong-key"));
    let problem = problem.unwrap();
    assert!(problem.contains("did not accept") && !problem.contains("wrong-key"));
    let hosted = (true, (vec!["hosted".to_owned()], None));
    assert_eq!(save(&base_url, set("fixture-key")), hosted);
    assert_eq!(save(&base_url, KeyChange::Keep), hosted);
    // Neither the key nor what it is for can be read in the file.
    let sealed = project.root.join(".ferrus/data/models.sealed");
    let sealed = String::from_utf8_lossy(&fs::read(sealed).unwrap()).into_owned();
    for secret in ["fixture-key", "hosted", &base_url] {
        assert!(!sealed.contains(secret));
    }
    let (has_key, (models, problem)) = save("http://127.0.0.1:9/v1", KeyChange::Keep);
    assert!(!has_key && models.is_empty() && problem.is_some());
    assert!(bridge.close());
}

/// Ended because its work is done, and not because something failed.
fn is_finished(activity: &Activity) -> bool {
    match activity {
        Activity::Ended { reason } => {
            assert_eq!(reason, "Finished");
            true
        }
        _ => false,
    }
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

/// Collect the transcript until the session has answered. It also waits before the first message, and that state
/// may only arrive after the message was sent.
fn until_answered(bridge: &mut Bridge, entries: &mut Vec<Entry>) {
    loop {
        until(bridge, entries, |activity| *activity == Activity::Waiting);
        if matches!(entries.last(), Some(Entry::Assistant { .. })) {
            return;
        }
    }
}

#[test]
fn a_malformed_request_ends_the_bridge() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    writeln!(bridge.child.stdin.as_mut().unwrap(), "{{\"id\":1}}").unwrap();
    assert!(!bridge.close());
}

#[path = "bridge/chats.rs"]
mod chats_tests;
#[path = "bridge/checks.rs"]
mod checks_tests;
#[cfg(unix)]
#[path = "bridge/code.rs"]
mod code_tests;
#[path = "bridge/comments.rs"]
mod comments_tests;
#[path = "bridge/dispatch.rs"]
mod dispatch_tests;
#[path = "bridge/git.rs"]
mod git_tests;
#[path = "bridge/models.rs"]
mod models_tests;
#[path = "bridge/parallel.rs"]
mod parallel_tests;
#[path = "bridge/providers.rs"]
mod providers_tests;
#[path = "bridge/restart.rs"]
mod restart_tests;
#[path = "bridge/review.rs"]
mod review_tests;
#[path = "bridge/settings.rs"]
mod settings_tests;
#[path = "bridge/specs.rs"]
mod specs_tests;
#[path = "bridge/suggestions.rs"]
mod suggestions_tests;
#[path = "bridge/tasks.rs"]
mod tasks_tests;
#[path = "bridge/worktrees.rs"]
mod worktrees_tests;
