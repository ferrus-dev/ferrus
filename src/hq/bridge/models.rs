//! The commands of the frontend that are about models: the providers of the project, a sign-in, and the
//! model of a conversation.

use super::{
    Bridge,
    provider::{self, apart, github},
};
use crate::nano::{accounts, agent};
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{Answer, ModelChoice, Provider, USER_SERVER};
use std::{
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::oneshot;

/// A GitHub account on its way into the project.
#[derive(Clone, Default)]
pub(super) struct SignIn(Arc<Mutex<SignInState>>);

impl SignIn {
    /// The last state ends, unless the caller goes on with it.
    fn set(&self, state: SignInState) -> SignInState {
        let mut now = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut now, state)
    }
}

#[derive(Default)]
enum SignInState {
    #[default]
    None,
    Started(github::Pending),
    /// It ends when this is dropped.
    Waiting {
        _end: oneshot::Sender<()>,
    },
}

impl Bridge {
    /// Do this, and answer with the settings that come of it.
    pub(super) fn with_models(
        &self,
        id: u64,
        work: impl FnOnce(&Path) -> Result<()> + Send + 'static,
    ) -> Option<Result<Answer>> {
        let data_dir = self.data_dir.clone();
        self.spawn(id, async move {
            let settings = apart(move || {
                work(&data_dir)?;
                provider::read(&data_dir)
            });
            let settings = Box::new(settings.await?);
            Ok(Answer::Models { settings })
        })
    }

    /// Get the key of the settings before something needs it on the loop. The Keychain may ask the user.
    pub(super) async fn unlock(&self) -> Result<()> {
        let data_dir = self.data_dir.clone();
        apart(move || provider::load(&data_dir).map(|_| ())).await
    }

    /// Do the same without anybody waiting for it, so that the state of the project can have what depends
    /// on it.
    pub(super) fn unlock_ahead(&self) {
        let file = accounts::file(&self.data_dir);
        // What is wrong is said where it matters.
        drop(tokio::task::spawn_blocking(move || accounts::load(&file)));
        agent::use_providers_of(&self.data_dir);
    }

    /// GitHub may take long to answer, and the bridge goes on meanwhile.
    pub(super) fn start_sign_in(&self, id: u64) -> Option<Result<Answer>> {
        let state = self.sign_in.clone();
        state.set(SignInState::None);
        self.spawn(id, async move {
            let (sign_in, pending) = github::start().await?;
            state.set(SignInState::Started(pending));
            Ok(Answer::SignIn { sign_in })
        })
    }

    pub(super) fn finish_sign_in(&self, id: u64, provider: Provider) -> Option<Result<Answer>> {
        let (_end, ended) = oneshot::channel();
        let SignInState::Started(pending) = self.sign_in.set(SignInState::Waiting { _end }) else {
            self.sign_in.set(SignInState::None);
            return Some(Err(anyhow::anyhow!("Start the sign-in first")));
        };
        let data_dir = self.data_dir.clone();
        self.spawn(id, async move {
            let token = tokio::select! {
                _ = ended => bail!("The sign-in was stopped"),
                token = pending.finish() => token?,
            };
            let place = data_dir.clone();
            let save = move || provider::save_sign_in(&place, provider, token);
            let provider = apart(save).await?;
            let settings = Box::new(provider::list(&data_dir, Some(provider)).await?);
            Ok(Answer::Models { settings })
        })
    }

    pub(super) fn stop_sign_in(&self) {
        self.sign_in.set(SignInState::None);
    }

    /// Only this session changes its model: the queue and other conversations keep theirs.
    pub(super) async fn choose_model(
        &mut self,
        run_id: &str,
        choice: &ModelChoice,
    ) -> Result<Answer> {
        let mut chosen = provider::chosen(choice)?;
        let shown = self.shown.as_ref().filter(|shown| shown.run_id == run_id);
        let now = shown.and_then(|shown| shown.model.as_ref());
        // A session knows the providers of the project only if it started with them.
        let has_others = accounts::file(&self.data_dir).exists()
            && now.is_none_or(|now| !now.provider.is_empty());
        if has_others {
            let data_dir = self.data_dir.clone();
            let (accounts, _) = apart(move || provider::load(&data_dir)).await?;
            let id = chosen.provider.as_deref().unwrap_or_default();
            accounts
                .account(id)
                .context("The provider of this model is gone")?;
        } else {
            let provider = chosen.provider.take();
            ensure!(
                provider.is_none_or(|id| id == USER_SERVER),
                "This chat uses the server of ~/.ferrus/nano.toml. Save the models in Settings, and start a new chat to use this one."
            );
        }

        self.live_control(run_id)?.choose(chosen)?;
        Ok(Answer::Done)
    }
}
