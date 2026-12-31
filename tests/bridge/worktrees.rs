//! Several worktrees of one repository, each of them a project.

use super::{
    git_tests::{done, git},
    parallel_tests::{add, all_end},
    *,
};
use ferrus::bridge::{Worktree, WorktreeKind, WorktreeStart, Worktrees};

fn worktrees(bridge: &mut Bridge) -> Worktrees {
    match bridge.call(Action::ReadWorktrees).unwrap() {
        Answer::Worktrees { worktrees } => worktrees,
        other => panic!("{other:?}"),
    }
}

fn tasks(list: &[Worktree]) -> Vec<(&str, &str)> {
    let tasks = list.iter().filter_map(|worktree| match &worktree.kind {
        WorktreeKind::Task { project, id } => Some((&**project, &**id)),
        _ => None,
    });
    let mut tasks: Vec<_> = tasks.collect();
    tasks.sort_unstable();
    tasks
}

#[test]
fn two_worktrees_are_projects_that_do_not_disturb_each_other() {
    let main = Project::new();
    git(&main, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(main.root.join(".gitignore"), ".ferrus/\nsettings/\n").unwrap();
    fs::write(main.root.join("side.txt"), "none\n").unwrap();
    git(&main, &["add", ".gitignore", "ferrus.toml", "side.txt"]);
    git(&main, &["commit", "--quiet", "--message", "Begin"]);

    let mut near = Bridge::open(&main);
    let folder = tempfile::tempdir().unwrap();
    let path = real(folder.path()).join("side");
    let path = path.to_str().unwrap().replace('\\', "/");
    let create = |path: &str| Action::CreateWorktree {
        path: path.into(),
        start: WorktreeStart::New {
            name: "side".into(),
            from: None,
        },
    };
    let (text, _) = done(near.call(create(&path))).unwrap();
    assert_eq!(text, format!("Created {path} with side."));
    let side = Project {
        root: path.clone().into(),
        settings: PathBuf::from(&path).join("settings/nano.toml"),
        _dir: folder,
    };
    // The data of all projects is in one folder, as in the home directory.
    register(&side.root, &main.root.join(".ferrus/side"), "side");
    git(&side, &["rm", "--quiet", "--cached", "side.txt"]);
    git(&side, &["commit", "--quiet", "--message", "Without it"]);
    fs::remove_file(side.root.join("side.txt")).unwrap();

    let mut far = Bridge::open(&side);
    for (bridge, title) in [(&mut near, "# Write near"), (&mut far, "# Write far")] {
        bridge.set_up(&setup(serve_model()));
        add(bridge, title);
    }
    far.call(Action::SetQueue { running: true }).unwrap();
    far.until(|state| state.runs.iter().any(|run| run.status == "running"));
    let found = worktrees(&mut near).list;
    assert_eq!(tasks(&found), [("side", "t-001")]);
    let linked = found.iter().find(|one| one.path == path).unwrap();
    assert_eq!(linked.project.as_deref(), Some("side"));
    let check = |path: &str| Action::CheckRemoval { path: path.into() };
    let refusal = near.call(check(&path)).unwrap_err();
    assert!(refusal.contains("Nano has begun t-001"), "{refusal}");

    // Both have a t-001 now, and the one that is done first cleans up after itself.
    near.call(Action::SetQueue { running: true }).unwrap();
    all_end(&mut near, 1);
    all_end(&mut far, 1);
    for (project, text) in [(&main, "near\n"), (&side, "far\n")] {
        let written = text_of(project.root.join("side.txt"));
        assert_eq!(written, text);
    }
    assert!(far.close());

    // A task is complete before its worktree is gone.
    let deadline = Instant::now() + PATIENCE;
    loop {
        let list = worktrees(&mut near).list;
        if tasks(&list).is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "{list:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let refusal = near.call(check(&path)).unwrap_err();
    assert!(refusal.contains("is not committed"), "{refusal}");
    git(&side, &["add", "side.txt"]);
    git(&side, &["commit", "--quiet", "--message", "Far"]);
    assert_eq!(near.call(check(&path)), Ok(Answer::Done));
    let remove = Action::RemoveWorktree { path: path.clone() };
    done(near.call(remove)).unwrap();
    assert!(!side.root.exists());
    assert_eq!(worktrees(&mut near).list.len(), 1);
    assert!(near.close());
}
