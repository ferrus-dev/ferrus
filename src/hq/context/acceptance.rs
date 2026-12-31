//! Accept submissions without a Reviewer: the host integrates them with the checks, the merge, and the
//! rollback of an approval.

use super::super::*;
use crate::{
    checks::runner::Interrupted,
    nano::tools::Cancellation,
    project,
    server::tools::{approve, reject},
    state::store,
};
use std::time::Duration;

/// The claim is renewed while the work goes on. After a crash another host waits for no longer.
const CLAIM_SECS: u64 = 60;
const RENEWAL: Duration = Duration::from_secs(20);
/// A check that never ends must not keep a closed host running. After this it is stopped.
#[cfg(feature = "bridge")]
const FAREWELL: Duration = Duration::from_secs(10 * 60);
const REASON_CHARS: usize = 600;

impl HqContext {
    /// Start to integrate what Executors submitted. The work goes on beside the scheduler, since it
    /// runs the checks of the project.
    pub(super) async fn accept_submissions(&mut self, tasks: &[TaskRecord]) -> Result<()> {
        self.acceptances.retain(|_, work| !work.is_finished());
        if !tasks.iter().any(is_submitted) {
            return Ok(());
        }

        let now = chrono::Utc::now();
        // An Executor that submitted is still in its worktree until its process ends.
        let live = project::live_active_run_task_ids().await?;
        for task in tasks.iter().filter(|task| is_submitted(task)) {
            let host = host_id(&task.id);
            if self.acceptances.contains_key(&task.id)
                || task_claim_blocks_spawn(task, &host, now, &live)
            {
                continue;
            }

            let (id, display) = (task.id.clone(), self.display.clone());
            let stop = self.stop_acceptances.clone();
            let work = tokio::spawn(async move {
                if let Err(error) = accept(&id, &host, &stop).await {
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
        self.finish_acceptances_within(FAREWELL).await;
    }

    #[cfg(feature = "bridge")]
    async fn finish_acceptances_within(&mut self, patience: Duration) {
        let work = futures_util::future::join_all(self.acceptances.drain().map(|(_, work)| work));
        tokio::pin!(work);
        if tokio::time::timeout(patience, &mut work).await.is_ok() {
            return;
        }

        tracing::warn!("stopping the checks of an integration that takes too long");
        self.stop_acceptances.cancel();
        // It puts the files of the user back first. The task is integrated after the next start.
        work.await;
    }
}

/// Whether the work of the task waits for the host, or is on its way into the project.
pub(super) fn is_submitted(task: &TaskRecord) -> bool {
    task.status == project::TaskStatus::Reviewing.as_str()
}

/// Another process with this project open is another host.
fn host_id(task_id: &str) -> String {
    format!("host:ferrus:{}:{task_id}", std::process::id())
}

async fn accept(task_id: &str, host: &str, stop: &Cancellation) -> Result<()> {
    // The list of the scheduler may be older than the end of the last integration. A claim on a task that went back
    // by then would keep its Executor out.
    let claim = project::claim_review_task_by_id(task_id, host, CLAIM_SECS).await?;
    if matches!(claim, project::ReadyTaskClaim::NoAvailable) {
        return Ok(());
    }

    let work = integrate(task_id, host, stop);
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
async fn integrate(task_id: &str, host: &str, stop: &Cancellation) -> Result<()> {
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
    let patch = store::read_patch_for_run_dir(&context.run_dir).await?;
    let unresolved = approve::files_with_marks(&patch);
    if !unresolved.is_empty() {
        let config = Config::load().await?;
        let notes = format!(
            "# The submission still has conflicts\n\nRemove the marks `<<<<<<<`, `=======`, and `>>>>>>>` from these files, keep what both sides want, and submit again.\n\n{}",
            list(&unresolved)
        );
        reject::run_for_context(context, notes, config, None).await?;
        return Ok(());
    }

    let approval = approve::run_until(context.clone(), root.clone(), None, Some(stop));
    let Err(error) = approval.await else {
        return Ok(());
    };
    if error.is::<Interrupted>() {
        tracing::info!(
            task_id,
            "the integration was stopped, and its changes taken back"
        );
        return Ok(());
    }

    let run_dir = context.run_dir.clone();
    let report = plain(&store::read_integration_error_for_run_dir(&run_dir).await?);
    if error.is::<approve::SubmissionMisfit>() {
        let config = Config::load().await?;
        // Without this the Executor could not correct a conflict, but a failed check it might.
        let conflicts = match renew_executor_workspace(&context, &root).await {
            Ok(conflicts) => Some(conflicts),
            Err(error) => {
                tracing::error!(
                    task_id,
                    ?error,
                    "failed to bring the project into a worktree"
                );
                None
            }
        };
        let notes = notes(&report, conflicts.as_deref());
        // The Executor and the user read it as the reason why the task came back. They may do so as soon as the
        // task has its new status, so the report is gone before that.
        store::clear_integration_error_for_run_dir(&run_dir).await?;
        reject::run_for_context(context, notes, config, None).await?;
        return Ok(());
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

/// What the Executor reads. `conflicts` is `None` when its worktree is as it was.
fn notes(report: &str, conflicts: Option<&[String]>) -> String {
    let what = match conflicts {
        None => {
            "It passed the checks in this worktree, but not together with the present files of the project. Correct what is reported here, and submit again.".to_owned()
        }
        Some([]) => {
            "It passed the checks in this worktree, but not together with the present files of the project. This worktree has them now, with your work in them, so the checks report the same here. Correct that, and submit again.".to_owned()
        }
        Some(files) => format!(
            "The project changed meanwhile, in the same places as your work. This worktree has the present files now, with your work merged into them. These files have conflicts:\n\n{}\nFrom `<<<<<<<` to `=======` is what the project has, and from there to `>>>>>>>` what you wrote. Keep what both want, and remove the marks. Have its tool write a generated file, such as a lock file, anew. Then run the checks, and submit again.",
            list(files)
        ),
    };
    format!("# The submission was not integrated\n\n{what}\n\n{report}\n")
}

fn list(files: &[impl AsRef<str>]) -> String {
    let lines = files.iter().map(|file| format!("- `{}`\n", file.as_ref()));
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leaving before the files of the user are back would keep changes that nobody accepted.
    #[cfg(feature = "bridge")]
    #[tokio::test]
    async fn an_integration_that_takes_too_long_is_stopped_and_waited_for() {
        let (_state, state) = tokio::sync::watch::channel(None);
        let (messages, _shown) = tokio::sync::mpsc::unbounded_channel();
        let mut ctx = HqContext::new(state, Display(messages), false);
        let is_back = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stop, put_back) = (ctx.stop_acceptances.clone(), is_back.clone());
        let work = tokio::spawn(async move {
            stop.cancelled().await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            put_back.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        ctx.acceptances.insert("t-001".into(), work);
        ctx.finish_acceptances_within(Duration::from_millis(20))
            .await;
        assert!(is_back.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// The scheduler can have read its list before the last integration gave the task back.
    #[tokio::test]
    async fn a_task_that_went_back_is_left_to_its_executor() {
        let _guard = crate::test_support::cwd_lock().lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let previous = std::env::current_dir().unwrap();
        std::env::set_current_dir(directory.path()).unwrap();
        std::fs::create_dir_all(".ferrus/tasks").unwrap();
        let data_dir = directory.path().join(".ferrus/data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let project = project::LocalProjectRef {
            project_id: "test".into(),
            name: "test".into(),
            data_dir: data_dir.to_string_lossy().into_owned(),
        };
        std::fs::write(
            ".ferrus/project.toml",
            toml::to_string_pretty(&project).unwrap(),
        )
        .unwrap();
        let status = project::TaskStatus::Addressing;
        project::record_task_status("t-001", ".ferrus/tasks/t-001.md", status)
            .await
            .unwrap();

        let accepted = accept("t-001", &host_id("t-001"), &Cancellation::default()).await;
        let tasks = project::list_tasks().await.unwrap();
        std::env::set_current_dir(previous).unwrap();
        accepted.unwrap();
        assert_eq!(tasks[0].status, "addressing");
        assert_eq!(tasks[0].claimed_by, None);
    }

    #[test]
    fn the_executor_reads_the_report_and_no_advice_for_a_reviewer() {
        let text = notes(
            &plain(
                "# Integration Error\n\nTask: t-001\n\nconfigured checks failed\n\nSuggested next step: call `/reject`.\n",
            ),
            None,
        );
        assert!(text.contains("configured checks failed") && text.contains("submit again"));
        assert!(!text.contains("/reject") && !text.contains("# Integration Error"));
    }
}
