//! A failed task that the user starts again.

use super::*;

/// Give a failed task a new work phase: its allowances are whole again, and its worktree stays as
/// the last run left it. After a review it goes on from there, with the reviewer's notes.
pub(crate) async fn restart_failed_task(task_id: &str) -> Result<()> {
    let database_path = current_database_path().await?;
    let task_id = task_id.to_string();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut connection = open_runtime_database(&database_path)?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        restart_in_transaction(&transaction, &task_id)?;
        transaction.commit()?;
        Ok(())
    })
    .await?
}

fn restart_in_transaction(transaction: &Transaction<'_>, task_id: &str) -> Result<()> {
    let found: Option<(String, Option<String>, u32)> = transaction
        .query_row(
            "SELECT status, failure_reason, review_cycles FROM tasks WHERE id = ?1",
            [task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let (status, failure, review_cycles) =
        found.ok_or_else(|| anyhow::anyhow!("There is no task {task_id}"))?;
    anyhow::ensure!(
        status == TaskStatus::Failed.as_str(),
        "Task {task_id} is {status}. Only a failed task can be started again."
    );

    let other: Option<String> = transaction
        .query_row(
            r#"
            SELECT other.id FROM tasks other JOIN tasks failed
              ON other.spec_path = failed.spec_path AND other.milestone_id = failed.milestone_id
            WHERE failed.id = ?1 AND other.id <> ?1 AND other.status NOT IN (?2, ?3)
            ORDER BY other.id LIMIT 1
            "#,
            params![
                task_id,
                TaskStatus::Failed.as_str(),
                TaskStatus::Reset.as_str()
            ],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(other) = other {
        anyhow::bail!("Task {other} works on the same milestone, so {task_id} stays as it is.");
    }

    let running: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ?1 \
         AND status IN ('running', 'checking', 'reviewing'))",
        [task_id],
        |row| row.get(0),
    )?;
    anyhow::ensure!(
        !running,
        "The last run of {task_id} is still ending. Try again in a moment."
    );

    let next = if review_cycles > 0 {
        TaskStatus::Addressing
    } else {
        TaskStatus::Pending
    };
    transaction.execute(
        r#"
        UPDATE tasks
        SET status = ?1, paused_status = NULL, failure_reason = NULL,
            check_retries = 0, review_cycles = 0, executor_dispatches = 0,
            awaiting_human_by = NULL, awaiting_human_status = NULL, human_answer_recorded = 0,
            repository_view_tree_algorithm = NULL,
            repository_view_tree_digest = NULL,
            repository_view_lifecycle = 'mutable',
            claimed_by = NULL, lease_until = NULL, last_heartbeat = NULL
        WHERE id = ?2
        "#,
        params![next.as_str(), task_id],
    )?;
    let last_run: Option<String> = transaction
        .query_row(
            "SELECT id FROM runs WHERE task_id = ?1 ORDER BY rowid DESC LIMIT 1",
            [task_id],
            |row| row.get(0),
        )
        .optional()?;
    // Nano takes later runs for the present phase, and does not go back to earlier ones.
    insert_event_in_transaction(
        transaction,
        None,
        "task_restarted",
        &serde_json::json!({
            "task_id": task_id,
            "status": next.as_str(),
            "failure_reason": failure,
            "last_run_id": last_run,
        }),
    )
}
