//! Tests for a run after the user started a failed task again.

use super::*;

#[tokio::test]
async fn a_restarted_task_takes_nothing_over_from_the_failed_phase() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let f = Fixture::new().await;
    let session = FerrusSession::bind(f.launch()).await.unwrap();
    session.claim().await.unwrap();
    previous_run(&f, "old-command");
    previous_intent(&f, "old-command", "exec", None, true);
    f.connection()
        .execute(
            "INSERT INTO events (type, payload_json, created_at) VALUES ('task_restarted', ?1, '2026-01-02')",
            [json!({"task_id":TASK, "last_run_id":"old-command"}).to_string()],
        )
        .unwrap();
    let workspace =
        workspace::Workspace::new(session.workspace(), workspace::Limits::default()).unwrap();

    // Without the restart, the unknown command fails the task again.
    let recovery = crate::nano::resume::recover_previous(&session, &workspace)
        .await
        .unwrap()
        .unwrap();
    assert!(
        recovery.note.contains("started it again"),
        "{}",
        recovery.note
    );
    assert_eq!(recovery.budget, Budget::default());
    assert_eq!(session.status().await.unwrap().status, "executing");
}
