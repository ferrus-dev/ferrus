//! Several tasks: one after another, and at the same time.

#[cfg(unix)]
use super::chats_tests::converse;
use super::{
    git_tests::git,
    restart_tests::{details, with_task},
    *,
};

/// What the scripted Executor runs for the tasks of this file. It prints `half` when all is well.
pub(super) fn command(task: &str) -> Option<&'static str> {
    // Both Executors begin before one of them ends. The directory is that of all worktrees.
    const LEFT: &str = "touch ../left; until test -e ../right; do sleep 0.05; done; echo left > sides.txt; echo half";
    const RIGHT: &str = "touch ../right; until test -e ../left; do sleep 0.05; done; echo right > sides.txt; echo half";
    const BOTH: &str = "grep -q '^<<<<<<<' sides.txt && grep -q '^left' sides.txt && grep -q '^right' sides.txt && printf 'left\\nright\\n' > sides.txt && echo half";
    let write = |command| {
        if task.contains("The submission was not integrated") {
            // The work must not get into the project with the marks in it.
            "cat sides.txt; echo half"
        } else if task.contains("The submission still has conflicts") {
            BOTH
        } else {
            command
        }
    };
    // The same for two projects, whose data is in one folder.
    const NEAR: &str = "touch ../../../near; until test -e ../../../far; do sleep 0.05; done; echo near > side.txt; echo half";
    const FAR: &str = "touch ../../../far; until test -e ../../../near; do sleep 0.05; done; echo far > side.txt; echo half";
    if task.contains("# Write near") {
        Some(NEAR)
    } else if task.contains("# Write far") {
        Some(FAR)
    } else if task.contains("# Change a line") {
        Some("sed s/two/2/ lines.txt > new.txt && mv new.txt lines.txt && echo half")
    } else if task.contains("# Go on with the file") {
        Some("cp made.txt next.txt; cat next.txt")
    } else if task.contains("# Write left") {
        Some(write(LEFT))
    } else if task.contains("# Write right") {
        Some(write(RIGHT))
    } else {
        None
    }
}

pub(super) fn all_end(bridge: &mut Bridge, count: usize) {
    bridge.until(|state| {
        state.tasks.len() == count
            && state
                .tasks
                .iter()
                .all(|task| matches!(&*task.status, "complete" | "failed"))
            && state.runs.iter().all(|run| run.status != "running")
    });
    for task in &bridge.state.tasks {
        assert_eq!(task.status, "complete", "{task:#?}");
    }
}

pub(super) fn add(bridge: &mut Bridge, title: &str) {
    let description = title.into();
    bridge.call(Action::EnqueueTask { description }).unwrap();
}

#[test]
fn the_next_task_starts_from_the_work_of_the_last_one() {
    let (project, mut bridge) = with_task(&setup(serve_model()));
    // The checks in the project take a while, and the work is only accepted after them.
    let config = project.root.join("ferrus.toml");
    let settings = fs::read_to_string(&config).unwrap();
    fs::write(&config, settings.replace("echo ok", &shell("sleep 0.4"))).unwrap();
    add(&mut bridge, "# Go on with the file");
    bridge.call(Action::SetQueue { running: true }).unwrap();
    all_end(&mut bridge, 2);
    let next = fs::read_to_string(project.root.join("next.txt")).unwrap();
    assert_eq!(next.trim(), "half");
    assert!(bridge.close());
    for task in ["t-001", "t-002"] {
        let worktree = project.root.join(".ferrus/data/worktrees").join(task);
        assert!(!worktree.exists(), "{task} left its files");
    }
}

/// Open the project with a `git` that runs this script of a shell first. `$0` is its own path, in `.ferrus/bin`.
#[cfg(unix)]
pub(super) fn open_with_git(project: &Project, script: &str) -> Bridge {
    use std::os::unix::fs::PermissionsExt;

    let programs = project.root.join(".ferrus/bin");
    fs::create_dir_all(&programs).unwrap();
    let text = format!("#!/bin/sh\n{script}\nPATH=${{PATH#*:}}\nexec git \"$@\"\n");
    fs::write(programs.join("git"), text).unwrap();
    fs::set_permissions(programs.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path = std::iter::once(programs).chain(std::env::split_paths(&path));
    let path = std::env::join_paths(path).unwrap();
    Bridge::start(project, Some(("PATH", &*path)))
}

/// On Windows, a process does not start while its input is a pipe that another one is reading, as the bridge reads its
/// requests. This `git` waits for the end of such a pipe on every system.
#[cfg(unix)]
#[test]
fn git_does_not_wait_for_the_requests_of_the_window() {
    let project = Project::new();
    let wait = "if [ -p /dev/stdin ]; then cat > \"$0.$$\"; exec 0< \"$0.$$\"; fi";
    let mut bridge = open_with_git(&project, wait);
    bridge.set_up(&setup(serve_model()));
    bridge.call(Action::InitGit).unwrap();
    converse(&mut bridge);
    add(&mut bridge, "# Make a file");
    bridge.call(Action::SetQueue { running: true }).unwrap();
    all_end(&mut bridge, 1);
    assert!(bridge.close());
}

/// Git for Windows does so unless the user has chosen otherwise. The files in the project are as Nano writes them.
#[test]
fn only_one_line_changes_where_git_writes_crlf() {
    let project = Project::new();
    git(&project, &["init", "--quiet", "--initial-branch=main"]);
    let lines = project.root.join("lines.txt");
    fs::write(&lines, "one\ntwo\nthree\n").unwrap();
    fs::write(project.root.join(".gitignore"), ".ferrus/\nsettings/\n").unwrap();
    git(&project, &["add", "."]);
    git(&project, &["commit", "--quiet", "--message", "Begin"]);
    let config = project.root.join(".ferrus/gitconfig");
    fs::write(&config, "[core]\n\tautocrlf = true\n").unwrap();

    let config = ("GIT_CONFIG_GLOBAL", config.as_os_str());
    let mut bridge = Bridge::start(&project, Some(config));
    bridge.set_up(&setup(serve_model()));
    add(&mut bridge, "# Change a line");
    bridge.call(Action::SetQueue { running: true }).unwrap();
    all_end(&mut bridge, 1);
    assert_eq!(text_of(lines), "one\n2\nthree\n");
    assert_eq!(bridge.state.tasks[0].review_cycles, 0);
    let patch = details(&mut bridge).patch.unwrap();
    let added = patch.lines().filter(|line| line.starts_with('+')).count();
    assert_eq!(added, 2, "{patch}");
    assert!(bridge.close());
}

#[test]
fn tasks_at_the_same_time_are_merged_by_the_one_that_ends_last() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    bridge.set_up(&setup(serve_model()));
    bridge.call(Action::InitGit).unwrap();
    bridge.call(Action::EnableGraph).unwrap();
    assert_eq!(bridge.state.parallel_tasks, 1);
    for count in [0, 17] {
        let refusal = bridge.call(Action::SetParallelTasks { count }).unwrap_err();
        assert!(refusal.contains("1 to 16"), "{refusal}");
    }
    bridge.call(Action::SetParallelTasks { count: 2 }).unwrap();
    bridge.until(|state| state.parallel_tasks == 2);

    // Something that is only in the project, and something that a worktree is not to get.
    let output = project.root.join("target");
    fs::create_dir(&output).unwrap();
    fs::write(
        output.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55",
    )
    .unwrap();
    add(&mut bridge, "# Write left");
    add(&mut bridge, "# Write right");
    bridge.call(Action::SetQueue { running: true }).unwrap();
    all_end(&mut bridge, 2);

    let sides = text_of(project.root.join("sides.txt"));
    assert_eq!(sides, "left\nright\n");
    assert!(output.join("CACHEDIR.TAG").exists());
    let returned: Vec<_> = bridge
        .state
        .tasks
        .iter()
        .filter(|task| task.review_cycles == 2)
        .map(|task| task.id.clone())
        .collect();
    let [task_id] = &returned[..] else {
        panic!("{:#?}", bridge.state.tasks);
    };
    assert_eq!(bridge.state.runs.len(), 4);
    let read = Action::ReadTask {
        task_id: task_id.clone(),
    };
    let Ok(Answer::Task { task }) = bridge.call(read) else {
        panic!("no task");
    };
    // The changes of the task are what it adds to the work of the other one.
    let patch = task.patch.unwrap();
    assert!(!patch.contains("CACHEDIR"), "{patch}");
    let added = patch.lines().filter(|line| line.starts_with('+')).count();
    assert_eq!(added, 2, "{patch}");
    assert!(bridge.close());
}
