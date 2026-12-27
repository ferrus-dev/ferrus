//! Conversations the user no longer wants in the list: put aside, or removed for good.

use super::*;
use std::path::Path;

/// Beside the journal, so it goes with it.
const ARCHIVED: &str = "archived";

pub(super) fn is_archived(journal: &Path) -> bool {
    journal.with_file_name(ARCHIVED).exists()
}

impl Bridge {
    pub(super) async fn archive_conversation(
        &mut self,
        run_id: &str,
        archived: bool,
    ) -> Result<Answer> {
        let mark = self.ended(run_id).await?.with_file_name(ARCHIVED);
        if archived {
            tokio::fs::write(&mark, "").await
        } else {
            tokio::fs::remove_file(&mark).await
        }
        .or_else(|error| match error.kind() {
            std::io::ErrorKind::NotFound if !archived => Ok(()),
            _ => Err(error),
        })
        .context("Cannot change the list of conversations")?;
        Ok(Answer::Done)
    }

    pub(super) async fn delete_conversation(&mut self, run_id: &str) -> Result<Answer> {
        let journal = self.ended(run_id).await?;
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.run_id == run_id)
        {
            self.shown = None;
        }

        let session = journal.parent().context("The conversation has no place")?;
        tokio::fs::remove_dir_all(session)
            .await
            .context("Cannot remove the conversation")?;
        Ok(Answer::Done)
    }

    /// The journal of a conversation that no process writes any more. The runs of tasks are not
    /// conversations: what they did belongs to their task.
    async fn ended(&mut self, run_id: &str) -> Result<PathBuf> {
        let journal = project::journal(&self.data_dir, run_id)?;
        let live = self.ctx.headless.iter().find(|(_, handle)| {
            handle.run_id.as_deref() == Some(run_id) && handle.task_id.is_none()
        });
        let ours = live.map(|(name, _)| name.clone());
        if let Some(name) = &ours {
            self.end_conversation(name).await?;
        }

        crate::project::recover_runtime_state().await?;
        let runs = crate::project::list_runs(i64::MAX as usize).await?;
        let run = runs
            .iter()
            .find(|run| run.id == run_id && run.task_id == project::TASKLESS)
            .filter(|run| project::is_nano(run) && journal.is_file())
            .context("There is no such conversation")?;
        anyhow::ensure!(
            ours.is_some() || run.status != "running",
            "Another Ferrus has this conversation open. End it there first."
        );
        Ok(journal)
    }
}
