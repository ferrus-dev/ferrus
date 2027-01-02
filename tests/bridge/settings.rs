//! The settings of `ferrus.toml` that the window changes.

use super::*;

#[test]
fn a_setting_is_changed_in_its_place_and_only_within_its_range() {
    let project = Project::new();
    let file = project.root.join("ferrus.toml");
    let own =
        "# Ours\n[checks]\ncommands = ['echo ok']\n\n[limits]\nmax_check_retries = 3 # enough\n";
    fs::write(&file, own).unwrap();
    let mut bridge = Bridge::open(&project);
    let limits = &bridge.state.limits;
    assert_eq!((limits.parallel_tasks, limits.check_retries), (1, 3));
    assert_eq!((limits.review_cycles, limits.lease_seconds), (3, 90));

    for (limit, value, range) in [
        (Limit::ParallelTasks, 0, "1 to 16"),
        (Limit::ParallelTasks, 17, "1 to 16"),
        (Limit::CheckRetries, 0, "1 to 100"),
        (Limit::LeaseSeconds, 29, "30 to 3600"),
        (Limit::FeedbackLines, u64::MAX, "1 to 200"),
    ] {
        let refusal = bridge.call(Action::SetLimit { limit, value }).unwrap_err();
        assert!(refusal.contains(range), "{refusal}");
    }
    for path in ["", "/tmp", "../specs", ".git/specs", "ferrus.toml"] {
        let path = path.into();
        assert!(bridge.call(Action::SetSpecDirectory { path }).is_err());
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), own);

    for (limit, value) in [
        (Limit::CheckRetries, 7),
        (Limit::ExecutorDispatches, 0),
        (Limit::LeaseSeconds, 300),
    ] {
        bridge.call(Action::SetLimit { limit, value }).unwrap();
        bridge.until(|state| state.limits.get(limit) == value);
    }
    let vendor = Action::SetGraph {
        switch: GraphSwitch::Vendor,
        on: true,
    };
    bridge.call(vendor).unwrap();
    bridge.until(|state| state.graph.vendor && state.graph.untracked && !state.graph.enabled);
    let text = fs::read_to_string(&file).unwrap();
    let kept = own.replace("= 3 #", "= 7 #");
    assert!(text.starts_with(&kept), "{text}");
    let saved: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(
        saved["limits"]["max_executor_dispatches"].as_integer(),
        Some(0)
    );
    assert_eq!(saved["lease"]["ttl_secs"].as_integer(), Some(300));
    assert!(bridge.close());
}

#[test]
fn a_new_specification_goes_to_the_chosen_folder() {
    let project = Project::new();
    let mut bridge = Bridge::open(&project);
    assert_eq!(bridge.state.spec_directory, "docs/specs");
    let path = " plans/specs/ ".into();
    bridge.call(Action::SetSpecDirectory { path }).unwrap();
    bridge.until(|state| state.spec_directory == "plans/specs");

    let markdown = "# Greet\n\n## Milestones\n\n- [ ] #1.0 Say hello\n  - ID: m1.0\n".into();
    let Ok(Answer::SpecCreated { path }) = bridge.call(Action::CreateSpec { markdown }) else {
        panic!("no specification");
    };
    assert!(path.starts_with("plans/specs/"), "{path}");
    let Ok(Answer::Specs { specs }) = bridge.call(Action::ListSpecs) else {
        panic!("no list");
    };
    assert_eq!(specs.len(), 1);
    assert!(bridge.close());
}
