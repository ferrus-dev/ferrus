//! Sessions that review a whole specification.

use super::*;

#[tokio::test]
async fn a_review_reads_the_changes_between_integrations() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let mode = DefinitionMode::SpecReview;
    let fixture = Fixture::new(mode).await;
    let (mut tools, _journal) = fixture.tools(mode).await;
    tools.scope.spec_path = Some("docs/spec.md".into());
    tools.scope.named = true;
    let read = call(review::CHANGES, json!({}));
    let lock = crate::server::tools::approve::acquire_canonical_approval_lock_at(
        &fixture.data.join("canonical-approval.lock"),
        "t-001",
    )
    .await
    .unwrap();

    let stop = Cancellation::default();
    let wait = std::time::Duration::from_millis(300);
    let waiting = tokio::time::timeout(wait, tools.execute(&read, &stop)).await;
    assert!(waiting.is_err(), "it did not wait: {waiting:?}");
    stop.cancel();
    let stopped = tools.execute(&read, &stop).await;
    assert!(matches!(
        stopped,
        ToolOutcome::Failed(ToolError::Interrupted)
    ));

    drop(lock);
    let outcome = tools.execute(&read, &Cancellation::default()).await;
    let ToolOutcome::Failed(ToolError::Lifecycle(reason)) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        reason["message"]
            .to_string()
            .contains("before the first task")
    );
}
