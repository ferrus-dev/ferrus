//! What Git does for the user: one thing at a time, beside the loop of the bridge.

use super::{
    run::{self, Refusal, Stopped},
    synchronize, uncommitted,
};
use crate::{hq::bridge::working_files, nano::tools::Cancellation};
use anyhow::{Result, anyhow, ensure};
use ferrus::bridge::{Answer, ChangedFile, GitAction, GitWork};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::task::JoinHandle;

/// How often to look whether the files are changed.
const LOOK: Duration = Duration::from_millis(50);

/// What the user has asked for.
pub(in crate::hq::bridge) enum Order {
    Commit {
        files: Vec<ChangedFile>,
        message: String,
    },
    Fetch,
    Pull,
    Push,
}

impl Order {
    fn action(&self) -> GitAction {
        match self {
            Self::Commit { .. } => GitAction::Commit,
            Self::Fetch => GitAction::Fetch,
            Self::Pull => GitAction::Pull,
            Self::Push => GitAction::Push,
        }
    }
}

type Shown = Arc<Mutex<Option<GitWork>>>;

#[derive(Default)]
pub(in crate::hq::bridge) struct Work {
    shown: Shown,
    running: Option<(Cancellation, JoinHandle<()>)>,
}

impl Work {
    pub(in crate::hq::bridge) fn shown(&self) -> Option<GitWork> {
        let shown = self.shown.lock();
        shown.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// `done` gets what came of it.
    pub(in crate::hq::bridge) fn start(
        &mut self,
        order: Order,
        root: PathBuf,
        data_dir: PathBuf,
        done: impl FnOnce(Result<Answer>) + Send + 'static,
    ) -> Result<()> {
        ensure!(
            self.shown().is_none(),
            "Git is still busy. Wait until it is done, or stop it."
        );
        let job = Job {
            root,
            data_dir,
            stop: Cancellation::default(),
            shown: self.shown.clone(),
            action: order.action(),
        };
        job.show(None);
        let stop = job.stop.clone();
        let running = tokio::spawn(async move {
            let result = match order {
                Order::Commit { files, message } => {
                    uncommitted::commit(&job, files, &message).await
                }
                Order::Fetch => synchronize::fetch(&job).await,
                Order::Pull => synchronize::pull(&job).await,
                Order::Push => synchronize::push(&job).await,
            };
            *job.shown.lock().unwrap_or_else(PoisonError::into_inner) = None;
            done(answer(job.action, result));
        });
        self.running = Some((stop, running));
        Ok(())
    }

    /// Tell Git to end. The answer to what it was doing follows.
    pub(in crate::hq::bridge) fn cancel(&self) {
        if let Some((stop, _)) = &self.running {
            stop.cancel();
        }
    }

    /// Wait until Git is gone. Files that it is changing are changed whole.
    pub(in crate::hq::bridge) async fn stop(&mut self) {
        self.cancel();
        if let Some((_, running)) = self.running.take() {
            let _ = running.await;
        }
    }
}

fn answer(action: GitAction, result: Result<String>) -> Result<Answer> {
    let done = |text, stopped| Ok(Answer::GitDone { text, stopped });
    let error = match result {
        Ok(text) => return done(text, false),
        Err(error) if error.is::<Stopped>() => return done(format!("{error}."), true),
        Err(error) => error,
    };
    let Some(Refusal(said)) = error.downcast_ref() else {
        return Err(error);
    };
    let what = match action {
        GitAction::Commit => "commit",
        GitAction::Fetch => "fetch",
        GitAction::Pull => "pull",
        GitAction::Push => "push",
    };
    let advice = advice(said).map(|advice| format!("{advice}\n\n"));
    let advice = advice.unwrap_or_default();
    Err(match said.is_empty() {
        true => anyhow!("Git could not {what}, and did not say why."),
        false => anyhow!("Git could not {what}. {advice}It said:\n{said}"),
    })
}

/// What to do about an error that Git explains in its own terms.
fn advice(said: &str) -> Option<&'static str> {
    let has = |texts: &[&str]| texts.iter().any(|text| said.contains(text));
    let sign_in = [
        "Authentication failed",
        "could not read Username",
        "could not read Password",
        "Permission denied (",
        "Host key verification failed",
        "terminal prompts disabled",
    ];
    if has(&sign_in) {
        return Some(
            "The server did not accept you. Ferrus uses the sign-in that Git has, and never asks for a password: run the same in a terminal once.",
        );
    }
    has(&["(fetch first)", "(non-fast-forward)"])
        .then_some("The server has commits that you do not have. Pull first.")
}

/// One thing that Git does, and the way to say how far it is.
pub(super) struct Job {
    pub(super) root: PathBuf,
    data_dir: PathBuf,
    stop: Cancellation,
    shown: Shown,
    action: GitAction,
}

impl Job {
    fn show(&self, progress: Option<String>) {
        let (action, mut shown) = (
            self.action,
            self.shown.lock().unwrap_or_else(PoisonError::into_inner),
        );
        *shown = Some(GitWork { action, progress });
    }

    /// Run Git until it is done, or until the user stops it.
    pub(super) async fn git(&self, root: &Path, arguments: &[&str], input: Vec<u8>) -> Result<()> {
        let tell = |line: &str| self.show(Some(line.to_owned()));
        run::run(root, arguments, input, &self.stop, tell).await
    }

    /// Run Git while it changes files: a part of that would be of no use. It can be stopped once
    /// `is_whole`, when only the hooks of the user are left.
    pub(super) async fn git_whole(
        &self,
        arguments: &[&str],
        is_whole: fn(&Path) -> Result<bool>,
    ) -> Result<()> {
        ensure!(!self.stop.is_cancelled(), Stopped);
        self.show(Some("Changing your files".into()));
        let late = Cancellation::default();
        let watch = async {
            self.stop.cancelled().await;
            while !self.ask(is_whole).await.unwrap_or(false) {
                tokio::time::sleep(LOOK).await;
            }
            late.cancel();
            std::future::pending().await
        };
        tokio::select! {
            result = run::run(&self.root, arguments, Vec::new(), &late, |_| {}) => match result {
                Err(error) if error.is::<Stopped>() => Ok(()),
                result => result,
            },
            () = watch => Ok(()),
        }
    }

    /// Ask Git something short.
    pub(super) async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&Path) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || question(&root)).await?
    }

    /// Nobody else changes the files of the user while this is held.
    pub(super) async fn files(
        &self,
    ) -> Result<crate::server::tools::approve::CanonicalApprovalLock> {
        working_files(&self.data_dir, "Try again when that is done.").await
    }
}

#[cfg(test)]
#[path = "work_tests.rs"]
mod work_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_of_git_comes_with_what_to_do() {
        let said = |text: &str| {
            let error = answer(GitAction::Push, Err(Refusal(text.into()).into()));
            error.unwrap_err().to_string()
        };
        let rejected = said(" ! [rejected] main -> main (fetch first)");
        assert!(rejected.starts_with("Git could not push. The server has commits"));
        assert!(rejected.ends_with("It said:\n ! [rejected] main -> main (fetch first)"));
        assert!(said("git@a.invalid: Permission denied (publickey).").contains("in a terminal"));
        assert_eq!(said("no"), "Git could not push. It said:\nno");
        assert_eq!(said(""), "Git could not push, and did not say why.");
        assert!(answer(GitAction::Push, Err(Stopped.into())).is_ok());
    }
}
