//! How a task begins: its worktree is made beside everything else, and one that cannot be made stops only
//! its own task.

use super::{parallel_tests::add, restart_tests::with_task, *};

/// On Windows the files of a task can take half a minute, and meanwhile the user reads on.
#[cfg(unix)]
#[test]
fn nothing_waits_for_the_files_of_a_task() {
    use super::{
        parallel_tests::{all_end, open_with_git},
        restart_tests::details,
    };

    let project = Project::new();
    let wait = "case \"$*\" in *'worktree add'*) touch \"$0.began\"; until [ -e \"$0.go\" ]; do sleep 0.05; done;; esac";
    let mut bridge = open_with_git(&project, wait);
    bridge.set_up(&setup(serve_model()));
    bridge.call(Action::InitGit).unwrap();
    add(&mut bridge, "# Make a file");
    bridge.call(Action::SetQueue { running: true }).unwrap();
    let deadline = Instant::now() + PATIENCE;
    while !project.root.join(".ferrus/bin/git.began").exists() {
        assert!(Instant::now() < deadline, "no worktree began");
        std::thread::sleep(Duration::from_millis(20));
    }

    bridge.call(Action::ListSpecs).unwrap();
    assert_eq!(details(&mut bridge).patch, None);
    // The queue can be stopped, and goes on later with what is made by then.
    bridge.call(Action::SetQueue { running: false }).unwrap();
    fs::write(project.root.join(".ferrus/bin/git.go"), "").unwrap();
    add(&mut bridge, "# Go on with the file");
    bridge.call(Action::SetQueue { running: true }).unwrap();
    all_end(&mut bridge, 2);
    assert!(bridge.close());
}

#[test]
fn a_task_that_cannot_begin_fails_and_the_others_go_on() {
    let (project, mut bridge) = with_task(&setup(serve_model()));
    add(&mut bridge, "# Make a file as well");
    // What is left of a worktree with a baseline can be the work of an Executor.
    let worktrees = project.root.join(".ferrus/data/worktrees");
    fs::create_dir_all(worktrees.join("t-001")).unwrap();
    fs::write(worktrees.join("t-001/work.txt"), "").unwrap();
    fs::create_dir(worktrees.join(".baseline-trees")).unwrap();
    let baseline = worktrees.join(".baseline-trees/t-001.txt");
    fs::write(baseline, "1".repeat(40)).unwrap();

    bridge.call(Action::SetQueue { running: true }).unwrap();
    bridge.until(|state| {
        let statuses: Vec<_> = state.tasks.iter().map(|task| &*task.status).collect();
        statuses == ["failed", "complete"]
    });
    let task = bridge.state.tasks[0].clone();
    let reason = task.failure.unwrap();
    assert!(
        reason.contains("can have work of t-001, but Git no longer knows it"),
        "{reason}"
    );
    assert!(bridge.state.queue_running);
    assert!(worktrees.join("t-001/work.txt").exists());

    // The button of a failed task is of use again when the cause is gone.
    fs::rename(worktrees.join("t-001"), project.root.join(".ferrus/kept")).unwrap();
    let task_id = task.id;
    bridge.call(Action::RestartTask { task_id }).unwrap();
    bridge.until(|state| state.tasks[0].status == "complete");
    assert!(bridge.close());
}
