//! Start the Executors of tasks: a worktree, then a process. The bridge does not wait for the worktree, and
//! gives up on a task whose Executor cannot be started.

use super::super::*;
use crate::project;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, OwnedMutexGuard},
    task::JoinHandle,
};

/// How often in a row the bridge tries to start an Executor. Another program, such as a virus scanner, can keep
/// a file for a moment.
const ATTEMPTS: u32 = 3;
const PAUSE: Duration = Duration::from_secs(3);
const REASON_CHARS: usize = 1000;

/// The worktrees that the bridge makes beside its other work, one at a time. HQ makes each while it waits, and
/// leaves this empty.
#[derive(Default)]
pub(in crate::hq) struct Worktrees {
    /// Nobody else changes the files of the project while this is held. A round of the bridge has it, until a
    /// worktree begins and takes it along.
    files: Option<OwnedMutexGuard<()>>,
    making: Option<Making>,
    /// A worktree is made, and its Executor can start.
    ready: Arc<Notify>,
    /// The tasks whose Executors could not be started the last time.
    failures: HashMap<String, Failures>,
}

struct Making {
    start: Start,
    work: JoinHandle<Result<ExecutorWorkspace>>,
}

/// The Executor to be started.
struct Start {
    name: String,
    prompt: String,
    index: u32,
    task_id: String,
}

struct Failures {
    count: u32,
    last: Instant,
}

impl Worktrees {
    /// This round has begun a worktree, so it starts no other Executor.
    pub(super) fn is_busy(&self) -> bool {
        self.making.is_some()
    }

    /// It is too early to try this task again.
    pub(super) fn is_resting(&self, task_id: &str) -> bool {
        let failures = self.failures.get(task_id);
        failures.is_some_and(|failures| failures.last.elapsed() < PAUSE)
    }

    pub(super) fn failures(&self, task_id: &str) -> u32 {
        self.failures
            .get(task_id)
            .map_or(0, |failures| failures.count)
    }

    pub(in crate::hq) fn ready(&self) -> Arc<Notify> {
        self.ready.clone()
    }

    /// The user has turned the queue on, so each task gets all of its attempts.
    pub(in crate::hq) fn forget_failures(&mut self) {
        self.failures.clear();
    }
}

impl HqContext {
    /// A round of the scheduler that does not wait for the worktree it begins. `files` is held until that is
    /// made, and until then there can be no other round: an integration would change the files too.
    pub(in crate::hq) async fn reconcile_beside(
        &mut self,
        files: OwnedMutexGuard<()>,
    ) -> Result<()> {
        self.worktrees.files = Some(files);
        let round = async {
            self.launch_prepared().await?;
            self.reconcile_runtime_schedule().await
        };
        let result = round.await;
        self.worktrees.files = None;
        result
    }

    /// Wait for the worktree that is being made. Stopping it halfway would leave a broken one.
    pub(in crate::hq) async fn finish_worktree(&mut self) {
        if let Some(making) = self.worktrees.making.take() {
            let _ = making.work.await;
        }
    }

    pub(in crate::hq) async fn spawn_headless_executor_for_task(
        &mut self,
        name: &str,
        prompt: &str,
        index: u32,
        task_id: &str,
    ) -> Result<()> {
        let start = Start {
            name: name.to_owned(),
            prompt: prompt.to_owned(),
            index,
            task_id: task_id.to_owned(),
        };
        if self.worktrees.files.is_some() {
            return self.begin(start).await;
        }

        if !self.may_start(&start).await? {
            return Ok(());
        }

        let workspace = prepare(task_id).await?;
        self.launch(start, workspace).await
    }

    /// An Executor could not even begin, as without a model. That holds for each task, so the bridge stops its
    /// queue instead of failing them one after another.
    pub(super) fn report_start_error(&self, text: &str, error: anyhow::Error) -> Result<()> {
        if self.worktrees.files.is_some() {
            return Err(error);
        }

        self.display.error(format!("{text}: {error:#}"));
        Ok(())
    }

    /// Whether the slot is free and the task has dispatches left. One that has none fails.
    async fn may_start(&mut self, start: &Start) -> Result<bool> {
        if !self.prepare_headless_slot(&start.name).await {
            return Ok(false);
        }

        self.executor_agent()?
            .validate_headless_launch(ROLE_EXECUTOR, DEFAULT_AGENT_INDEX)?;

        // Gate the dispatch against the per-work-phase budget before committing
        // to any setup. This bounds the respawn loop of a session that keeps
        // exiting without reaching review. The counter itself is incremented
        // only after the session actually starts, so a failed worktree/process
        // setup does not burn the budget.
        let task_id = &start.task_id;
        let max_dispatches = Config::load().await?.limits.max_executor_dispatches;
        if let project::ExecutorDispatchOutcome::LimitExceeded { dispatches } =
            project::enforce_executor_dispatch_limit(task_id, max_dispatches).await?
        {
            self.display.error(format!(
                "Task {task_id} reached the executor dispatch limit ({dispatches}/{max_dispatches}) \
                 for this work phase without reaching review.\n\nState is now Failed. Inspect with \
                 /tasks; adjust limits.max_executor_dispatches or refine the task before retrying."
            ));
            return Ok(false);
        }

        Ok(true)
    }

    /// Have the worktree made beside the bridge. A later round starts the Executor in it.
    async fn begin(&mut self, start: Start) -> Result<()> {
        if !self.may_start(&start).await? {
            return Ok(());
        }

        let (files, ready) = (self.worktrees.files.take(), self.worktrees.ready.clone());
        let task_id = start.task_id.clone();
        let work = tokio::spawn(async move {
            let workspace = prepare(&task_id).await;
            drop(files);
            // After a failure the next round comes by itself, and not at once.
            if workspace.is_ok() {
                ready.notify_one();
            }
            workspace
        });
        self.worktrees.making = Some(Making { start, work });
        Ok(())
    }

    async fn launch_prepared(&mut self) -> Result<()> {
        let Some(Making { start, work }) = self.worktrees.making.take() else {
            return Ok(());
        };
        let task_id = start.task_id.clone();
        let launched = async {
            let workspace = work.await??;
            if self.prepare_headless_slot(&start.name).await {
                self.launch(start, workspace).await?;
            }
            Ok(())
        };
        match launched.await {
            Ok(()) => {
                self.worktrees.failures.remove(&task_id);
                Ok(())
            }
            Err(error) => self.record_failed_start(&task_id, &error).await,
        }
    }

    async fn launch(&mut self, start: Start, workspace: ExecutorWorkspace) -> Result<()> {
        let mut env = vec![
            (ENV_AGENT_ID, start.name.clone()),
            (ENV_TASK_ID, start.task_id.clone()),
        ];
        if let Some(baseline_tree) = workspace.baseline_tree {
            env.push((ENV_BASELINE_TREE, baseline_tree));
        }

        let handle = agent_manager::spawn_headless_executor_with_env(
            self.executor_agent()?.as_ref(),
            &start.name,
            &start.prompt,
            start.index,
            self.debug,
            env,
            Some(agent_manager::HeadlessWorkspace {
                workspace_dir: workspace.workspace_dir,
                project_root: workspace.project_root,
            }),
        )
        .await?;
        self.store_headless_handle(&start.name, handle);

        // The session is now running: account for this dispatch against the
        // per-work-phase budget. Done last so setup failures don't consume it.
        let dispatches = project::record_executor_dispatch(&start.task_id).await?;
        tracing::debug!(task_id = start.task_id, dispatches, "executor dispatch");
        Ok(())
    }

    fn executor_agent(&self) -> Result<Arc<dyn ExecutorAgent>> {
        self.executor
            .clone()
            .context("Executor agent is not configured")
    }

    /// Let the other tasks go first, and fail this one when it was tried often enough. Its page says why, and the
    /// user can start it again.
    async fn record_failed_start(&mut self, task_id: &str, error: &anyhow::Error) -> Result<()> {
        tracing::warn!(task_id, ?error, "failed to start an Executor");
        let count = self.worktrees.failures(task_id) + 1;
        if count < ATTEMPTS {
            let last = Instant::now();
            let failures = Failures { count, last };
            self.worktrees.failures.insert(task_id.into(), failures);
            return Ok(());
        }

        self.worktrees.failures.remove(task_id);
        let reason = format!("Nano could not be started on this task. {error:#}");
        let reason: String = reason.chars().take(REASON_CHARS).collect();
        project::record_task_start_failed(task_id, &reason).await?;
        self.display.error(format!("{task_id} failed. {reason}"));
        Ok(())
    }
}

/// The worktree of a task, and the graph that goes with it.
async fn prepare(task_id: &str) -> Result<ExecutorWorkspace> {
    let workspace = prepare_executor_workspace(task_id).await?;
    let _ = crate::repository_graph_runtime::schedule_task_baseline_pin(
        task_id,
        &workspace.workspace_dir,
        workspace.baseline_tree.as_deref(),
    )
    .await;
    Ok(workspace)
}
