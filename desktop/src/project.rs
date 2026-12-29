//! One opened project: its bridge process, and the state and conversation it reports.

use crate::{
    assist::{Texts, places::Found},
    conversation::{Change, Conversation, Pending},
    link::{Incoming, Link, Reply},
    locate::Ferrus,
};
use ferrus::bridge::{
    Activity, Answer, Command, ConversationKind, Diagnostic, Event, Level, Milestone, ModelChoice,
    ModelSettings, ProjectState, Run, Subject,
};
use futures::{StreamExt, channel::oneshot};
use gpui::{App, Context, Entity, EventEmitter, Global, SharedString, Task, WeakEntity, Window};
use std::{path::Path, rc::Rc, sync::atomic::AtomicU64};

/// The answer when the process ended before it could reply.
const GONE: &str = "The connection to the project was lost";

pub struct Project {
    pub info: ferrus::bridge::Project,
    pub state: Option<ProjectState>,
    pub chat: Conversation,
    /// The providers with their models, and what uses which.
    pub models: Option<ModelSettings>,
    /// Why they cannot be read, such as a Keychain that stayed closed.
    pub models_problem: Option<String>,
    /// How many times the providers are being asked now.
    listing: usize,
    /// Why the project cannot be used, once its process has ended.
    pub failure: Option<SharedString>,
    /// What the editors have sent to the language servers.
    pub texts: Texts,
    ferrus: Ferrus,
    link: Option<Link>,
    /// Somebody waits until the bridge is gone.
    closing: Option<oneshot::Sender<()>>,
    _events: Task<()>,
}

pub enum ProjectEvent {
    Notice(Level, SharedString),
    /// The conversation changed.
    Chat(Change),
    /// The empty chat became the conversation of this run.
    Started(String),
    /// The session did not take a message. It goes back to the input.
    Refused(String),
    /// A conversation is gone.
    Deleted {
        run_id: String,
        /// It was on screen.
        shown: bool,
    },
    /// All that a language server says about this version of a text.
    Diagnostics {
        path: String,
        version: i32,
        items: Vec<Diagnostic>,
    },
    /// One of several editors with this file was closed, and the language server may have its text.
    TextLeft(String),
    /// An editor leads to the settings of its language server.
    OpenLanguageServers,
    /// Or to those of the model for suggestions.
    OpenModelSettings,
    /// A language server has found where a name is.
    Found(Rc<Found>),
}

impl EventEmitter<ProjectEvent> for Project {}

impl Project {
    pub fn open(info: ferrus::bridge::Project, ferrus: Ferrus, cx: &mut Context<Self>) -> Self {
        let mut project = Self {
            info,
            state: None,
            chat: Conversation::default(),
            models: None,
            models_problem: None,
            listing: 0,
            failure: None,
            texts: Texts::default(),
            ferrus,
            link: None,
            closing: None,
            _events: Task::ready(()),
        };
        project.connect(cx);
        let opened = cx.weak_entity();
        cx.default_global::<Opened>().0.push(opened);
        project
    }

    /// Start the bridge of the project, and show the conversation that was on screen again.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.failure = None;
        let shown = std::mem::take(&mut self.chat).run_id;
        match Link::open(&self.ferrus, Path::new(&self.info.workspace)) {
            Ok((link, mut events)) => {
                self.link = Some(link);
                self._events = cx.spawn(async move |this, cx| {
                    while let Some(incoming) = events.next().await {
                        if this
                            .update(cx, |this, cx| this.receive(incoming, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }
            Err(error) => self.failure = Some(format!("{error:#}").into()),
        }

        cx.emit(ProjectEvent::Chat(Change::Reset));
        if let Some(run_id) = shown {
            self.open_conversation(run_id, cx);
        }
        cx.notify();
    }

    /// End the bridge. The result comes when it is gone, and with it what it had open. `None` when
    /// there is no bridge.
    pub fn close(&mut self) -> Option<oneshot::Receiver<()>> {
        self.link.take()?;
        let (closing, closed) = oneshot::channel();
        self.closing = Some(closing);
        Some(closed)
    }

    fn receive(&mut self, incoming: Incoming, cx: &mut Context<Self>) {
        match incoming {
            Incoming::Event(event) => self.handle(*event, cx),
            Incoming::Closed(reason) => {
                if let Some(closed) = self.closing.take() {
                    let _ = closed.send(());
                }
                // Dropping the link also fails the requests that still wait.
                self.link = None;
                self.failure = Some(reason.into());
                self.chat.live = false;
            }
        }
        cx.notify();
    }

    fn handle(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Hello { .. } => {}
            Event::Project { state } => self.state = Some(state),
            Event::Transcript { update } => {
                let refused = update.rejected.clone();
                let unnamed = self.chat.run_id.is_none();
                if let Some(change) = self.chat.apply(update) {
                    if unnamed && let Some(run_id) = self.chat.run_id.clone() {
                        cx.emit(ProjectEvent::Started(run_id));
                    }
                    if let Some(text) = refused.and_then(|id| self.chat.refuse(&id)) {
                        cx.emit(ProjectEvent::Refused(text));
                    }
                    cx.emit(ProjectEvent::Chat(change));
                }
            }
            Event::Preview { run_id, turn, text } => {
                self.chat.preview(&run_id, turn, text);
                cx.emit(ProjectEvent::Chat(Change::From(self.chat.items.len())));
            }
            Event::Notice { level, text } => cx.emit(ProjectEvent::Notice(level, text.into())),
            Event::Diagnostics {
                path,
                version,
                items,
            } => cx.emit(ProjectEvent::Diagnostics {
                path,
                version,
                items,
            }),
            Event::Reply { id, result } => {
                if let Some(link) = &mut self.link {
                    link.settle(id, result);
                }
            }
        }
    }

    /// Ask the bridge for something, and get the answer later.
    pub fn request(&mut self, command: Command) -> impl Future<Output = Reply> + use<> {
        let answer = self.link.as_mut().map(|link| link.send(command));
        async move {
            match answer {
                Some(answer) => answer.await.unwrap_or_else(|_| Err(GONE.into())),
                None => Err(GONE.into()),
            }
        }
    }

    /// Ask for something whose only interesting outcome is a failure.
    pub fn order(&mut self, command: Command, cx: &mut Context<Self>) {
        let answer = self.request(command);
        cx.spawn(async move |this, cx| {
            if let Err(error) = answer.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(ProjectEvent::Notice(Level::Error, error.into()));
                });
            }
        })
        .detach();
    }

    /// Read the settings of the models, and ask the providers for their models again.
    pub fn refresh_models(&mut self, cx: &mut Context<Self>) {
        let read = self.request(Command::ReadModels);
        let listed = self.request(Command::ListModels { provider: None });
        self.listing += 1;
        cx.notify();
        cx.spawn(async move |this, cx| {
            // What they listed last is there at once.
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.models_problem = this.take_models(read, cx).err();
            });
            let listed = listed.await;
            let _ = this.update(cx, |this, cx| {
                this.listing -= 1;
                let _ = this.take_models(listed, cx);
            });
        })
        .detach();
    }

    /// Whether the providers are being asked for their models.
    pub fn is_listing(&self) -> bool {
        self.listing > 0
    }

    /// Every command about models answers with all their settings.
    fn take_models(&mut self, answer: Reply, cx: &mut Context<Self>) -> Result<(), String> {
        cx.notify();
        let Answer::Models { mut settings } = answer? else {
            return Err("ferrus did not answer with the models".into());
        };
        // The first change makes a file, which has no lists yet. They are being asked for.
        for provider in &mut settings.providers {
            let last = self.models.as_ref();
            let last = last.and_then(|last| last.provider(&provider.id));
            let same = last.filter(|last| last.base_url == provider.base_url);
            if let Some(last) = same.filter(|_| provider.models.is_empty()) {
                provider.models.clone_from(&last.models);
            }
        }
        self.models = Some(*settings);
        Ok(())
    }

    /// The model of the conversation on screen: chosen, in use, or the one it will start with.
    pub fn model(&self) -> Option<&ModelChoice> {
        let settings = self.models.as_ref().filter(|settings| settings.is_ready());
        self.chat
            .choice
            .as_ref()
            .or(self.chat.model.as_ref())
            .or(settings.map(|settings| settings.roles.choice(self.chat.kind)))
    }

    /// Use another model in this conversation only. One that has not started keeps it until then.
    pub fn choose_model(&mut self, choice: ModelChoice, cx: &mut Context<Self>) {
        self.chat.choice = Some(choice.clone());
        cx.notify();
        let Some(run_id) = self.chat.run_id.clone() else {
            return;
        };
        let chosen = self.request(Command::ChooseModel {
            run_id: run_id.clone(),
            choice: choice.clone(),
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = chosen.await {
                let _ = this.update(cx, |this, cx| {
                    if this.chat.run_id == Some(run_id) && this.chat.choice == Some(choice) {
                        this.chat.choice = None;
                    }
                    cx.emit(ProjectEvent::Notice(Level::Error, error.into()));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn open_conversation(&mut self, run_id: String, cx: &mut Context<Self>) {
        if self.chat.run_id.as_ref() == Some(&run_id) {
            return;
        }
        self.chat.pending.clear();
        self.chat.choice = None;
        self.chat.kind = self.kind_of(&run_id);
        self.chat.spec = None;
        self.chat.comments_on = None;
        self.chat.open(run_id.clone());
        self.order(Command::OpenConversation { run_id }, cx);
        cx.emit(ProjectEvent::Chat(Change::Reset));
        cx.notify();
    }

    /// The runs of tasks are not among the conversations, and are not for specifications.
    fn kind_of(&self, run_id: &str) -> ConversationKind {
        self.state
            .iter()
            .flat_map(|state| &state.conversations)
            .find(|conversation| conversation.run_id == run_id)
            .map(|conversation| conversation.kind)
            .unwrap_or_default()
    }

    /// Clear the screen for a new conversation. Nothing starts until the first message.
    pub fn new_conversation(&mut self, kind: ConversationKind, cx: &mut Context<Self>) {
        self.chat = Conversation::new(kind);
        self.order(Command::CloseConversation, cx);
        cx.emit(ProjectEvent::Chat(Change::Reset));
        cx.notify();
    }

    /// Have Nano sum up a completed specification, to be archived with what it writes.
    pub fn archive(&mut self, path: String, title: &str, cx: &mut Context<Self>) {
        self.new_conversation(ConversationKind::Archive, cx);
        self.chat.spec = Some(path);
        self.say(
            format!("Archive \"{title}\": sum up what was delivered."),
            cx,
        );
    }

    /// Have Nano review everything that the tasks of a specification changed.
    pub fn review(&mut self, path: String, title: &str, cx: &mut Context<Self>) {
        self.new_conversation(ConversationKind::Review, cx);
        self.chat.spec = Some(path);
        self.say(
            format!("Review \"{title}\": everything its tasks changed, as a whole."),
            cx,
        );
    }

    /// Have Nano write a task for each of these milestones, for the user to approve.
    pub fn start_milestones(
        &mut self,
        path: String,
        milestones: &[Milestone],
        cx: &mut Context<Self>,
    ) {
        self.new_conversation(ConversationKind::Tasks, cx);
        self.chat.spec = Some(path);
        self.chat.milestones = milestones.iter().map(|item| item.id.clone()).collect();
        let titles: Vec<_> = milestones
            .iter()
            .map(|milestone| format!("\"{}\"", crate::ui::plain(&milestone.title)))
            .collect();
        let tasks = if titles.len() == 1 { "a task" } else { "tasks" };
        self.say(format!("Prepare {tasks} for {}.", titles.join(", ")), cx);
    }

    /// Have the Supervisor answer the comments, or write a task for them.
    pub fn discuss_comments(&mut self, on: Subject, cx: &mut Context<Self>) {
        self.new_conversation(ConversationKind::Tasks, cx);
        let what = match &on {
            Subject::Task { id } => id,
            Subject::Review { .. } => "the review",
            Subject::Files => "the files",
        };
        let request = format!(
            "Look at my comments on {what}. Answer the questions, and write a task if something is to change."
        );
        self.chat.comments_on = Some(on);
        self.say(request, cx);
    }

    /// Remove a conversation for good.
    pub fn delete_conversation(&mut self, run_id: String, cx: &mut Context<Self>) {
        let deleted = self.request(Command::DeleteConversation {
            run_id: run_id.clone(),
        });
        cx.spawn(async move |this, cx| {
            let deleted = deleted.await;
            let _ = this.update(cx, |this, cx| match deleted {
                Ok(_) => {
                    let shown = this.chat.run_id.as_ref() == Some(&run_id);
                    if shown {
                        this.new_conversation(ConversationKind::Work, cx);
                    }
                    cx.emit(ProjectEvent::Deleted { run_id, shown });
                }
                Err(error) => cx.emit(ProjectEvent::Notice(Level::Error, error.into())),
            });
        })
        .detach();
    }

    /// Send a message, starting a conversation for it when none is open.
    pub fn say(&mut self, text: String, cx: &mut Context<Self>) {
        let id = message_id();
        self.chat.pending.push(Pending {
            id: id.clone(),
            text: text.clone(),
        });
        cx.emit(ProjectEvent::Chat(Change::From(self.chat.items.len())));
        cx.notify();

        let run_id = self.chat.run_id.clone();
        let kind = self.chat.kind;
        let spec = self.chat.spec.clone();
        let milestones = self.chat.milestones.clone();
        let choice = self.chat.choice.clone();
        let comments_on = self.chat.comments_on.clone();
        cx.spawn(async move |this, cx| {
            let sent = async {
                let run_id = match run_id {
                    Some(run_id) => run_id,
                    None => {
                        let command = match comments_on {
                            Some(on) => Command::DiscussComments { on },
                            None => Command::StartConversation {
                                kind,
                                spec,
                                milestones,
                            },
                        };
                        let answer = this
                            .update(cx, |this, _| this.request(command))
                            .map_err(|_| GONE.to_owned())?
                            .await?;
                        let Answer::Conversation { run_id } = answer else {
                            return Err("ferrus did not open a conversation".to_owned());
                        };
                        let choose = this.update(cx, |this, cx| {
                            // Its first entries can arrive before this answer does.
                            if this.chat.run_id.as_ref() != Some(&run_id) {
                                this.chat.open(run_id.clone());
                                cx.emit(ProjectEvent::Started(run_id.clone()));
                                cx.emit(ProjectEvent::Chat(Change::Reset));
                            }
                            // It may have been chosen while the conversation started.
                            let choice = this.chat.choice.clone().or(choice)?;
                            let run_id = run_id.clone();
                            Some(this.request(Command::ChooseModel { run_id, choice }))
                        });
                        if let Some(chosen) = choose.map_err(|_| GONE.to_owned())? {
                            chosen.await?;
                        }
                        run_id
                    }
                };
                let command = Command::SendMessage {
                    run_id,
                    input_id: id.clone(),
                    text,
                };
                this.update(cx, |this, _| this.request(command))
                    .map_err(|_| GONE.to_owned())?
                    .await
            }
            .await;
            if let Err(error) = sent {
                let _ = this.update(cx, |this, cx| {
                    if let Some(text) = this.chat.refuse(&id) {
                        cx.emit(ProjectEvent::Refused(text));
                    }
                    cx.emit(ProjectEvent::Notice(Level::Error, error.into()));
                    cx.emit(ProjectEvent::Chat(Change::From(this.chat.items.len())));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Put a failed task back to work, which takes a running queue.
    pub fn restart_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        let restarted = self.request(Command::RestartTask { task_id });
        cx.spawn(async move |this, cx| {
            let started = async {
                restarted.await?;
                this.update(cx, |this, _| {
                    this.request(Command::SetQueue { running: true })
                })
                .map_err(|_| GONE.to_owned())?
                .await
            };
            if let Err(error) = started.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(ProjectEvent::Notice(Level::Error, error.into()));
                });
            }
        })
        .detach();
    }

    /// Save the draft on screen, once the queue runs when a task is to start at once.
    pub fn save_draft(&mut self, start: bool, cx: &mut Context<Self>) {
        let (Some(run_id), Some(draft)) = (&self.chat.run_id, self.chat.undecided()) else {
            return;
        };
        let draft_id = draft.id.clone();
        let save = Command::SaveDraft {
            run_id: run_id.clone(),
            draft_id: draft_id.clone(),
        };
        let queue = start.then(|| self.request(Command::SetQueue { running: true }));
        let change = self.chat.save(Some(draft_id));
        cx.emit(ProjectEvent::Chat(change));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = async {
                // The user learns why the queue cannot run before anything is saved.
                if let Some(queue) = queue {
                    queue.await?;
                }
                this.update(cx, |this, _| this.request(save))
                    .map_err(|_| GONE.to_owned())?
                    .await
            };
            if let Err(error) = saved.await {
                let _ = this.update(cx, |this, cx| {
                    let change = this.chat.save(None);
                    cx.emit(ProjectEvent::Chat(change));
                    cx.emit(ProjectEvent::Notice(Level::Error, error.into()));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Whether closing the application would stop an agent in the middle of its work.
    pub fn is_working(&self) -> bool {
        self.link.is_some()
            && (self.chat.is_busy() && self.chat.live
                || self
                    .state
                    .as_ref()
                    .is_some_and(|state| state.runs.iter().any(is_active)))
    }

    /// Whether starting a conversation of this kind would end another.
    pub fn has_live(&self, kind: ConversationKind) -> bool {
        self.state.as_ref().is_some_and(|state| {
            state
                .conversations
                .iter()
                .any(|conversation| conversation.live && conversation.kind.slot() == kind.slot())
        })
    }

    pub fn activity(&self) -> Option<&Activity> {
        self.chat.activity.as_ref()
    }
}

/// All open projects. They can have the same model server.
#[derive(Default)]
struct Opened(Vec<WeakEntity<Project>>);

impl Global for Opened {}

/// Whether an agent works in any of them.
pub fn is_any_working(cx: &App) -> bool {
    let opened = cx.try_global::<Opened>();
    let mut opened = opened.into_iter().flat_map(|opened| &opened.0);
    opened.any(|project| {
        let project = project.upgrade();
        project.is_some_and(|project| project.read(cx).is_working())
    })
}

fn is_active(run: &Run) -> bool {
    matches!(run.status.as_str(), "running" | "checking" | "reviewing")
}

/// Ask the project for something on behalf of a view, and go on with the answer in it.
pub fn ask<V: 'static>(
    project: &Entity<Project>,
    command: Command,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Reply, &mut Window, &mut Context<V>) + 'static,
) {
    let answer = project.update(cx, |project, _| project.request(command));
    cx.spawn_in(window, async move |this, cx| {
        let answer = answer.await;
        let _ = this.update_in(cx, |this, window, cx| {
            then(this, answer, window, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Change something about the models on behalf of a view, which learns whether that was possible.
pub fn change_models<V: 'static>(
    project: &Entity<Project>,
    command: Command,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Result<(), String>, &mut Window, &mut Context<V>) + 'static,
) {
    let changed = project.clone();
    ask(
        project,
        command,
        window,
        cx,
        move |this, answer, window, cx| {
            let done = changed.update(cx, |project, cx| {
                let done = project.take_models(answer, cx);
                if done.is_ok() {
                    project.refresh_models(cx);
                }
                done
            });
            then(this, done, window, cx);
        },
    );
}

/// Unique among the messages of one conversation, across restarts of the application.
fn message_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "desktop-{}-{}",
        chrono::Utc::now().timestamp_micros(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
