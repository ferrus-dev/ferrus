//! A command is one tool call: it is waited for, and its output comes with the result.

use super::*;

fn call(name: &str, arguments: Value) -> ValidatedCall {
    ValidatedCall {
        call_id: "call-1".into(),
        provider_call_id: "provider-1".into(),
        name: name.into(),
        arguments,
    }
}

async fn run(f: &mut Fixture, name: &str, arguments: Value) -> Value {
    f.commands.validate(name, &arguments).unwrap();
    let outcome = f
        .commands
        .execute(&call(name, arguments), &Cancellation::default())
        .await;
    // The engine ends a session over a larger result.
    assert!(encode(&outcome, 32 * 1024).is_ok());
    match outcome {
        ToolOutcome::Success(value) => value,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_command_that_ends_returns_its_output() {
    let mut f = fixture("one-call", Limits::default());
    let done = run(
        &mut f,
        "exec",
        json!({"command":"echo hello","cwd":".","timeout_ms":15000}),
    )
    .await;

    assert_eq!(
        done["completion"],
        json!({"state":"exited","code":0,"success":true})
    );
    assert_eq!(done["stdout"]["text"].as_str().unwrap().trim(), "hello");
    // Nothing is left to read, so nothing says where.
    assert!(done["stdout"].get("omitted").is_none());
    assert!(done.get("stderr").is_none());
    assert!(done.get("running_ms").is_none());
}

#[tokio::test]
async fn a_command_needs_nothing_but_itself() {
    let mut f = fixture("short-call", Limits::default());
    for arguments in [
        json!({"command":"echo hello"}),
        json!({"command":"echo hello","cwd":"."}),
    ] {
        let done = run(&mut f, "exec", arguments).await;
        assert_eq!(done["completion"]["success"], true);
    }
}

#[tokio::test]
async fn a_wrong_directory_is_explained_and_runs_nothing() {
    let mut f = fixture("wrong-directory", Limits::default());
    let absolute = std::env::temp_dir().to_string_lossy().into_owned();
    for cwd in ["missing", "..", absolute.as_str()] {
        let call = ValidatedCall {
            call_id: "one".into(),
            provider_call_id: "one".into(),
            name: "exec".into(),
            arguments: json!({"command":"echo hello","cwd":cwd}),
        };
        let outcome = f.commands.execute(&call, &Cancellation::default()).await;
        // An unknown outcome would end the session.
        assert!(
            matches!(&outcome, ToolOutcome::Failed(ToolError::Arguments { message })
                if message.contains("relative to the root")),
            "{cwd}: {outcome:?}"
        );
    }
    let done = run(&mut f, "exec", json!({"command":"echo hello"})).await;
    assert!(done["process_id"].as_str().unwrap().ends_with("-p1"));
}

#[test]
fn refused_arguments_are_explained_from_the_schema() {
    let f = fixture("explained", Limits::default());
    let explained = |name: &str, arguments: serde_json::Value| {
        assert!(
            f.commands.validate(name, &arguments).is_err(),
            "{arguments}"
        );
        let tools = f.commands.descriptors();
        let tool = tools.iter().find(|tool| tool.name == name).unwrap();
        match tool.explain(Some(&arguments)) {
            ToolError::Arguments { message } => message,
            other => panic!("{other:?}"),
        }
    };

    let text = explained("exec", json!({"cwd":".","secret":"s3"}));
    assert!(text.starts_with("command is missing. There is a field that the tool does not take."));
    assert!(text.contains("command (string, required)") && text.contains("cwd (string)"));
    assert!(!text.contains("s3") && !text.contains("secret"), "{text}");

    let text = explained("read_process", json!({"process_id":"p1","wait_ms":600_000}));
    assert!(
        text.starts_with("wait_ms must be integer from 0 to 60000."),
        "{text}"
    );
    let text = explained("exec", json!({"command":"ls","timeout_ms":"1000"}));
    assert!(
        text.starts_with("timeout_ms must be integer from 1."),
        "{text}"
    );
    let text = explained("exec", json!({"command":" "}));
    assert!(text.starts_with("A value is not allowed."), "{text}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_goes_on_is_followed_from_where_the_model_left_it() {
    let mut f = fixture("follow", Limits::default());
    let running = run(
        &mut f,
        "exec",
        json!({"command":"echo one; while [ ! -e go ]; do sleep 0.05; done; echo two >&2; echo three",
            "cwd":".","timeout_ms":15000,"wait_ms":600}),
    )
    .await;
    assert_eq!(running["completion"]["state"], "running");
    assert_eq!(running["stdout"]["text"], "one\n");
    assert!(running["running_ms"].as_u64().unwrap() >= 500);

    let id = running["process_id"].clone();
    let quiet = run(
        &mut f,
        "read_process",
        json!({"process_id":id,"wait_ms":10}),
    )
    .await;
    assert!(quiet.get("stdout").is_none(), "{quiet}");
    let quiet = ToolOutcome::Success(quiet);
    assert!(is_waiting("read_process", &quiet));
    assert!(!is_waiting("exec", &quiet));

    fs::write(f.workspace.join("go"), "").unwrap();
    let done = run(&mut f, "read_process", json!({"process_id":id})).await;
    assert_eq!(done["completion"]["state"], "exited");
    assert_eq!(done["stdout"]["text"], "three\n");
    assert_eq!(done["stderr"]["text"], "two\n");
    assert!(!is_waiting("read_process", &ToolOutcome::Success(done)));
}

#[cfg(unix)]
#[tokio::test]
async fn long_output_shows_both_ends_and_where_the_rest_is() {
    let mut f = fixture("long", Limits::default());
    let done = run(
        &mut f,
        "exec",
        json!({"command":"i=0; while [ $i -lt 4000 ]; do echo \"line $i\"; i=$((i+1)); done",
            "cwd":".","timeout_ms":15000}),
    )
    .await;

    let output = &done["stdout"];
    let head = output["head"].as_str().unwrap();
    let tail = output["tail"].as_str().unwrap();
    assert!(head.starts_with("line 0\nline 1\n"));
    assert!(tail.ends_with("line 3999\n"));

    // The cursor leads through the omitted part, and the three parts are the whole output.
    let mut offset = output["omitted"]["offset"].as_u64().unwrap();
    let end = offset + output["omitted"]["bytes"].as_u64().unwrap();
    let mut middle = String::new();
    while offset < end {
        let page = run(
            &mut f,
            "read_output",
            json!({"handle":output["omitted"]["handle"],"offset":offset,"max_bytes":end - offset}),
        )
        .await;
        middle.push_str(page["text"].as_str().unwrap());
        offset = page["next_offset"].as_u64().unwrap();
    }
    let expected: String = (0..4000).map(|i| format!("line {i}\n")).collect();
    assert_eq!(format!("{head}{middle}{tail}"), expected);
}

#[cfg(unix)]
#[tokio::test]
async fn output_that_grows_as_json_still_fits_a_tool_result() {
    let mut f = fixture("escapes", Limits::default());
    let done = run(
        &mut f,
        "exec",
        json!({"command":"head -c 60000 /dev/zero; head -c 60000 /dev/zero >&2",
            "cwd":".","timeout_ms":15000}),
    )
    .await;

    for stream in ["stdout", "stderr"] {
        let page = run(
            &mut f,
            "read_output",
            json!({"handle":done[stream]["omitted"]["handle"]}),
        )
        .await;
        assert!(page["next_offset"].as_u64().unwrap() > 0);
        assert_eq!(page["truncated"], true);
    }
}

#[tokio::test]
async fn an_interrupted_wait_still_names_its_command() {
    let mut f = fixture("interrupted-wait", Limits::default());
    fs::write(f.workspace.join("fixture-mode"), "wait").unwrap();
    let arguments = json!({"command":child_command(),"cwd":".","timeout_ms":15000,"wait_ms":10000});
    let execute = call("exec", arguments);
    let session = Cancellation::default();
    let started = f.workspace.join("wait.pid");
    tokio::select! {
        outcome = f.commands.execute(&execute, &session) => panic!("{outcome:?}"),
        () = until_file(&started) => {}
    }

    let Some(ToolOutcome::Success(value)) = f.commands.interrupted() else {
        panic!("the command is known");
    };
    assert_eq!(value["process_id"], "interrupted-wait-p1");
    assert_eq!(value["completion"]["state"], "running");
    assert!(f.commands.interrupted().is_none());
    assert!(f.commands.shutdown().await);
}

/// Starts a command that is not waited for, looks at it five times, and stops.
#[cfg(unix)]
struct Waits(u32);

#[cfg(unix)]
impl super::super::super::provider::Provider for Waits {
    async fn start(
        &mut self,
        _: super::super::super::provider::ModelRequest,
    ) -> std::result::Result<(), super::super::super::provider::ProviderError> {
        self.0 += 1;
        Ok(())
    }

    async fn next_event(
        &mut self,
    ) -> std::result::Result<
        Option<super::super::super::provider::ProviderEvent>,
        super::super::super::provider::ProviderError,
    > {
        use super::super::super::provider::*;
        let (name, arguments) = match self.0 {
            1 => (
                "exec",
                json!({"command":"sleep 30","cwd":".","timeout_ms":60000,"wait_ms":0}),
            ),
            _ => (
                "read_process",
                json!({"process_id":"waits-p1","wait_ms":20}),
            ),
        };
        let calls = (self.0 < 7).then(|| ToolCall {
            provider_call_id: format!("call-{}", self.0),
            name: name.into(),
            arguments: arguments.to_string(),
        });
        Ok(Some(ProviderEvent::Completed {
            response: ModelResponse {
                finish: if calls.is_some() {
                    FinishReason::ToolCalls
                } else {
                    FinishReason::Stop
                },
                text: "Done".into(),
                calls: calls.into_iter().collect(),
                continuation: None,
            },
            usage: None,
        }))
    }
}

#[cfg(unix)]
struct Anything;

#[cfg(unix)]
impl Host for Anything {
    async fn authorize(&mut self, _: &ValidatedCall) -> std::result::Result<(), ToolError> {
        Ok(())
    }

    fn committed(&mut self, _: &super::super::super::session::Record) {}
}

#[cfg(unix)]
#[tokio::test]
async fn waiting_for_a_long_command_is_not_a_lack_of_progress() {
    use super::super::super::{
        coding::CodingTools,
        engine::Engine,
        journal::{FileJournal, Quotas},
        session::{EndReason, Limits as SessionLimits, SessionCommand, SessionIdentity},
        workspace,
    };
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    let journal = FileJournal::create(&root, "waits", Quotas::default()).unwrap();
    let tools = CodingTools {
        workspace: workspace::Workspace::new(&root, workspace::Limits::default()).unwrap(),
        commands: Commands::trusted_local(&root, "waits", journal.directory(), Limits::default())
            .unwrap(),
    };
    let identity = SessionIdentity {
        session_id: "waits".into(),
        project_id: "project".into(),
        task_id: None,
        run_id: None,
    };
    let limits = SessionLimits::default();
    let mut engine = Engine::new(identity, limits, Waits(0), tools, Anything, journal).unwrap();
    let start = SessionCommand::Start {
        input: "build".into(),
    };
    let end = engine.run(start, &Cancellation::default()).await.unwrap();

    assert_eq!(end.reason, EndReason::ModelFinished);
    assert_eq!(end.budget.tool_calls, 6);
}

#[test]
fn text_is_cut_between_characters() {
    let bytes = "ab\u{44f}".as_bytes();
    assert_eq!(output::fit(&bytes[..3], 100, true), ("ab".into(), 2));
    assert_eq!(
        output::fit(&bytes[..3], 100, false),
        ("ab\u{fffd}".into(), 3)
    );
    assert_eq!(output::fit(bytes, 100, true), ("ab\u{44f}".into(), 4));
    // A read always moves on, however little it may return.
    assert_eq!(output::fit(&bytes[2..3], 1, true), ("\u{fffd}".into(), 1));
    assert_eq!(output::fit(b"\"\"\"", 4, false), ("\"\"".into(), 2));

    assert_eq!(output::fit_end(&bytes[3..], 100), (String::new(), 0));
    assert_eq!(
        output::fit_end("a\u{44f}bc".as_bytes(), 4),
        ("\u{44f}bc".into(), 4)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_output_of_an_old_command_can_be_read_without_running_it_again() {
    use crate::nano::{
        folding,
        provider::{FinishReason, Message, ModelResponse},
        tools::ToolCall,
    };

    let mut f = fixture("old-command", Limits::default());
    let command = "echo ran >> runs; i=0; while [ $i -lt 100 ]; do echo line $i; i=$((i+1)); done";
    let done = run(&mut f, "exec", json!({"command":command})).await;
    let mut messages = vec![Message::User {
        text: "The task".into(),
    }];
    for index in 0..7 {
        let id = format!("provider-{index}");
        messages.push(Message::Assistant {
            response: ModelResponse {
                finish: FinishReason::ToolCalls,
                text: String::new(),
                calls: vec![ToolCall {
                    provider_call_id: id.clone(),
                    name: "exec".into(),
                    arguments: json!({"command":command}).to_string(),
                }],
                continuation: None,
            },
        });
        messages.push(Message::Tool {
            provider_call_id: id,
            outcome: ToolOutcome::Success(done.clone()),
        });
    }

    let mut sent = messages.clone();
    folding::fold(&messages, folding::next(&messages, 0, 0, true), &mut sent).unwrap();
    let Message::Tool {
        outcome: ToolOutcome::Success(folded),
        ..
    } = &sent[2]
    else {
        panic!("{:?}", sent[2]);
    };
    assert_eq!(folded["kind"], "old_result");
    let again = run(
        &mut f,
        "read_output",
        json!({"handle":folded["stdout"]["handle"]}),
    )
    .await;
    assert_eq!(again["text"], done["stdout"]["text"]);
    let runs = std::fs::read_to_string(f.workspace.join("runs")).unwrap();
    assert_eq!(runs.lines().count(), 1);
}
