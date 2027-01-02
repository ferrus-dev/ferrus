//! Serve one project to a graphical frontend over JSON lines on stdio.
//!
//! The bridge drives the same [`HqContext`] as the terminal HQ, with Nano in both roles whatever
//! `ferrus.toml` configures. Opening a project only reads it: agents start when the frontend opens
//! a conversation or runs the queue.

use super::*;
use crate::{
    agents::DefinitionMode,
    config::HqAgentConfig,
    lsp::Question,
    nano::agent::{Role, validate_config},
    server::tools::approve::{CanonicalApprovalLock, acquire_canonical_approval_lock_at},
};
use agent_manager::NativeDefinition;
use ferrus::bridge::{
    self as protocol, Answer, Command as Action, ConversationKind, Event, Level, ProjectState,
    Request,
};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

mod changes;
mod chats;
mod checks;
mod code;
mod comments;
mod git;
mod io;
mod models;
mod project;
mod proposal;
mod provider;
mod replies;
mod servers;
mod sessions;
mod settings;
mod specs;
mod suggestions;
mod transcript;
mod usage;

const TRANSCRIPT_TICK: Duration = Duration::from_millis(100);
const STATE_TICK: Duration = Duration::from_secs(1);
const SCHEDULE_TICK: Duration = Duration::from_secs(2);
const END_TIMEOUT: Duration = Duration::from_secs(10);
/// How long saving a file or a commit waits for an integration or a run of the checks.
const SAVE_TIMEOUT: Duration = Duration::from_secs(2);

struct Bridge {
    ctx: HqContext,
    output: io::Output,
    /// What the window reads, one after another beside the loop: the last answer has to be the newest.
    reads: mpsc::UnboundedSender<BoxFuture<'static, ()>>,
    data_dir: PathBuf,
    root: PathBuf,
    shown: Option<transcript::Shown>,
    queue_running: bool,
    projector: project::Projector,
    checks: checks::Checks,
    git: git::Work,
    /// The state is to be read before the next tick.
    changed: Arc<Notify>,
    usage: usage::Usage,
    code: code::Code,
    suggestions: suggestions::Suggestions,
    sign_in: models::SignIn,
    state: Option<ProjectState>,
    state_error: Option<String>,
    sessions: sessions::Sessions,
}

pub(crate) async fn run(debug: bool) -> Result<()> {
    let registration = crate::project::touch_current_project().await?;
    let root = tokio::fs::canonicalize(&registration.metadata.workspace_dir).await?;
    let (output, writer) = io::Output::spawn();
    output.send(Event::Hello {
        protocol: protocol::VERSION,
        version: env!("CARGO_PKG_VERSION").into(),
        project_id: registration.metadata.id,
        workspace: root.display().to_string(),
    });

    let mut requests = io::requests();
    let (display, mut messages) = mpsc::unbounded_channel();
    let (_, state_rx) = watch::channel(None);
    let changed = Arc::new(Notify::new());
    let (reads, waiting) = mpsc::unbounded_channel();
    tokio::spawn(read_in_order(waiting));
    let mut bridge = Bridge {
        ctx: HqContext::new(state_rx, Display(display), debug),
        code: code::Code::open(root.clone(), &registration.data_dir, output.clone()),
        suggestions: suggestions::Suggestions::new(root.clone(), registration.data_dir.clone()),
        sign_in: models::SignIn::default(),
        output,
        reads,
        data_dir: registration.data_dir,
        root,
        shown: None,
        queue_running: false,
        projector: project::Projector::default(),
        checks: checks::Checks::default(),
        git: git::Work::default(),
        changed: changed.clone(),
        usage: usage::Usage::default(),
        state: None,
        state_error: None,
        sessions: sessions::Sessions::default(),
    };
    bridge.use_nano();
    bridge.unlock_ahead();
    // Each task has the checks. A review of every one costs more than it finds.
    bridge.ctx.reviews_tasks = false;
    let prepared = bridge.ctx.worktrees.ready();

    let mut transcript_tick = interval(TRANSCRIPT_TICK);
    let mut state_tick = interval(STATE_TICK);
    let mut schedule_tick = interval(SCHEDULE_TICK);
    let result = loop {
        tokio::select! {
            request = requests.recv() => match request {
                Some(Ok(request)) => bridge.handle(request).await,
                Some(Err(error)) => break Err(error),
                None => break Ok(()),
            },
            Some(message) = messages.recv() => bridge.relay(message),
            _ = transcript_tick.tick() => bridge.follow_transcript(),
            _ = state_tick.tick() => bridge.refresh().await,
            () = changed.notified() => bridge.refresh().await,
            _ = schedule_tick.tick() => bridge.schedule().await,
            () = prepared.notified() => bridge.schedule().await,
        }
    };

    tokio::join!(bridge.checks.stop(), bridge.git.stop(), bridge.code.stop());
    bridge.ctx.shutdown_all_headless().await;
    bridge.ctx.finish_worktree().await;
    bridge.ctx.finish_acceptances().await;
    drop(bridge);
    writer.finish().await;
    result
}

async fn read_in_order(mut waiting: mpsc::UnboundedReceiver<BoxFuture<'static, ()>>) {
    while let Some(read) = waiting.recv().await {
        // In a task of its own, so that a panic does not end the others.
        let _ = tokio::spawn(read).await;
    }
}

fn interval(period: Duration) -> tokio::time::Interval {
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

impl Bridge {
    /// Select Nano for both roles in this process only; `ferrus.toml` keeps its agents.
    /// The Nano settings say which model each role uses.
    fn use_nano(&mut self) {
        let agent = HqAgentConfig {
            agent: crate::nano::agent::NAME.into(),
            model: None,
        };
        self.ctx.set_hq_config(&HqConfig {
            supervisor: agent.clone(),
            executor: agent,
        });
    }

    async fn handle(&mut self, request: Request) {
        let id = request.id;
        if let Some(result) = self.dispatch(id, request.command).await {
            self.output.reply(id, result);
        }

        self.refresh().await;
    }

    /// Answer now, or return `None` for work that answers from its own task.
    async fn dispatch(&mut self, id: u64, action: Action) -> Option<Result<Answer>> {
        let result = match action {
            Action::StartConversation {
                kind,
                spec,
                milestones,
            } => self.start_conversation(kind, spec, milestones).await,
            Action::OpenConversation { run_id } => self.open_conversation(run_id),
            Action::CloseConversation => {
                self.shown = None;
                Ok(Answer::Done)
            }
            Action::SendMessage {
                run_id,
                input_id,
                text,
            } => self.send_message(&run_id, input_id, text),
            Action::ChooseModel { run_id, choice } => self.choose_model(&run_id, &choice).await,
            Action::CancelConversation { run_id } => self.cancel_conversation(&run_id),
            Action::ArchiveConversation { run_id, archived } => {
                self.archive_conversation(&run_id, archived).await
            }
            Action::DeleteConversation { run_id } => self.delete_conversation(&run_id).await,
            Action::SaveDraft { run_id, draft_id } => self.save_draft(&run_id, draft_id),
            Action::ListSpecs => {
                return self.read(id, async {
                    let specs = specs::list().await?;
                    Ok(Answer::Specs { specs })
                });
            }
            Action::ReadSpec { path } => {
                return self.read(id, async move {
                    let spec = specs::read(&path).await?;
                    Ok(Answer::Spec { spec })
                });
            }
            Action::ReadSpecTemplate => specs::template()
                .await
                .map(|text| Answer::SpecTemplate { text }),
            Action::CreateSpec { markdown } => specs::create(markdown)
                .await
                .map(|path| Answer::SpecCreated { path }),
            Action::EnqueueTask { description } => {
                crate::server::tools::enqueue_task::run(description, None, None)
                    .await
                    .map(|_| Answer::Done)
            }
            Action::ReadTask { task_id } => {
                let data_dir = self.data_dir.clone();
                return self.read(id, async move {
                    let task = project::task_details(&task_id, &data_dir).await?;
                    Ok(Answer::Task { task })
                });
            }
            Action::ReadUsage { of } => {
                let report = self.usage.clone().report(of, self.data_dir.clone());
                return self.spawn(id, async move {
                    let usage = report.await?;
                    Ok(Answer::Usage { usage })
                });
            }
            Action::ReadReview { id: review } => {
                let data_dir = self.data_dir.clone();
                return self.read(id, async move {
                    let review = specs::review(&review, &data_dir).await?;
                    Ok(Answer::Review { review })
                });
            }
            Action::ReadCurrentChanges { of } => {
                let (root, data_dir) = (self.root.clone(), self.data_dir.clone());
                return self.spawn(
                    id,
                    async move { changes::current(&of, root, &data_dir).await },
                );
            }
            Action::ReadHistory { head, skip } => {
                let root = self.root.clone();
                return self.spawn(id, async move {
                    let read = tokio::task::spawn_blocking(move || git::history(&root, head, skip));
                    let history = read.await??;
                    Ok(Answer::History { history })
                });
            }
            Action::ReadCommit { id: commit } => {
                let root = self.root.clone();
                return self.spawn(id, async move {
                    let read = tokio::task::spawn_blocking(move || git::commit(&root, commit));
                    let commit = read.await??;
                    Ok(Answer::Commit { commit })
                });
            }
            Action::ReadUncommitted => {
                let root = self.root.clone();
                return self.spawn(id, async move {
                    let read = tokio::task::spawn_blocking(move || git::uncommitted(&root));
                    let changes = read.await??;
                    Ok(Answer::Uncommitted { changes })
                });
            }
            Action::CommitFiles { files, message } => {
                return self.use_git(id, git::Order::Commit { files, message });
            }
            Action::SuggestMessage { files, written } => {
                let root = self.root.clone();
                let suggested = async move { git::suggest_message(&root, files, &written).await };
                return self.spawn(id, suggested);
            }
            Action::Fetch => return self.use_git(id, git::Order::Fetch),
            Action::Pull => return self.use_git(id, git::Order::Pull),
            Action::Push => return self.use_git(id, git::Order::Push),
            Action::ReadBranches => {
                let root = self.root.clone();
                return self.spawn(id, async move {
                    let read = tokio::task::spawn_blocking(move || git::branches(&root));
                    let branches = read.await??;
                    Ok(Answer::Branches { branches })
                });
            }
            Action::SwitchBranch { to } => return self.use_git(id, git::Order::Switch { to }),
            Action::CreateBranch { name, from } => {
                return self.use_git(id, git::Order::Create { name, from });
            }
            Action::ReadWorktrees => {
                let (root, data_dir) = (self.root.clone(), self.data_dir.clone());
                return self.spawn(id, async move {
                    let read = move || git::worktrees(&root, &data_dir);
                    let worktrees = tokio::task::spawn_blocking(read).await??;
                    Ok(Answer::Worktrees { worktrees })
                });
            }
            Action::CheckRemoval { path } => {
                let (root, data_dir) = (self.root.clone(), self.data_dir.clone());
                return self.spawn(id, async move {
                    let check = move || git::check_removal(&root, &data_dir, &path);
                    tokio::task::spawn_blocking(check).await??;
                    Ok(Answer::Done)
                });
            }
            Action::CreateWorktree { path, start } => {
                return self.use_git(id, git::Order::CreateWorktree { path, start });
            }
            Action::RemoveWorktree { path } => {
                return self.use_git(id, git::Order::RemoveWorktree { path });
            }
            Action::StopGit => {
                self.git.cancel();
                Ok(Answer::Done)
            }
            Action::ReadComments { on } => comments::read(&on, &self.data_dir)
                .await
                .map(|comments| Answer::Comments { comments }),
            Action::ReadReplies { on } => {
                let (root, data_dir) = (self.root.clone(), self.data_dir.clone());
                return self.spawn(id, async move {
                    let replies = replies::read(&on, root, &data_dir).await?;
                    Ok(Answer::Replies { replies })
                });
            }
            Action::SaveComments { on, comments } => comments::save(&on, &comments, &self.data_dir)
                .await
                .map(|()| Answer::Done),
            Action::SendComments { on } => self.send_comments(&on).await,
            Action::DiscussComments { on } => self.discuss_comments(&on).await,
            Action::ListFiles => {
                let root = self.root.clone();
                return self.spawn(id, async move {
                    tokio::task::spawn_blocking(move || changes::files(&root)).await?
                });
            }
            Action::ReadFile { path } => crate::nano::workspace::user::read(&self.root, &path)
                .map(|(text, digest)| Answer::File { text, digest }),
            Action::SaveFile { path, text, digest } => {
                let (root, data_dir) = (self.root.clone(), self.data_dir.clone());
                return self.spawn(id, save_file(root, data_dir, path, text, digest));
            }
            Action::FindLanguageServers => return self.spawn(id, self.code.find()),
            Action::SetLanguageServer { name, choice } => self.code.set(&name, choice).await,
            Action::SaveLanguageServer { server, replaces } => {
                self.code.save(&server, replaces.as_deref()).await
            }
            Action::RemoveLanguageServer { name } => self.code.remove(&name).await,
            Action::OpenDocument {
                path,
                version,
                text,
            } => {
                self.code.open_text(path, version, text);
                Ok(Answer::Done)
            }
            Action::ChangeDocument {
                path,
                version,
                text,
                saved,
            } => {
                self.code.change_text(path, version, text, saved);
                Ok(Answer::Done)
            }
            Action::CloseDocument { path } => {
                self.code.close_text(path);
                Ok(Answer::Done)
            }
            Action::Hover { path, at } => return self.spawn(id, self.code.hover(path, at)),
            Action::FindDefinitions { path, at } => {
                let places = self.code.places(Question::Definitions, path, at);
                return self.spawn(id, places);
            }
            Action::FindUses { path, at } => {
                return self.spawn(id, self.code.places(Question::Uses, path, at));
            }
            Action::Complete { path, at } => {
                return self.spawn(id, self.code.complete(path, at));
            }
            Action::Suggest {
                path,
                before,
                after,
            } => {
                let suggested = self.suggestions.suggest(path, before, after);
                return self.spawn(id, suggested);
            }
            Action::StopSuggesting => {
                self.suggestions.stop();
                Ok(Answer::Done)
            }
            Action::TrySuggestions { settings } => {
                let data_dir = self.data_dir.clone();
                return self.spawn(id, async move {
                    let tried = suggestions::try_out(data_dir, settings).await?;
                    Ok(Answer::TriedSuggestion { tried })
                });
            }
            Action::ReadSource { path } => return self.spawn(id, self.code.source(path)),
            Action::AnswerQuestion { task_id, text } => self
                .ctx
                .answer_scoped_human_question_for_task(text, Some(&task_id))
                .await
                .map(|()| Answer::Done),
            Action::RestartTask { task_id } => {
                let restarted = project::restart_task(&task_id).await;
                if restarted.is_ok() {
                    self.ctx.nano_paused_tasks.remove(&task_id);
                }

                restarted.map(|()| Answer::Done)
            }
            Action::SetLimit { limit, value } => settings::set_limit(limit, value)
                .await
                .map(|()| Answer::Done),
            Action::SetGraph { switch, on } => {
                settings::set_graph(switch, on).await.map(|()| Answer::Done)
            }
            Action::SetSpecDirectory { path } => settings::set_spec_directory(&path)
                .await
                .map(|()| Answer::Done),
            Action::ReadChecks => checks::read().await.map(|toml| Answer::Checks { toml }),
            Action::SaveChecks { toml } => checks::save(&toml)
                .await
                .map(|toml| Answer::Checks { toml }),
            Action::SuggestChecks { toml } => {
                let root = self.root.clone();
                return self.spawn(id, async move {
                    let toml = checks::suggest(&root, &toml).await?;
                    Ok(Answer::Checks { toml })
                });
            }
            Action::RunChecks => {
                if let Some(state) = &self.state {
                    self.checks.give_up(state);
                }

                self.run_checks().await.map(|()| Answer::Done)
            }
            Action::FixChecks { spec } => self.fix_checks(spec.as_deref()).await,
            Action::StopChecks => {
                self.checks.stop().await;
                Ok(Answer::Done)
            }
            Action::InitGit => project::init_repository().await.map(|()| Answer::Done),
            Action::SetQueue { running } => self.set_queue(running).await,
            Action::ReadModels => {
                return self.with_models(id, |_| Ok(()));
            }
            Action::ListModels { provider } => {
                let data_dir = self.data_dir.clone();
                return self.spawn(id, async move {
                    let settings = Box::new(provider::list(&data_dir, provider).await?);
                    Ok(Answer::Models { settings })
                });
            }
            Action::SaveProvider { provider, key } => {
                return self.with_models(id, move |data_dir| {
                    provider::save(data_dir, &provider, &key).map(|_| ())
                });
            }
            Action::RemoveProvider { id: provider } => {
                return self.with_models(id, move |data_dir| provider::remove(data_dir, &provider));
            }
            Action::SaveRoles { roles } => {
                return self
                    .with_models(id, move |data_dir| provider::save_roles(data_dir, &roles));
            }
            Action::SaveSuggestions { settings } => {
                return self
                    .with_models(id, move |data_dir| suggestions::save(data_dir, &settings));
            }
            Action::StartSignIn => return self.start_sign_in(id),
            Action::FinishSignIn { provider } => return self.finish_sign_in(id, provider),
            Action::StopSignIn => {
                self.stop_sign_in();
                Ok(Answer::Done)
            }
            Action::ListServers => {
                servers::list(&self.data_dir).map(|servers| Answer::Servers { servers })
            }
            Action::ProbeServer { server } => {
                let data_dir = self.data_dir.clone();
                return self.spawn(id, async move {
                    let tools = servers::probe(&data_dir, server).await?;
                    Ok(Answer::Tools { tools })
                });
            }
            Action::SaveServer { server, replaces } => {
                servers::save(&self.data_dir, server, replaces.as_deref())
                    .map(|servers| Answer::Servers { servers })
            }
            Action::RemoveServer { id } => {
                servers::remove(&self.data_dir, &id).map(|servers| Answer::Servers { servers })
            }
            Action::ListSkills => {
                return self.skills(id, |store| async move { store.list() });
            }
            Action::PreviewSkill { url } => {
                let store = self.skill_store();
                return self.spawn(id, async move {
                    let package = store.preview(&url).await?;
                    Ok(Answer::SkillPackage { package })
                });
            }
            Action::InstallSkill { url, digest } => {
                return self.skills(id, |store| async move {
                    store.install(&url, &digest).await?;
                    store.list()
                });
            }
            Action::CheckSkill { name } => {
                let store = self.skill_store();
                return self.spawn(id, async move {
                    let package = store.check(&name).await?;
                    Ok(Answer::SkillPackage { package })
                });
            }
            Action::RemoveSkill { name } => {
                return self.skills(id, |store| async move {
                    store.remove(&name)?;
                    store.list()
                });
            }
        };
        Some(result)
    }

    fn skill_store(&self) -> crate::skills::Store {
        crate::skills::Store::new(self.root.clone(), self.data_dir.clone())
    }

    fn skills<F>(
        &self,
        id: u64,
        work: impl FnOnce(crate::skills::Store) -> F,
    ) -> Option<Result<Answer>>
    where
        F: Future<Output = Result<Vec<protocol::Skill>>> + Send + 'static,
    {
        let work = work(self.skill_store());
        self.spawn(id, async move {
            Ok(Answer::Skills {
                skills: work.await?,
            })
        })
    }

    /// Network work must not hold up the conversation or the scheduler.
    fn spawn(
        &self,
        id: u64,
        work: impl Future<Output = Result<Answer>> + Send + 'static,
    ) -> Option<Result<Answer>> {
        let output = self.output.clone();
        tokio::spawn(async move { output.reply(id, work.await) });
        None
    }

    /// The window waits for what it shows, and the loop can be busy for long.
    fn read(
        &self,
        id: u64,
        work: impl Future<Output = Result<Answer>> + Send + 'static,
    ) -> Option<Result<Answer>> {
        let output = self.output.clone();
        let read = async move { output.reply(id, work.await) };
        let sent = self.reads.send(Box::pin(read));
        sent.err()
            .map(|_| Err(anyhow::anyhow!("The project is being closed")))
    }

    /// The answer comes when Git is done.
    fn use_git(&mut self, id: u64, order: git::Order) -> Option<Result<Answer>> {
        let (output, changed) = (self.output.clone(), self.changed.clone());
        let done = move |answer| {
            output.reply(id, answer);
            changed.notify_one();
        };
        let (root, data_dir) = (self.root.clone(), self.data_dir.clone());
        let started = self.git.start(order, root, data_dir, done);
        started.err().map(Err)
    }

    async fn start_conversation(
        &mut self,
        kind: ConversationKind,
        spec: Option<String>,
        milestones: Vec<String>,
    ) -> Result<Answer> {
        self.unlock().await?;
        // A specification that is not ready for it must not end the conversation in its place.
        let definition = match (kind, spec) {
            (ConversationKind::Work, _) => None,
            (ConversationKind::Spec, _) => Some(NativeDefinition {
                mode: DefinitionMode::Spec,
                prompt: agent_manager::supervisor_spec_prompt().into(),
                spec: None,
                milestones: Vec::new(),
            }),
            (ConversationKind::Archive, Some(path)) => Some(NativeDefinition {
                mode: DefinitionMode::Archive,
                prompt: specs::archive_prompt(&path).await?,
                spec: Some(path),
                milestones: Vec::new(),
            }),
            (ConversationKind::Tasks, Some(path)) => {
                let (prompt, milestones) = specs::tasks_prompt(&path, &milestones).await?;
                Some(NativeDefinition {
                    mode: DefinitionMode::Task,
                    prompt,
                    spec: Some(path),
                    milestones,
                })
            }
            (ConversationKind::Review, Some(path)) => Some(NativeDefinition {
                mode: DefinitionMode::SpecReview,
                prompt: specs::review_prompt(&path).await?,
                spec: Some(path),
                milestones: Vec::new(),
            }),
            (
                ConversationKind::Archive | ConversationKind::Tasks | ConversationKind::Review,
                None,
            ) => {
                anyhow::bail!("Which specification is it for?")
            }
        };
        if let Some(definition) = definition {
            return self.define(&definition).await;
        }

        let name = self.ctx.executor_agent_id()?;
        self.make_room(&name).await?;
        self.ctx.executor_interactive().await?;
        // The bridge reads the journal itself, with typed entries.
        let view = self
            .ctx
            .nano_view
            .take()
            .context("Nano did not open a conversation")?;
        self.open_conversation(view.run_id.clone())
    }

    /// End the conversation in the place of a new one.
    async fn make_room(&mut self, name: &str) -> Result<()> {
        self.end_conversation(name).await?;
        // A bridge that crashed leaves a run holding the workspace slot until recovery.
        crate::project::recover_runtime_state().await?;
        self.ctx.reap_exited_headless().await;
        Ok(())
    }

    /// The same session as `/spec`, `/archive-spec`, or `/run` in HQ, or the review of a whole
    /// specification, with its confirmations in the frontend.
    async fn define(&mut self, definition: &NativeDefinition) -> Result<Answer> {
        let name = self.ctx.supervisor_agent_id()?;
        self.make_room(&name).await?;
        if definition.mode == DefinitionMode::Spec {
            prepare_spec_session_files().await?;
        }

        let agent = self
            .ctx
            .supervisor
            .clone()
            .context("Supervisor agent is not configured")?;
        let handle = agent_manager::spawn_native_definition(
            agent.as_ref(),
            definition,
            &name,
            self.ctx.debug,
            crate::project::canonical_project_root().await?,
        )
        .await?;
        let run_id = handle.run_id.clone();
        self.ctx.store_headless_handle(&name, handle);
        self.open_conversation(run_id.context("Nano did not open a conversation")?)
    }

    /// Each slot has one agent, and starting again would return to the live conversation.
    async fn end_conversation(&mut self, name: &str) -> Result<()> {
        let live = self.ctx.headless.get(name);
        let Some(handle) = live.filter(|handle| handle.is_alive()) else {
            return Ok(());
        };
        if let Some(control) = &handle.native_control {
            control.cancel();
        }

        let mut exit = handle.exit_rx.clone();
        tokio::time::timeout(END_TIMEOUT, exit.wait_for(Option::is_some))
            .await
            .context("The previous conversation is still stopping. Try again in a moment.")?
            .context("The previous conversation did not end")?;
        Ok(())
    }

    fn open_conversation(&mut self, run_id: String) -> Result<Answer> {
        let path = project::journal(&self.data_dir, &run_id)?;
        let failure = self.sessions.failure(&run_id).cloned();
        self.shown = Some(transcript::Shown::new(path, run_id.clone(), failure));
        self.follow_transcript();
        Ok(Answer::Conversation { run_id })
    }

    /// Direct sessions take messages; managed runs are only watched.
    fn live_direct(&self, run_id: &str) -> Option<&agent_manager::HeadlessHandle> {
        self.ctx.headless.values().find(|handle| {
            handle.run_id.as_deref() == Some(run_id)
                && handle.task_id.is_none()
                && handle.is_alive()
        })
    }

    fn send_message(&self, run_id: &str, input_id: String, text: String) -> Result<Answer> {
        anyhow::ensure!(
            text.len() <= protocol::MESSAGE_BYTES,
            "The message is {} KB, over the {} KB one turn takes. Put the text in a project file and refer to it.",
            text.len().div_ceil(1024),
            protocol::MESSAGE_BYTES / 1024
        );
        let control = self.live_control(run_id)?;
        control.steer(text, Some(input_id))?;
        // Nano reads the message first, so it answers it in the turn that learns of the refusal.
        if let Some(draft) = self.waiting_draft(run_id) {
            control.decide(draft.to_owned(), false)?;
        }

        Ok(Answer::Done)
    }

    fn save_draft(&self, run_id: &str, draft_id: String) -> Result<Answer> {
        let control = self.live_control(run_id)?;
        // A session that has just ended may still be alive for a moment.
        anyhow::ensure!(
            self.waiting_draft(run_id) == Some(draft_id.as_str()),
            "This draft no longer waits for a decision"
        );
        control.decide(draft_id, true)?;
        Ok(Answer::Done)
    }

    /// The proposal in this conversation that the user has not decided on.
    fn waiting_draft(&self, run_id: &str) -> Option<&str> {
        self.shown
            .as_ref()
            .filter(|shown| shown.run_id == run_id)
            .and_then(transcript::Shown::undecided)
    }

    fn live_control(&self, run_id: &str) -> Result<&crate::nano::conversation::InputWriter> {
        self.live_direct(run_id)
            .context("This conversation has ended. Start a new one.")?
            .native_control
            .as_ref()
            .context("This conversation is read-only")
    }

    fn cancel_conversation(&mut self, run_id: &str) -> Result<Answer> {
        let handle = self
            .ctx
            .headless
            .values()
            .find(|handle| handle.run_id.as_deref() == Some(run_id) && handle.is_alive())
            .context("This run has already ended")?;
        handle
            .native_control
            .as_ref()
            .context("This run cannot be stopped from here")?
            .cancel();
        // Otherwise the running queue would dispatch the same task again.
        if let Some(task) = handle.task_id.clone() {
            self.ctx.nano_paused_tasks.insert(task);
        }

        Ok(Answer::Done)
    }

    async fn set_queue(&mut self, running: bool) -> Result<Answer> {
        if running && !self.queue_running {
            // Without worktrees Nano would edit the workspace itself.
            anyhow::ensure!(
                project::has_repository().await,
                "Tasks need a Git repository. Create one in this project first."
            );
            self.unlock().await?;
            for role in [Role::Executor, Role::Supervisor] {
                validate_config(None, role, None).context("Choose a model in Settings first")?;
            }
            crate::project::recover_runtime_state().await?;
            reconcile_agent_pids().await;
            self.ctx.seed_completed_task_announcements().await?;
            self.ctx.nano_paused_tasks.clear();
            self.ctx.worktrees.forget_failures();
        }

        self.queue_running = running;
        Ok(Answer::Done)
    }

    async fn run_checks(&mut self) -> Result<()> {
        self.checks
            .start(self.root.clone(), self.data_dir.clone())
            .await
    }

    async fn fix_checks(&mut self, spec_path: Option<&str>) -> Result<Answer> {
        let description = self.checks.correction()?;
        // Without a queue that can run, the task would only wait.
        let answer = self.set_queue(true).await?;
        let task =
            crate::project::create_pending_task_artifact(&description, spec_path, None).await?;
        self.ctx.urgent_task = Some(task.id.clone());
        self.checks.corrected_by(task.id);
        Ok(answer)
    }

    async fn schedule(&mut self) {
        let state = self.state.as_ref();
        if state.is_some_and(|state| self.checks.settle(state))
            && let Err(error) = self.run_checks().await
        {
            let text = format!("The checks did not run again: {error:#}");
            self.output.notice(Level::Error, text);
        }

        self.report_exits().await;
        self.ctx.reap_exited_headless().await;
        // A task that begins copies the files of the project. They are not to change meanwhile.
        // While its worktree is being made there is no other round.
        if self.queue_running
            && let Some(files) = self.git.files()
            && let Err(error) = self.ctx.reconcile_beside(files).await
        {
            // Stop instead of repeating the same failure every two seconds.
            self.queue_running = false;
            self.output
                .notice(Level::Error, format!("The queue stopped: {error:#}"));
        }
    }

    /// Say why a process ended badly: a failed task knows, and any other has only its log.
    async fn report_exits(&mut self) {
        for handle in self.ctx.headless.values() {
            let exit = *handle.exit_rx.borrow();
            let Some(code) = exit.filter(|code| *code != 0) else {
                continue;
            };
            let name = handle.task_id.as_deref().unwrap_or("Nano");
            let text = match project::failure(handle.task_id.as_deref()).await {
                Some(reason) => format!("{name} failed. {reason}"),
                None => format!(
                    "{name} exited with code {code}. {}",
                    io::log_hint(&handle.log_path)
                ),
            };
            self.output.notice(Level::Error, text);
        }
    }

    fn follow_transcript(&mut self) {
        for news in self.sessions.news(self.ctx.headless.values()) {
            if let Some(text) = news.notice.as_deref().and_then(io::diagnostic) {
                self.output.notice(Level::Error, text);
            }

            let shown = self.shown.as_mut();
            if let Some(shown) = shown.filter(|shown| shown.run_id == news.run_id) {
                shown.observe(&news.observed, &self.output);
            }
        }

        let Some(shown) = &self.shown else {
            return;
        };
        let live = self.live_direct(&shown.run_id).is_some();
        let running = live
            || self
                .state
                .as_ref()
                .is_some_and(|state| project::is_running(state, &shown.run_id));
        let Some(shown) = &mut self.shown else {
            return;
        };
        match shown.poll(live, running) {
            Ok(Some(update)) => self.output.send(Event::Transcript { update }),
            Ok(None) => {}
            Err(error) => {
                self.shown = None;
                self.output.notice(
                    Level::Error,
                    format!("Cannot read the conversation: {error:#}"),
                );
            }
        }
    }

    async fn refresh(&mut self) {
        let live: HashSet<String> = self
            .ctx
            .headless
            .values()
            .filter(|handle| handle.is_alive())
            .filter_map(|handle| handle.run_id.clone())
            .collect();
        match self
            .projector
            .project(&self.data_dir, self.queue_running, &live)
            .await
        {
            Ok(state) => {
                let state = ProjectState {
                    check_run: self.checks.shown(),
                    git_work: self.git.shown(),
                    language_servers: self.code.servers(),
                    suggestions: suggestions::state(&self.data_dir),
                    ..state
                };
                self.code.follow(&state);
                self.state_error = None;
                if self.state.as_ref() != Some(&state) {
                    self.output.send(Event::Project {
                        state: state.clone(),
                    });
                    self.state = Some(state);
                }
            }
            Err(error) => {
                let error = format!("Cannot read the project: {error:#}");
                if self.state_error.as_ref() != Some(&error) {
                    self.output.notice(Level::Error, error.clone());
                    self.state_error = Some(error);
                }
            }
        }
    }

    /// Pass on what HQ says. Nothing the bridge calls depends on a terminal answer.
    fn relay(&self, message: tui::UiMessage) {
        use tui::UiMessage;
        match message {
            UiMessage::Success(text) => self.output.notice(Level::Success, text),
            UiMessage::Error(text) => self.output.notice(Level::Error, text),
            UiMessage::Info(text) => self.output.notice(Level::Info, text),
            UiMessage::ConfirmationRequest { default, reply, .. } => {
                let _ = reply.send(default);
            }
            UiMessage::SelectionRequest { reply, .. } => {
                let _ = reply.send(None);
            }
            UiMessage::Suspend { ack } => {
                let _ = ack.send(());
            }
            UiMessage::Tip(_)
            | UiMessage::Muted(_)
            | UiMessage::Table(_)
            | UiMessage::StatusUpdate(_)
            | UiMessage::NanoOpen { .. }
            | UiMessage::NanoClose
            | UiMessage::NanoInputRejected { .. }
            | UiMessage::Resume => {}
        }
    }
}

/// Nobody else changes the files of the user while the result is held. When somebody does now, the
/// error has `advice` after the reason.
async fn working_files(data_dir: &Path, advice: &str) -> Result<CanonicalApprovalLock> {
    let lock = data_dir.join("canonical-approval.lock");
    let id = crate::project::allocate_run_id("edit", "user");
    let lock = acquire_canonical_approval_lock_at(&lock, &id);
    let lock = tokio::time::timeout(SAVE_TIMEOUT, lock).await;
    lock.with_context(|| {
        format!(
            "Ferrus is working in your files: it integrates a task or runs the checks. {advice}"
        )
    })?
}

/// Save a file of the user. An integration changes the same files, and takes them back when its
/// checks fail.
async fn save_file(
    root: PathBuf,
    data_dir: PathBuf,
    path: String,
    text: String,
    digest: String,
) -> Result<Answer> {
    let _files = working_files(&data_dir, "Save again when that is done.").await?;
    let digest = crate::nano::workspace::user::save(&root, &path, &text, &digest)?;
    Ok(Answer::File { text, digest })
}
