//! One opened project: its bridge process, and the state and conversation it reports.

use crate::{
    conversation::{Change, Conversation, Pending},
    link::{Incoming, Link, Reply},
    locate::Ferrus,
};
use ferrus::bridge::{
    Activity, Answer, Command, ConversationKind, Event, Level, Milestone, ProjectState, Run,
};
use futures::StreamExt;
use gpui::{Context, Entity, EventEmitter, SharedString, Task, Window};
use std::{path::Path, sync::atomic::AtomicU64};

/// The answer when the process ended before it could reply.
const GONE: &str = "The connection to the project was lost";

pub struct Project {
    pub info: ferrus::bridge::Project,
    pub state: Option<ProjectState>,
    pub chat: Conversation,
    /// Why the project cannot be used, once its process has ended.
    pub failure: Option<SharedString>,
    ferrus: Ferrus,
    link: Option<Link>,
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
}

impl EventEmitter<ProjectEvent> for Project {}

impl Project {
    pub fn open(info: ferrus::bridge::Project, ferrus: Ferrus, cx: &mut Context<Self>) -> Self {
        let mut project = Self {
            info,
            state: None,
            chat: Conversation::default(),
            failure: None,
            ferrus,
            link: None,
            _events: Task::ready(()),
        };
        project.connect(cx);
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

    fn receive(&mut self, incoming: Incoming, cx: &mut Context<Self>) {
        match incoming {
            Incoming::Event(event) => self.handle(event, cx),
            Incoming::Closed(reason) => {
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

    pub fn open_conversation(&mut self, run_id: String, cx: &mut Context<Self>) {
        if self.chat.run_id.as_ref() == Some(&run_id) {
            return;
        }
        self.chat.pending.clear();
        self.chat.kind = self.kind_of(&run_id);
        self.chat.spec = None;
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
            .map(|milestone| format!("\"{}\"", milestone.title))
            .collect();
        let tasks = if titles.len() == 1 { "a task" } else { "tasks" };
        self.say(format!("Prepare {tasks} for {}.", titles.join(", ")), cx);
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
        cx.spawn(async move |this, cx| {
            let sent = async {
                let run_id = match run_id {
                    Some(run_id) => run_id,
                    None => {
                        let command = Command::StartConversation {
                            kind,
                            spec,
                            milestones,
                            model: None,
                        };
                        let answer = this
                            .update(cx, |this, _| this.request(command))
                            .map_err(|_| GONE.to_owned())?
                            .await?;
                        let Answer::Conversation { run_id } = answer else {
                            return Err("ferrus did not open a conversation".to_owned());
                        };
                        this.update(cx, |this, cx| {
                            // Its first entries can arrive before this answer does.
                            if this.chat.run_id.as_ref() != Some(&run_id) {
                                this.chat.open(run_id.clone());
                                cx.emit(ProjectEvent::Started(run_id.clone()));
                                cx.emit(ProjectEvent::Chat(Change::Reset));
                            }
                        })
                        .map_err(|_| GONE.to_owned())?;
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
        let queue = start.then(|| {
            self.request(Command::SetQueue {
                running: true,
                model: None,
            })
        });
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

/// Unique among the messages of one conversation, across restarts of the application.
fn message_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "desktop-{}-{}",
        chrono::Utc::now().timestamp_micros(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
