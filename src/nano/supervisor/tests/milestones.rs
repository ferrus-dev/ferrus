//! Sessions the launch bound to the milestones of one specification.

use super::*;

#[tokio::test]
async fn a_session_for_chosen_milestones_takes_no_other_task() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Task).await;
    std::fs::create_dir(fixture.root.join("docs")).unwrap();
    let other = "- [ ] #2.0 Other\n  - ID: m2.0\n";
    std::fs::write(
        fixture.root.join("docs/spec.md"),
        format!("{}\n{other}", SPEC.trim_end()),
    )
    .unwrap();
    let (mut tools, _journal) = fixture.tools(DefinitionMode::Task).await;
    tools.scope.milestones = Some(Milestones {
        spec_path: "docs/spec.md".into(),
        ids: vec!["m1.0".into()],
    });
    let context = tools.definition_context().await.unwrap();
    assert_eq!(context["selected_spec"], "docs/spec.md");

    let task = |origin: Value| {
        let mut input = json!({"description":"Implement it"});
        input
            .as_object_mut()
            .unwrap()
            .extend(origin.as_object().unwrap().clone());
        call("enqueue_task", json!({ "input": input }))
    };
    for wrong in [
        json!({}),
        json!({"spec_path":"docs/spec.md", "milestone_id":"m2.0"}),
        json!({"spec_path":"docs/other.md", "milestone_id":"m1.0"}),
    ] {
        let outcome = tools.execute(&task(wrong), &Cancellation::default()).await;
        let ToolOutcome::Failed(ToolError::Lifecycle(error)) = outcome else {
            panic!("{outcome:?}");
        };
        let message = error["message"].as_str().unwrap();
        assert!(
            message.contains("docs/spec.md") && message.contains("m1.0"),
            "{message}"
        );
    }
    assert_eq!(fixture.count_tasks(), 0);

    let right = json!({"spec_path":"docs/spec.md", "milestone_id":"m1.0"});
    let outcome = tools.execute(&task(right), &Cancellation::default()).await;
    let ToolOutcome::Success(value) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(value["task_id"], "t-001");
    assert_eq!(fixture.count_tasks(), 1);
}

#[tokio::test]
async fn a_session_for_a_specification_alone_makes_a_task_without_a_milestone() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Task).await;
    let (mut tools, _journal) = fixture.tools(DefinitionMode::Task).await;
    tools.scope.milestones = Some(Milestones {
        spec_path: "docs/spec.md".into(),
        ids: Vec::new(),
    });
    let claimed =
        json!({"description":"Correct it", "spec_path":"docs/spec.md", "milestone_id":"m1.0"});
    let claimed = call("enqueue_task", json!({ "input": claimed }));
    let outcome = tools.execute(&claimed, &Cancellation::default()).await;
    let ToolOutcome::Failed(ToolError::Lifecycle(error)) = outcome else {
        panic!("{outcome:?}");
    };
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("completes no milestone"), "{message}");

    let task = call(
        "enqueue_task",
        json!({"input":{"description":"Correct it"}}),
    );
    let outcome = tools.execute(&task, &Cancellation::default()).await;
    let ToolOutcome::Success(value) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(value["task_id"], "t-001");
    let tasks = crate::project::list_tasks_for_spec("docs/spec.md")
        .await
        .unwrap();
    assert_eq!((tasks.len(), &tasks[0].milestone_id), (1, &None));
}
