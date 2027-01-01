//! Tests for starting a failed task again.

use super::*;

const PATH: &str = ".ferrus/tasks/t-001.md";

async fn set(id: &str, status: TaskStatus, milestone: Option<&str>) {
    let path = format!(".ferrus/tasks/{id}.md");
    let spec = milestone.map(|_| "docs/specs/spec.md");
    record_task_status_with_origin(id, &path, status, spec, milestone)
        .await
        .unwrap();
}

async fn refusal() -> String {
    restart_failed_task("t-001").await.unwrap_err().to_string()
}

#[tokio::test]
async fn a_failed_task_starts_again_with_whole_allowances() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let (_dir, previous) = setup_project().await;
    assert!(refusal().await.contains("t-001 is executing"));
    let unknown = restart_failed_task("t-404").await.unwrap_err().to_string();
    assert!(unknown.contains("no task t-404"), "{unknown}");

    let run = record_run_started_for_task_with_workspace(
        "r-one",
        "executor",
        "executor:nano:t-001",
        1,
        Some("t-001"),
        ".".into(),
    )
    .await
    .unwrap();
    claim_task("t-001", PATH, "executor:nano:t-001", 60)
        .await
        .unwrap();
    mirror_task_check_state("t-001", TaskStatus::Failed, 3, Some("nano_limit_tokens"))
        .await
        .unwrap();
    assert!(refusal().await.contains("still ending"));

    record_run_finished(&run.id, 1).await.unwrap();
    restart_failed_task("t-001").await.unwrap();
    let task = &list_tasks().await.unwrap()[0];
    assert_eq!(task.status, "pending");
    assert_eq!((task.check_retries, task.review_cycles), (0, 0));
    assert_eq!((&task.failure_reason, &task.claimed_by), (&None, &None));
    let event = &list_events(1, None).await.unwrap()[0];
    assert_eq!(event.event_type, "task_restarted");
    assert!(event.payload_json.contains(&run.id));
    assert!(event.payload_json.contains("nano_limit_tokens"));
    assert!(refusal().await.contains("t-001 is pending"));

    teardown(previous);
}

/// A task is not taken back from whoever has changed it meanwhile.
#[tokio::test]
async fn a_task_that_cannot_begin_fails_with_its_reason() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let (_dir, previous) = setup_project().await;
    for status in [TaskStatus::Reviewing, TaskStatus::Complete] {
        set("t-001", status, None).await;
        record_task_start_failed("t-001", "No disk").await.unwrap();
        assert_eq!(list_tasks().await.unwrap()[0].status, status.as_str());
    }

    set("t-001", TaskStatus::Pending, None).await;
    record_task_start_failed("t-001", "No disk").await.unwrap();
    let task = &list_tasks().await.unwrap()[0];
    assert_eq!(task.status, "failed");
    assert_eq!(task.failure_reason.as_deref(), Some("No disk"));
    let event = &list_events(1, None).await.unwrap()[0];
    assert_eq!(event.event_type, "task_start_failed");

    restart_failed_task("t-001").await.unwrap();
    assert_eq!(list_tasks().await.unwrap()[0].status, "pending");

    teardown(previous);
}

#[tokio::test]
async fn a_rejected_task_goes_on_from_its_review() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let (_dir, previous) = setup_project().await;
    set("t-001", TaskStatus::Reviewing, None).await;
    // The last rejection that the limit allows fails the task.
    record_task_review_rejected("t-001", 1).await.unwrap();
    let task = &list_tasks().await.unwrap()[0];
    assert_eq!((task.status.as_str(), task.review_cycles), ("failed", 1));

    restart_failed_task("t-001").await.unwrap();
    let task = &list_tasks().await.unwrap()[0];
    assert_eq!(task.status, "addressing");
    assert_eq!(task.review_cycles, 0);

    teardown(previous);
}

#[tokio::test]
async fn one_milestone_has_one_task_at_work() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let (_dir, previous) = setup_project().await;
    set("t-001", TaskStatus::Failed, Some("m1.0")).await;
    for status in [
        TaskStatus::Pending,
        TaskStatus::Reviewing,
        TaskStatus::Complete,
    ] {
        set("t-002", status, Some("m1.0")).await;
        let refusal = refusal().await;
        assert!(refusal.contains("t-002 works on the same"), "{refusal}");
    }

    // Neither another milestone nor another failed task is in the way.
    set("t-002", TaskStatus::Failed, Some("m1.0")).await;
    set("t-003", TaskStatus::Pending, Some("m2.0")).await;
    set("t-004", TaskStatus::Pending, None).await;
    restart_failed_task("t-001").await.unwrap();

    teardown(previous);
}
