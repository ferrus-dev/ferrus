//! The pages of one opened project, and what the top bar says about them.

use crate::{
    chat::Chat,
    chats,
    comments::{Comments, DiscussComments, OpenDiscussion, OpenTaskChanges},
    files::Files,
    git::{
        AskToPull, Git, OpenCommit, OpenUncommitted,
        commit::CommitView,
        uncommitted::{AskToCommit, Committed, UncommittedView},
    },
    held::Held,
    history::View,
    milestones::{OpenChecks, StartMilestones},
    project::{Project, ProjectEvent},
    review::{OpenReview, ReviewView},
    settings::Settings,
    spec::{ArchiveSpec, ReviewSpec, SpecView},
    specs::{NewSpec, OpenSpec, Specs},
    task::{OpenChanges, OpenRun, TaskView},
    tasks::{OpenTask, Tasks},
    theme::Colors,
    ui,
    write::WriteSpec,
};
use ferrus::bridge::{Command, Conversation, ConversationKind};
use futures::channel::oneshot::Receiver;
use gpui::{
    AnyElement, App, Context, Entity, PromptLevel, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::{Icon, Sizable};
use gpui_kit_assets::IconName;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Tasks,
    Task,
    /// The saved patch of the task.
    Changes,
    Specs,
    Spec,
    /// A review of a specification.
    Review,
    WriteSpec,
    Files,
    Git,
    Commit,
    Uncommitted,
    Chat,
    Settings,
}

pub struct Workspace {
    pub project: Entity<Project>,
    pub page: Page,
    tasks: Entity<Tasks>,
    specs: Entity<Specs>,
    write: Entity<WriteSpec>,
    chat: Entity<Chat>,
    settings: Entity<Settings>,
    task: Held<TaskView>,
    review: Held<ReviewView>,
    pub files: Entity<Files>,
    git: Entity<Git>,
    commit: Option<Entity<CommitView>>,
    uncommitted: Entity<UncommittedView>,
    /// Whether the sidebar lists the archived conversations.
    pub archived_open: bool,
    /// The conversation whose menu is open.
    pub chat_menu: Option<String>,
    spec: Option<(SharedString, Entity<SpecView>, Vec<Subscription>)>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tasks = cx.new(|cx| Tasks::new(project.clone(), window, cx));
        let specs = cx.new(|cx| Specs::new(project.clone(), window, cx));
        let write = cx.new(|cx| WriteSpec::new(project.clone(), window, cx));
        let chat = cx.new(|cx| Chat::new(project.clone(), window, cx));
        let files = cx.new(|cx| Files::new(project.clone(), window, cx));
        let git = cx.new(|cx| Git::new(project.clone(), window, cx));
        let uncommitted = cx.new(|cx| UncommittedView::new(project.clone(), window, cx));
        let comments = files.read(cx).comments.clone();
        let mut _subscriptions = vec![
            cx.observe(&project, |_, _, cx| cx.notify()),
            cx.subscribe_in(&project, window, |this, _, event, window, cx| match event {
                ProjectEvent::Notice(level, text) => {
                    ui::notify(*level, text.clone(), window, cx);
                }
                ProjectEvent::Deleted { shown: true, .. } if this.page == Page::Chat => {
                    this.open_specs(window, cx);
                }
                ProjectEvent::OpenLanguageServers => {
                    this.settings
                        .update(cx, |settings, _| settings.choose_language_servers());
                    this.open_settings(window, cx);
                }
                ProjectEvent::OpenModelSettings => {
                    this.settings
                        .update(cx, |settings, _| settings.choose_suggestions());
                    this.open_settings(window, cx);
                }
                ProjectEvent::Found(found) => {
                    let is_beside = this.page != Page::Files;
                    if is_beside {
                        this.open_files(window, cx);
                    }
                    this.files.update(cx, |files, cx| {
                        if is_beside {
                            // The file was open beside the changes it is a part of.
                            files.go_to(&found.from.path, found.from.at, window, cx);
                        }
                        files.arrive(found, window, cx);
                    });
                }
                _ => {}
            }),
            cx.subscribe_in(&tasks, window, |this, _, OpenTask(id), window, cx| {
                this.open_task(id.clone(), window, cx);
            }),
            cx.subscribe_in(&tasks, window, |this, _, OpenSpec(path), window, cx| {
                this.open_spec(path.clone(), window, cx);
            }),
            cx.subscribe_in(&specs, window, |this, _, OpenSpec(path), window, cx| {
                this.open_spec(path.clone(), window, cx);
            }),
            cx.subscribe_in(&specs, window, |this, _, new, window, cx| match new {
                NewSpec::ByHand => this.write_spec(window, cx),
                NewSpec::WithNano => this.new_chat(ConversationKind::Spec, window, cx),
            }),
            cx.subscribe_in(&write, window, |this, _, OpenSpec(path), window, cx| {
                this.open_spec(path.clone(), window, cx);
            }),
            cx.subscribe_in(&tasks, window, |this, _, start, window, cx| {
                this.start_milestones(start, window, cx);
            }),
            cx.subscribe_in(&tasks, window, |this, _, OpenChecks, window, cx| {
                this.open_checks(window, cx);
            }),
            cx.subscribe_in(&chat, window, |this, _, OpenTask(id), window, cx| {
                this.open_task(id.clone(), window, cx);
            }),
            cx.subscribe_in(&chat, window, |this, _, OpenSpec(path), window, cx| {
                this.open_spec(path.clone(), window, cx);
            }),
            cx.subscribe_in(&chat, window, |this, _, OpenReview(id), window, cx| {
                this.open_review(id.clone(), window, cx);
            }),
            cx.subscribe_in(&git, window, |this, _, OpenCommit(id), window, cx| {
                this.open_commit(id.clone(), window, cx);
            }),
            cx.subscribe_in(&git, window, |this, _, OpenUncommitted, window, cx| {
                this.open_uncommitted(window, cx);
            }),
            cx.subscribe_in(&git, window, |this, _, AskToPull, window, cx| {
                this.pull(window, cx);
            }),
            cx.subscribe_in(&uncommitted, window, |this, _, AskToCommit, window, cx| {
                this.commit_files(window, cx);
            }),
            cx.subscribe_in(
                &uncommitted,
                window,
                |this, _, Committed(done), window, cx| {
                    if this.page == Page::Uncommitted {
                        this.open_git(window, cx);
                    }
                    this.git
                        .update(cx, |git, cx| git.tell(Some(done.clone()), cx));
                },
            ),
            // The user may come back from a terminal or from another editor.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.look_at_git(window, cx);
                }
            }),
            // The file that is open is a part of the history.
            cx.observe(&files, |_, _, cx| cx.notify()),
        ];
        _subscriptions.extend(Self::comment_events(&comments, window, cx));
        // The page a project opens with.
        specs.update(cx, |specs, cx| specs.read(window, cx));
        Self {
            specs,
            write,
            chat,
            settings: cx.new(|cx| Settings::new(project.clone(), window, cx)),
            tasks,
            project,
            page: Page::Specs,
            task: Held::default(),
            review: Held::default(),
            files,
            git,
            commit: None,
            uncommitted,
            archived_open: false,
            chat_menu: None,
            spec: None,
            _subscriptions,
        }
    }

    /// What is on screen, in the terms of the history.
    pub fn view(&self, cx: &App) -> View {
        let task = self.task.id().map(ToString::to_string);
        let spec = self.spec.as_ref().map(|(path, ..)| path.to_string());
        match self.page {
            Page::Tasks => View::Tasks,
            Page::Task => task.map_or(View::Tasks, View::Task),
            Page::Changes => task.map_or(View::Tasks, View::Changes),
            Page::Review => {
                let review = self.review.id().map(ToString::to_string);
                review.map_or(View::Specs, View::Review)
            }
            Page::Files => View::Files(self.files.read(cx).stay()),
            Page::Git => View::Git,
            Page::Commit => {
                let commit = self.commit.as_ref();
                commit.map_or(View::Git, |view| {
                    View::Commit(view.read(cx).id().to_string())
                })
            }
            Page::Uncommitted => View::Uncommitted,
            Page::Specs => View::Specs,
            Page::Spec => spec.map_or(View::Specs, View::Spec),
            Page::WriteSpec => View::WriteSpec,
            Page::Chat => {
                let chat = &self.project.read(cx).chat;
                match &chat.run_id {
                    Some(run_id) => View::Chat(run_id.clone()),
                    None => View::NewChat(chat.kind),
                }
            }
            Page::Settings => View::Settings,
        }
    }

    /// Return to what was on screen before.
    pub fn go(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        match view {
            View::Tasks => self.show(Page::Tasks, cx),
            View::Settings => self.open_settings(window, cx),
            View::Task(id) => {
                self.hold_task(id, window, cx);
                self.show(Page::Task, cx);
            }
            View::Changes(id) => {
                self.hold_task(id, window, cx);
                self.show(Page::Changes, cx);
            }
            View::Review(id) => self.open_review(id, window, cx),
            View::Files(stay) => {
                self.open_files(window, cx);
                if let Some(stay) = stay {
                    self.files
                        .update(cx, |files, cx| files.return_to(&stay, window, cx));
                }
            }
            View::Git => self.open_git(window, cx),
            View::Commit(id) => self.open_commit(id, window, cx),
            View::Uncommitted => self.open_uncommitted(window, cx),
            View::Specs => self.open_specs(window, cx),
            View::Spec(path) => {
                self.hold_spec(path, window, cx);
                self.show(Page::Spec, cx);
            }
            View::WriteSpec => self.write_spec(window, cx),
            View::Chat(run_id) => self.open_chat(run_id, cx),
            View::NewChat(kind) => {
                // An empty chat may hold a message on its way, so it is not cleared again.
                let chat = &self.project.read(cx).chat;
                if chat.run_id.is_some() || chat.kind != kind {
                    if matches!(
                        kind,
                        ConversationKind::Archive
                            | ConversationKind::Tasks
                            | ConversationKind::Review
                    ) {
                        // It never started, and starts from its specification.
                        return self.open_specs(window, cx);
                    }
                    self.project
                        .update(cx, |project, cx| project.new_conversation(kind, cx));
                }
                self.show(Page::Chat, cx);
            }
        }
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Chat {
            self.project
                .update(cx, |project, cx| project.refresh_models(cx));
        }
        self.page = page;
        cx.notify();
    }

    pub fn open_chat(&mut self, run_id: String, cx: &mut Context<Self>) {
        self.project
            .update(cx, |project, cx| project.open_conversation(run_id, cx));
        self.show(Page::Chat, cx);
    }

    pub fn new_chat(
        &mut self,
        kind: ConversationKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project
            .update(cx, |project, cx| project.new_conversation(kind, cx));
        self.chat.update(cx, |chat, cx| chat.focus(window, cx));
        self.show(Page::Chat, cx);
    }

    pub fn open_specs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.specs.update(cx, |specs, cx| specs.read(window, cx));
        self.show(Page::Specs, cx);
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.open(window, cx));
        self.show(Page::Settings, cx);
    }

    fn open_checks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, _| settings.choose_checks());
        self.open_settings(window, cx);
    }

    fn write_spec(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.write.update(cx, |write, cx| write.open(window, cx));
        self.show(Page::WriteSpec, cx);
    }

    /// Whether closing the project would lose text of the user.
    pub fn has_unsaved_text(&self, cx: &App) -> bool {
        self.write.read(cx).is_changed(cx)
            || self.uncommitted.read(cx).has_unsaved_text(cx)
            || self.files.read(cx).has_unsaved_text(cx)
            || self.task.unsaved(cx).next().is_some()
            || self.review.unsaved(cx).next().is_some()
    }

    /// Take a conversation out of the list, or put it back.
    pub fn archive_chat(
        &mut self,
        chat: &Conversation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = Command::ArchiveConversation {
            run_id: chat.run_id.clone(),
            archived: !chat.archived,
        };
        if !chat.live {
            return self
                .project
                .update(cx, |project, cx| project.order(order, cx));
        }

        let answer = window.prompt(
            PromptLevel::Warning,
            "End this chat and archive it?",
            Some("It can still be read, but Nano does not go on with it."),
            &["End and archive", "Cancel"],
            cx,
        );
        self.when_agreed(answer, cx, move |project, cx| project.order(order, cx));
    }

    /// Remove a conversation for good, once the user agrees.
    pub fn delete_chat(
        &mut self,
        chat: &Conversation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut detail = format!(
            "{}\n\nWhat was said and done in it cannot be brought back. The files of the project stay as they are.",
            chats::title(chat)
        );
        if chat.kind != ConversationKind::Work {
            detail.push_str(" What it used no longer counts in the usage of its specification.");
        }
        let run_id = chat.run_id.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            "Delete this chat for good?",
            Some(&detail),
            &["Delete", "Cancel"],
            cx,
        );
        self.when_agreed(answer, cx, move |project, cx| {
            project.delete_conversation(run_id, cx);
        });
    }

    fn when_agreed(
        &self,
        answer: Receiver<usize>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Project, &mut Context<Project>) + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.project.update(cx, then));
            }
        })
        .detach();
    }

    fn archive_spec(
        &mut self,
        path: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.converse("End it and archive", window, cx, move |project, cx| {
            project.archive(path, &title, cx);
        });
    }

    fn review_spec(
        &mut self,
        path: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.converse("End it and review", window, cx, move |project, cx| {
            project.review(path, &title, cx);
        });
    }

    fn start_milestones(
        &mut self,
        start: &StartMilestones,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let StartMilestones { path, milestones } = start.clone();
        self.converse("End it and start", window, cx, move |project, cx| {
            project.start_milestones(path, &milestones, cx);
        });
    }

    /// Two conversations about specifications cannot be live, so the user decides about the other.
    fn converse(
        &mut self,
        agree: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        start: impl FnOnce(&mut Project, &mut Context<Project>) + 'static,
    ) {
        let ends = self.project.read(cx).has_live(ConversationKind::Spec);
        let answer = ends.then(|| {
            window.prompt(
                PromptLevel::Warning,
                "End the other conversation?",
                Some("Nano is in another conversation about a specification. A draft that is not saved stays there as text."),
                &[agree, "Cancel"],
                cx,
            )
        });
        let begin = move |this: &mut Self, cx: &mut Context<Self>| {
            this.project.update(cx, start);
            this.show(Page::Chat, cx);
        };
        let Some(answer) = answer else {
            return begin(self, cx);
        };
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, begin);
            }
        })
        .detach();
    }

    fn open_spec(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.spec = None;
        self.hold_spec(path, window, cx);
        self.show(Page::Spec, cx);
    }

    /// Keep the view of this specification, or make one in place of another's.
    fn hold_spec(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((held, view, _)) = &self.spec
            && *held == path
        {
            // It may have been archived meanwhile, which changes no task.
            return view.update(cx, |view, cx| view.read(window, cx));
        }

        let view = cx.new(|cx| SpecView::new(self.project.clone(), path.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&view, window, |this, _, OpenTask(id), window, cx| {
                this.open_task(id.clone(), window, cx);
            }),
            cx.subscribe_in(&view, window, |this, _, OpenReview(id), window, cx| {
                this.open_review(id.clone(), window, cx);
            }),
            cx.subscribe_in(&view, window, |this, _, event, window, cx| {
                let ArchiveSpec { path, title } = event;
                this.archive_spec(path.clone(), title.clone(), window, cx);
            }),
            cx.subscribe_in(&view, window, |this, _, event, window, cx| {
                let ReviewSpec { path, title } = event;
                this.review_spec(path.clone(), title.clone(), window, cx);
            }),
            cx.subscribe_in(&view, window, |this, _, start, window, cx| {
                this.start_milestones(start, window, cx);
            }),
            cx.subscribe_in(&view, window, |this, _, OpenChecks, window, cx| {
                this.open_checks(window, cx);
            }),
        ];
        self.spec = Some((path.into(), view, subscriptions));
    }

    fn open_task(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.task.renew(cx);
        self.hold_task(id, window, cx);
        self.show(Page::Task, cx);
    }

    /// Keep the view of this task, or make one in place of another task's.
    fn hold_task(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.task.switch(&id, cx) {
            // Its comments may have been sent from a chat meanwhile.
            return view.update(cx, |view, cx| view.read(window, cx));
        }

        let view = cx.new(|cx| TaskView::new(self.project.clone(), id.clone(), window, cx));
        let comments = view.read(cx).changes.read(cx).comments.clone();
        let mut subscriptions = vec![
            cx.subscribe(&view, |this, _, OpenRun(run_id), cx| {
                this.open_chat(run_id.clone(), cx);
            }),
            cx.subscribe_in(
                &view,
                window,
                |this, view, OpenChanges(path), window, cx| {
                    let changes = view.read(cx).changes.clone();
                    changes.update(cx, |changes, cx| changes.open(path.as_deref(), window, cx));
                    this.show(Page::Changes, cx);
                },
            ),
        ];
        subscriptions.extend(Self::comment_events(&comments, window, cx));
        self.task.show(id, view, subscriptions);
    }

    fn open_review(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.review.switch(&id, cx) {
            view.update(cx, |view, cx| view.read(window, cx));
        } else {
            let view = cx.new(|cx| ReviewView::new(self.project.clone(), id.clone(), window, cx));
            let comments = view.read(cx).changes.read(cx).comments.clone();
            let mut subscriptions = vec![
                cx.subscribe_in(&view, window, |this, _, OpenTask(id), window, cx| {
                    this.open_task(id.clone(), window, cx);
                }),
                // Its title is a part of the top bar.
                cx.observe(&view, |_, _, cx| cx.notify()),
            ];
            subscriptions.extend(Self::comment_events(&comments, window, cx));
            self.review.show(id, view, subscriptions);
        }
        self.show(Page::Review, cx);
    }

    pub fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.update(cx, |files, cx| files.refresh(window, cx));
        self.show(Page::Files, cx);
    }

    pub fn open_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |git, cx| {
            git.tell(None, cx);
            git.read(window, cx);
        });
        self.show(Page::Git, cx);
    }

    fn open_uncommitted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.uncommitted
            .update(cx, |view, cx| view.read(window, cx));
        self.show(Page::Uncommitted, cx);
    }

    /// Read again what is on the screen of the repository.
    fn look_at_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            Page::Git => self.git.update(cx, |git, cx| git.read(window, cx)),
            Page::Uncommitted => self
                .uncommitted
                .update(cx, |view, cx| view.read(window, cx)),
            _ => {}
        }
    }

    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.unsaved_files(cx).first() {
            let text = format!(
                "Save {path} first, or undo what you wrote there: the server may have another version of it."
            );
            return ui::complain(text, window, cx);
        }
        self.git
            .update(cx, |git, cx| git.synchronize(Command::Pull, window, cx));
    }

    fn commit_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.unsaved_files(cx);
        let view = self.uncommitted.read(cx);
        if let Some(path) = unsaved.iter().find(|path| view.is_for_commit(path)) {
            let text = format!("Save {path} first. Only what is saved can be committed.");
            return ui::complain(text, window, cx);
        }
        self.uncommitted
            .update(cx, |view, cx| view.commit(window, cx));
    }

    /// The files with text that is not on the disk, in any editor.
    fn unsaved_files(&self, cx: &App) -> Vec<SharedString> {
        let tasks = self.task.views().map(|view| &view.read(cx).changes);
        let reviews = self.review.views().map(|view| &view.read(cx).changes);
        let edited = tasks.chain(reviews);
        let edited = edited.filter_map(|changes| changes.read(cx).unsaved_file(cx));
        let files = self.files.read(cx).unsaved_files(cx);
        files.cloned().chain(edited).collect()
    }

    fn open_commit(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .commit
            .as_ref()
            .filter(|view| *view.read(cx).id() == id)
        {
            Some(view) => view.update(cx, |view, cx| view.read(window, cx)),
            None => {
                let project = self.project.clone();
                self.commit = Some(cx.new(|cx| CommitView::new(project, id.into(), window, cx)));
            }
        }
        self.show(Page::Commit, cx);
    }

    /// Where the comments on something lead to.
    fn comment_events(
        comments: &Entity<Comments>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 4] {
        [
            cx.subscribe_in(comments, window, |this, _, event, window, cx| {
                let OpenTaskChanges { task, path } = event;
                this.open_task(task.clone(), window, cx);
                if let Some(task) = this.task.view() {
                    let changes = task.read(cx).changes.clone();
                    changes.update(cx, |changes, cx| changes.open(path.as_deref(), window, cx));
                    this.show(Page::Changes, cx);
                }
            }),
            cx.subscribe_in(comments, window, |this, _, OpenTask(id), window, cx| {
                this.open_task(id.clone(), window, cx);
            }),
            cx.subscribe(comments, |this, _, OpenDiscussion(run_id), cx| {
                this.open_chat(run_id.clone(), cx);
            }),
            cx.subscribe_in(
                comments,
                window,
                |this, _, DiscussComments(on), window, cx| {
                    let on = on.clone();
                    this.converse("End it and start", window, cx, move |project, cx| {
                        project.discuss_comments(on, cx);
                    });
                },
            ),
        ]
    }

    /// The run on screen, when it belongs to a task.
    fn shown_run(&self, cx: &App) -> Option<(SharedString, SharedString)> {
        let project = self.project.read(cx);
        let run_id = project.chat.run_id.as_ref()?;
        let run = project
            .state
            .as_ref()?
            .runs
            .iter()
            .find(|run| run.id == *run_id)?;
        let role = match run.role.as_str() {
            "supervisor" => "review",
            _ => "work",
        };
        Some((run.task_id.clone().into(), role.into()))
    }

    /// The name of the page, for the top bar.
    pub fn crumbs(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let mut crumbs: Vec<(SharedString, Option<Page>)> = vec![(
            self.project.read(cx).info.name.clone().into(),
            Some(Page::Specs),
        )];
        match self.page {
            Page::Tasks => crumbs.push(("tasks".into(), None)),
            Page::Settings => crumbs.push(("settings".into(), None)),
            Page::Task => {
                crumbs.push(("tasks".into(), Some(Page::Tasks)));
                crumbs.extend(self.task.id().map(|id| (id.clone(), None)));
            }
            Page::Changes => {
                crumbs.push(("tasks".into(), Some(Page::Tasks)));
                let task = self.task.id();
                crumbs.extend(task.map(|id| (id.clone(), Some(Page::Task))));
                crumbs.push(("changes".into(), None));
            }
            Page::Files => crumbs.push(("files".into(), None)),
            Page::Git => crumbs.push(("git".into(), None)),
            Page::Uncommitted => {
                crumbs.push(("git".into(), Some(Page::Git)));
                crumbs.push(("changes".into(), None));
            }
            Page::Commit => {
                crumbs.push(("git".into(), Some(Page::Git)));
                let commit = self.commit.as_ref();
                crumbs.extend(commit.map(|view| (view.read(cx).short_id(), None)));
            }
            Page::Review => {
                crumbs.push(("specifications".into(), Some(Page::Specs)));
                let review = self.review.view().and_then(|view| view.read(cx).spec());
                if let Some((path, title)) = review {
                    // The way back is to its own specification.
                    let held = self.spec.as_ref().is_some_and(|(held, ..)| *held == path);
                    crumbs.push((title.to_owned().into(), held.then_some(Page::Spec)));
                }
                crumbs.push(("review".into(), None));
            }
            Page::Chat => match self.shown_run(cx) {
                Some((task, role)) => {
                    let known = self.task.id() == Some(&task);
                    crumbs.push((task, known.then_some(Page::Task)));
                    crumbs.push((role, None));
                }
                None => match self.project.read(cx).chat.kind {
                    ConversationKind::Work => crumbs.push(("chat".into(), None)),
                    ConversationKind::Spec => {
                        crumbs.push(("specifications".into(), Some(Page::Specs)));
                        crumbs.push(("draft".into(), None));
                    }
                    ConversationKind::Archive => {
                        crumbs.push(("specifications".into(), Some(Page::Specs)));
                        crumbs.push(("archive".into(), None));
                    }
                    ConversationKind::Tasks if self.project.read(cx).chat.comments_on.is_some() => {
                        crumbs.push(("comments".into(), None));
                    }
                    ConversationKind::Tasks => {
                        crumbs.push(("specifications".into(), Some(Page::Specs)));
                        crumbs.push(("new tasks".into(), None));
                    }
                    ConversationKind::Review => {
                        crumbs.push(("specifications".into(), Some(Page::Specs)));
                        crumbs.push(("review".into(), None));
                    }
                },
            },
            Page::Specs => crumbs.push(("specifications".into(), None)),
            Page::WriteSpec => {
                crumbs.push(("specifications".into(), Some(Page::Specs)));
                crumbs.push(("new".into(), None));
            }
            Page::Spec => {
                crumbs.push(("specifications".into(), Some(Page::Specs)));
                if let Some((path, view, _)) = &self.spec {
                    let title = view.read(cx).title().map(|title| title.to_owned().into());
                    crumbs.push((title.unwrap_or_else(|| path.clone()), None));
                }
            }
        }

        let last = crumbs.len() - 1;
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .children(crumbs.into_iter().enumerate().map(|(index, (name, page))| {
                let crumb = ui::mono(name, cx)
                    .id(("crumb", index))
                    .text_size(px(12.5))
                    .truncate()
                    .text_color(if index == last {
                        colors.bright
                    } else {
                        colors.dim
                    });
                let crumb = match page {
                    Some(page) if index != last => crumb
                        .cursor_pointer()
                        .hover(|crumb| crumb.text_color(colors.bright))
                        .on_click(cx.listener(move |this, _, window, cx| match page {
                            Page::Specs => this.open_specs(window, cx),
                            Page::Git => this.open_git(window, cx),
                            page => this.show(page, cx),
                        })),
                    _ => crumb,
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(index > 0, |row| {
                        row.child(ui::mono("/", cx).text_color(colors.border_strong))
                    })
                    .child(crumb)
            }))
            .into_any_element()
    }

    /// The queue and the branch, for the end of the top bar.
    pub fn status(&self, cx: &App) -> AnyElement {
        let colors = cx.colors();
        let project = self.project.read(cx);
        let state = project.state.as_ref();
        let branch = state.and_then(|state| state.branch.clone());
        let queue = project.failure.is_none() && state.is_some_and(|state| state.queue_running);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .pr(px(18.))
            .when(queue, |bar| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(ui::pulse("queue-pulse", cx))
                        .child(ui::mono("queue", cx).text_color(colors.dim)),
                )
            })
            .when_some(branch, |bar, branch| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(colors.dim)
                        .child(Icon::new(IconName::GitBranch).xsmall())
                        .child(ui::mono(branch, cx)),
                )
            })
            .into_any_element()
    }

    fn lost(&self, reason: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .p_6()
            .child(
                ui::callout(colors.danger, cx)
                    .max_w(px(560.))
                    .child(ui::heading("This project is not connected", cx))
                    .child(div().child(reason)),
            )
            .child(
                ui::main_button("reconnect", "Connect again").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.project.update(cx, |project, cx| project.connect(cx));
                    },
                )),
            )
            .into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self.project.read(cx).failure.clone();
        match (failure, self.page) {
            (Some(reason), _) => self.lost(reason, cx),
            (None, Page::Tasks) => self.tasks.clone().into_any_element(),
            (None, Page::Chat) => self.chat.clone().into_any_element(),
            (None, Page::Settings) => self.settings.clone().into_any_element(),
            (None, Page::Specs) => self.specs.clone().into_any_element(),
            (None, Page::WriteSpec) => self.write.clone().into_any_element(),
            (None, Page::Spec) => match &self.spec {
                Some((_, view, _)) => view.clone().into_any_element(),
                None => self.specs.clone().into_any_element(),
            },
            (None, page @ (Page::Task | Page::Changes)) => match self.task.view() {
                Some(view) if page == Page::Changes => {
                    view.read(cx).changes.clone().into_any_element()
                }
                Some(view) => view.clone().into_any_element(),
                None => self.tasks.clone().into_any_element(),
            },
            (None, Page::Review) => match self.review.view() {
                Some(view) => view.clone().into_any_element(),
                None => self.specs.clone().into_any_element(),
            },
            (None, Page::Files) => self.files.clone().into_any_element(),
            (None, Page::Git) => self.git.clone().into_any_element(),
            (None, Page::Uncommitted) => self.uncommitted.clone().into_any_element(),
            (None, Page::Commit) => match &self.commit {
                Some(view) => view.clone().into_any_element(),
                None => self.git.clone().into_any_element(),
            },
        }
    }
}
