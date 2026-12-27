//! Accept submissions without a Reviewer: the host integrates them with the checks, the merge, and the
//! rollback of an approval.

use super::super::*;
use crate::{
    project,
    server::tools::{approve, reject},
    state::store,
};
use std::time::Duration;

/// The claim is renewed while the work goes on. After a crash another host waits for no longer.
const CLAIM_SECS: u64 = 60;
const RENEWAL: Duration = Duration::from_secs(20);
/// A check that never ends must not keep a closed host running.
#[cfg(feature = "bridge")]
const FAREWELL: Duration = Duration::from_secs(10 * 60);
const REASON_CHARS: usize = 600;

impl HqContext {
    /// Start to integrate what Executors submitted. The work goes on beside the scheduler, since it
    /// runs the checks of the project.
    pub(super) async fn accept_submissions(&mut self, tasks: &[TaskRecord]) -> Result<()> {
        self.acceptances.retain(|_, work| !work.is_finished());
        let submitted = |task: &&TaskRecord| task.status == project::TaskStatus::Reviewing.as_str();
        if !tasks.iter().any(|task| submitted(&task)) {
            return Ok(());
        }

        let now = chrono::Utc::now();
        // An Executor that submitted is still in its worktree until its process ends.
        let live = project::live_active_run_task_ids().await?;
        for task in tasks.iter().filter(submitted) {
            let host = host_id(&task.id);
            if self.acceptances.contains_key(&task.id)
                || task_claim_blocks_spawn(task, &host, now, &live)
            {
                continue;
            }

            let (id, path, display) = (task.id.clone(), task.path.clone(), self.display.clone());
            let work = tokio::spawn(async move {
                if let Err(error) = accept(&id, &path, &host).await {
                    display.error(format!("Cannot integrate {id}: {error:#}"));
                }
            });
            self.acceptances.insert(task.id.clone(), work);
        }

        Ok(())
    }

    /// Wait for the integrations that have begun: stopping one in its checks would leave its changes in
    /// the files of the user, accepted by nobody.
    #[cfg(feature = "bridge")]
    pub(in crate::hq) async fn finish_acceptances(&mut self) {
        let work = futures_util::future::join_all(self.acceptances.drain().map(|(_, work)| work));
        if tokio::time::timeout(FAREWELL, work).await.is_err() {
            tracing::warn!("gave up on an integration that does not end");
        }
    }
}

/// Another process with this project open is another host.
fn host_id(task_id: &str) -> String {
    format!("host:ferrus:{}:{task_id}", std::process::id())
}

async fn accept(task_id: &str, task_path: &str, host: &str) -> Result<()> {
    let claim = project::claim_task(task_id, task_path, host, CLAIM_SECS).await?;
    if matches!(claim, project::TaskClaim::ClaimedByOther { .. }) {
        return Ok(());
    }

    let work = integrate(task_id, host);
    tokio::pin!(work);
    let mut renewal = tokio::time::interval(RENEWAL);
    loop {
        tokio::select! {
            result = &mut work => return result,
            _ = renewal.tick() => {
                if let Err(error) = project::renew_claimed_task_lease(host, CLAIM_SECS).await {
                    tracing::warn!(task_id, ?error, "failed to renew the claim of an integration");
                }
            }
        }
    }
}

/// Integrate one submission. What does not merge or fails the checks goes back to the Executor.
async fn integrate(task_id: &str, host: &str) -> Result<()> {
    let context = project::runtime_task_context_for_agent(host)
        .await?
        .filter(|context| context.task_id == task_id)
        .context("The task is not claimed")?;
    anyhow::ensure!(
        context.status == project::TaskStatus::Reviewing.as_str(),
        "The task is {}",
        context.status
    );
    let root = project::canonical_project_root().await?;
    store::clear_integration_error_for_run_dir(&context.run_dir).await?;
    let Err(error) = approve::run_for_context(context.clone(), root, None).await else {
        return Ok(());
    };

    let run_dir = context.run_dir.clone();
    let report = plain(&store::read_integration_error_for_run_dir(&run_dir).await?);
    if error.is::<approve::SubmissionMisfit>() {
        let config = Config::load().await?;
        reject::run_for_context(context, notes(&report), config, None).await?;
        // The Executor and the user read it as the reason why the task came back.
        return store::clear_integration_error_for_run_dir(&run_dir).await;
    }

    tracing::error!(task_id, error = ?error, "failed to integrate a submission");
    if !report.is_empty() {
        store::write_integration_error_for_run_dir(&run_dir, &report).await?;
    }
    let reason = error.root_cause().to_string();
    let reason: String = reason.chars().take(REASON_CHARS).collect();
    let reason = if error.is::<approve::ApprovalEffectUnknown>() {
        format!(
            "Your files could not be put back after a failed integration. Look at them before you go on. {reason}"
        )
    } else {
        format!("The work is done, but could not be taken into your files. {reason}")
    };
    project::record_task_acceptance_failed(task_id, &reason).await?;
    crate::repository_graph_runtime::release_submitted_tree_pin_for_task_best_effort(task_id).await;
    Ok(())
}

/// The report of an integration without its advice, which is for a Reviewer.
fn plain(report: &str) -> String {
    let lines: Vec<_> = report
        .lines()
        .filter(|line| !line.starts_with("# ") && !line.starts_with("Suggested next step:"))
        .collect();
    lines.join("\n").trim().to_owned()
}

fn notes(report: &str) -> String {
    format!(
        "# The submission was not integrated\n\nIt passed the checks in this worktree, but not together with the present files of the project. Correct what is reported here, and submit again.\n\n{report}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_executor_reads_the_report_and_no_advice_for_a_reviewer() {
        let text = notes(&plain(
            "# Integration Error\n\nTask: t-001\n\nconfigured checks failed\n\nSuggested next step: call `/reject`.\n",
        ));
        assert!(text.contains("configured checks failed") && text.contains("submit again"));
        assert!(!text.contains("/reject") && !text.contains("# Integration Error"));
    }
}
