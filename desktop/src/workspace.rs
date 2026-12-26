//! The pages of one opened project, and what the top bar says about them.

use crate::{
    chat::Chat,
    history::View,
    project::{Project, ProjectEvent},
    settings::Settings,
    task::{OpenChanges, OpenRun, TaskView},
    tasks::{OpenTask, Tasks},
    theme::Colors,
    ui,
};
use gpui::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{Icon, Sizable};
use gpui_kit_assets::IconName;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Tasks,
    Task,
    /// The saved patch of the task.
    Changes,
    Chat,
    Settings,
}

pub struct Workspace {
    pub project: Entity<Project>,
    pub page: Page,
    tasks: Entity<Tasks>,
    chat: Entity<Chat>,
    settings: Entity<Settings>,
    task: Option<(SharedString, Entity<TaskView>, [Subscription; 2])>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tasks = cx.new(|cx| Tasks::new(project.clone(), window, cx));
        let _subscriptions = vec![
            cx.observe(&project, |_, _, cx| cx.notify()),
            cx.subscribe_in(&project, window, |_, _, event, window, cx| {
                if let ProjectEvent::Notice(level, text) = event {
                    ui::notify(*level, text.clone(), window, cx);
                }
            }),
            cx.subscribe_in(&tasks, window, |this, _, OpenTask(id), window, cx| {
                this.open_task(id.clone(), window, cx);
            }),
        ];
        Self {
            chat: cx.new(|cx| Chat::new(project.clone(), window, cx)),
            settings: cx.new(|cx| Settings::new(project.clone(), window, cx)),
            tasks,
            project,
            page: Page::Tasks,
            task: None,
            _subscriptions,
        }
    }

    /// What is on screen, in the terms of the history.
    pub fn view(&self, cx: &App) -> View {
        match (self.page, &self.task) {
            (Page::Task, Some((id, ..))) => View::Task(id.to_string()),
            (Page::Changes, Some((id, ..))) => View::Changes(id.to_string()),
            (Page::Tasks | Page::Task | Page::Changes, _) => View::Tasks,
            (Page::Chat, _) => View::Chat(self.project.read(cx).chat.run_id.clone()),
            (Page::Settings, _) => View::Settings,
        }
    }

    /// Return to what was on screen before.
    pub fn go(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        match view {
            View::Tasks => self.show(Page::Tasks, cx),
            View::Settings => self.show(Page::Settings, cx),
            View::Task(id) => {
                self.hold_task(id, window, cx);
                self.show(Page::Task, cx);
            }
            View::Changes(id) => {
                self.hold_task(id, window, cx);
                self.show(Page::Changes, cx);
            }
            View::Chat(Some(run_id)) => self.open_chat(run_id, cx),
            View::Chat(None) => {
                // An empty chat may hold a message on its way, so it is not cleared again.
                if self.project.read(cx).chat.run_id.is_some() {
                    self.project
                        .update(cx, |project, cx| project.new_conversation(cx));
                }
                self.show(Page::Chat, cx);
            }
        }
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    pub fn open_chat(&mut self, run_id: String, cx: &mut Context<Self>) {
        self.project
            .update(cx, |project, cx| project.open_conversation(run_id, cx));
        self.show(Page::Chat, cx);
    }

    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.project
            .update(cx, |project, cx| project.new_conversation(cx));
        self.chat.update(cx, |chat, cx| chat.focus(window, cx));
        self.show(Page::Chat, cx);
    }

    fn open_task(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.task = None;
        self.hold_task(id, window, cx);
        self.show(Page::Task, cx);
    }

    /// Keep the view of this task, or make one in place of another task's.
    fn hold_task(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.as_ref().is_some_and(|(held, ..)| *held == id) {
            return;
        }

        let view = cx.new(|cx| TaskView::new(self.project.clone(), id.clone(), window, cx));
        let subscriptions = [
            cx.subscribe(&view, |this, _, OpenRun(run_id), cx| {
                this.open_chat(run_id.clone(), cx);
            }),
            cx.subscribe(&view, |this, view, OpenChanges(path), cx| {
                let changes = view.read(cx).changes.clone();
                changes.update(cx, |changes, cx| changes.open(path.as_deref(), cx));
                this.show(Page::Changes, cx);
            }),
        ];
        self.task = Some((id.into(), view, subscriptions));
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
            Some(Page::Tasks),
        )];
        match self.page {
            Page::Tasks => crumbs.push(("tasks".into(), None)),
            Page::Settings => crumbs.push(("settings".into(), None)),
            Page::Task => {
                crumbs.push(("tasks".into(), Some(Page::Tasks)));
                if let Some((id, ..)) = &self.task {
                    crumbs.push((id.clone(), None));
                }
            }
            Page::Changes => {
                crumbs.push(("tasks".into(), Some(Page::Tasks)));
                if let Some((id, ..)) = &self.task {
                    crumbs.push((id.clone(), Some(Page::Task)));
                }
                crumbs.push(("changes".into(), None));
            }
            Page::Chat => match self.shown_run(cx) {
                Some((task, role)) => {
                    let known = self.task.as_ref().is_some_and(|(id, ..)| *id == task);
                    crumbs.push((task, known.then_some(Page::Task)));
                    crumbs.push((role, None));
                }
                None => crumbs.push(("chat".into(), None)),
            },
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
                        .on_click(cx.listener(move |this, _, _, cx| this.show(page, cx))),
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
            (None, page @ (Page::Task | Page::Changes)) => match &self.task {
                Some((_, view, _)) if page == Page::Changes => {
                    view.read(cx).changes.clone().into_any_element()
                }
                Some((_, view, _)) => view.clone().into_any_element(),
                None => self.tasks.clone().into_any_element(),
            },
        }
    }
}
