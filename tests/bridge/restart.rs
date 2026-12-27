//! What becomes of the work of an Executor: it reaches the project without a review, it comes back, or
//! the user starts it again from the files it left.

use super::*;

/// Leaves what Cargo does. Nothing in the project says that Git is to ignore it.
const BUILD: &str = "echo half | tee made.txt; mkdir -p target/debug; echo app > target/debug/app; echo 'Signature: 8a477f597d28d172789f06886806bc55' > target/CACHEDIR.TAG";

/// Plays an Executor that writes a file, builds, and submits once it finds the file there.
pub(super) fn work(body: &Value) -> Option<Value> {
    let tools = body["tools"].as_array()?;
    let has = |name: &str| tools.iter().any(|tool| tool["function"]["name"] == name);
    assert!(!has("approve"), "nobody reviews a task");
    if !has("submit") {
        return None;
    }

    let messages = body["messages"].as_array()?;
    let again = messages[1].to_string().contains("started it again");
    let last = messages.last()?;
    let (name, arguments) = if last["role"] != "tool" {
        let task = messages[1].to_string();
        let command = if task.contains("# Correct it") || task.contains("# Address the comments on")
        {
            "echo whole > made.txt; echo half"
        } else if task.contains("# Make the checks pass") {
            assert!(task.contains("grep -q ready state.txt"), "{task}");
            "echo ready > state.txt; echo half"
        } else if again {
            "cat made.txt"
        } else {
            BUILD
        };
        // Models leave out what they can.
        ("exec", json!({ "command":command }))
    } else {
        // One call is enough to learn what a command printed.
        assert!(last["content"].to_string().contains("half"), "{last}");
        let answers = messages[1].to_string().contains("heading with its number");
        let content = match answers {
            true => "### 1\n\nSays it whole.\n\n## Verification\n\nRead it.",
            false => "Made it.",
        };
        ("submit", json!({ "content":content }))
    };
    let id = format!("call-{}", messages.len());
    Some(
        json!({"tool_calls":[{"index":0, "id":id, "type":"function", "function":{"name":name, "arguments":arguments.to_string()}}]}),
    )
}

/// A project with one task for the scripted Executor.
pub(super) fn with_task(provider: Provider) -> (Project, Bridge) {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    bridge.call(save(provider)).unwrap();
    bridge.call(Action::InitGit).unwrap();
    let description = "# Make a file".into();
    bridge.call(Action::EnqueueTask { description }).unwrap();
    (project, bridge)
}

fn save(provider: Provider) -> Action {
    Action::SaveProvider {
        provider,
        key: KeyChange::Keep,
    }
}

/// Start the task again, and wait until its failure is gone.
fn start_again(bridge: &mut Bridge) {
    bridge.call(restart()).unwrap();
    bridge.until(|state| state.tasks[0].status != "failed");
}

fn restart() -> Action {
    Action::RestartTask {
        task_id: "t-001".into(),
    }
}

pub(super) fn details(bridge: &mut Bridge) -> TaskDetails {
    let read = Action::ReadTask {
        task_id: "t-001".into(),
    };
    match bridge.call(read) {
        Ok(Answer::Task { task }) => task,
        other => panic!("{other:?}"),
    }
}

/// Wait until nothing works on the task any more, which must leave it in this status.
pub(super) fn ends(bridge: &mut Bridge, status: &str) {
    bridge.until(|state| {
        matches!(&*state.tasks[0].status, "complete" | "failed")
            && state.runs.iter().all(|run| run.status != "running")
    });
    let task = bridge.state.tasks[0].clone();
    let report = details(bridge).integration_error;
    assert_eq!(task.status, status, "{task:#?}\n{report:?}");
}

#[test]
fn a_failed_task_is_started_again_from_the_files_it_left() {
    let limited = Provider {
        session_requests: Some(1),
        ..provider(serve_model())
    };
    let (project, mut bridge) = with_task(limited.clone());
    bridge.call(Action::EnableGraph).unwrap();
    let refusal = bridge.call(restart()).unwrap_err();
    assert!(refusal.contains("t-001 is pending"), "{refusal}");

    bridge.call(Action::SetQueue { running: true }).unwrap();
    ends(&mut bridge, "failed");
    let reason = bridge.state.tasks[0].failure.clone().unwrap();
    assert!(reason.contains("all the requests"), "{reason}");
    assert!(!project.root.join("made.txt").exists());

    // Ferrus did not always look for build output, and a failed task may still have it.
    let worktree = project.root.join(".ferrus/data/worktrees/t-001");
    assert!(worktree.join("target/debug/app").exists());
    fs::write(worktree.join(".gitignore"), ".ferrus/\n").unwrap();

    let unlimited = Provider {
        session_requests: None,
        ..limited
    };
    bridge.call(save(unlimited)).unwrap();
    start_again(&mut bridge);
    ends(&mut bridge, "complete");
    let made = fs::read_to_string(project.root.join("made.txt")).unwrap();
    assert_eq!(made.trim(), "half");
    let roles: Vec<_> = bridge.state.runs.iter().map(|run| &*run.role).collect();
    assert_eq!(roles, ["executor", "executor"]);

    // The build stays behind, and the next one is ignored.
    assert!(!project.root.join("target").exists());
    let ignored = fs::read_to_string(project.root.join(".gitignore")).unwrap();
    assert!(ignored.contains("/target/"), "{ignored}");
    let patch = details(&mut bridge).patch.unwrap();
    assert!(patch.contains("made.txt") && !patch.contains("debug/app"));
    assert!(bridge.close());
}

#[test]
fn work_that_does_not_fit_the_project_comes_back() {
    let (project, mut bridge) = with_task(provider(serve_model()));
    // Git ignores one of the two files, so the worktree does not have it and its checks pass.
    let block = project.root.join("block");
    fs::write(&block, "").unwrap();
    fs::write(project.root.join(".gitignore"), "block\n.ferrus/\n").unwrap();
    let config = project.root.join("ferrus.toml");
    let settings = fs::read_to_string(&config).unwrap();
    let checks = settings.replace("echo ok", "test ! -e block || test ! -e made.txt");
    assert_ne!(checks, settings);
    fs::write(&config, checks).unwrap();

    // The repository graph is off: only reviews needed it.
    bridge.call(Action::SetQueue { running: true }).unwrap();
    ends(&mut bridge, "failed");
    let task = &bridge.state.tasks[0];
    let reason = task.failure.clone().unwrap();
    assert!(reason.contains("several times"), "{reason}");
    assert_eq!(task.review_cycles, 3);
    assert_eq!(bridge.state.runs.len(), 3);
    assert!(!project.root.join("made.txt").exists());
    let shown = details(&mut bridge);
    assert!(shown.review.unwrap().contains("test ! -e block"));
    assert_eq!(shown.integration_error, None);

    fs::remove_file(block).unwrap();
    start_again(&mut bridge);
    ends(&mut bridge, "complete");
    assert!(project.root.join("made.txt").exists());
    assert!(bridge.close());
}

#[test]
fn a_failure_of_the_host_is_no_work_for_the_executor() {
    let (project, mut bridge) = with_task(provider(serve_model()));
    // Git cannot take a snapshot of the project with the worktrees of Ferrus in it.
    fs::remove_file(project.root.join(".gitignore")).unwrap();
    bridge.call(Action::SetQueue { running: true }).unwrap();
    ends(&mut bridge, "failed");
    let reason = bridge.state.tasks[0].failure.clone().unwrap();
    assert!(reason.contains("The work is done"), "{reason}");
    assert_eq!(bridge.state.runs.len(), 1);
    assert_eq!(bridge.state.tasks[0].review_cycles, 0);

    // Not in `.gitignore`, which the task has changed too.
    fs::write(project.root.join(".git/info/exclude"), ".ferrus/\n").unwrap();
    start_again(&mut bridge);
    ends(&mut bridge, "complete");
    assert!(project.root.join("made.txt").exists());
    assert!(bridge.close());
}

#[test]
fn closing_the_project_finishes_an_integration_that_has_begun() {
    let (project, mut bridge) = with_task(provider(serve_model()));
    let block = project.root.join("block");
    fs::write(&block, "").unwrap();
    fs::write(project.root.join(".gitignore"), "block\n.ferrus/\n").unwrap();
    let config = project.root.join("ferrus.toml");
    let settings = fs::read_to_string(&config).unwrap();
    // Only the project has this file, so only the last check is slow.
    let slow = settings.replace("echo ok", "test ! -e block || { rm block; sleep 2; }");
    fs::write(&config, slow).unwrap();

    bridge.call(Action::SetQueue { running: true }).unwrap();
    let deadline = Instant::now() + PATIENCE;
    while block.exists() {
        assert!(Instant::now() < deadline, "no check has begun");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(bridge.close());

    let bridge = Bridge::open(&project);
    assert_eq!(bridge.state.tasks[0].status, "complete");
    assert!(project.root.join("made.txt").exists());
    assert!(bridge.close());
}
