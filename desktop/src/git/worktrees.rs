//! The worktrees of the repository: the way to one as a project of its own, and to a new one.

use super::{Seen, seen, work};
use crate::{
    project::{Project, ask},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{
    Answer, Branches, Command, GitAction, GitName, GitNameKind, ProjectState, Worktree,
    WorktreeKind, WorktreeStart, Worktrees,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, PathPromptOptions, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable, Icon, Sizable,
    button::ButtonVariants,
    input::{Input, InputEvent, InputState},
};
use gpui_kit_assets::IconName;
use std::path::{Path, PathBuf};

/// A worktree can be a project of the application, which the pages of this one do not reach.
#[derive(Clone)]
pub enum WorktreeEvent {
    /// Have this folder as a project.
    Open(PathBuf),
    /// The user wants to remove it, and Git has nothing against it.
    AskToRemove(Worktree),
    Removed,
}

impl EventEmitter<WorktreeEvent> for WorktreesView {}

pub struct WorktreesView {
    project: Entity<Project>,
    worktrees: Option<Result<Worktrees, String>>,
    /// What the name of a branch is looked up in.
    branches: Option<Result<Branches, String>>,
    /// The state that they were read in, and how many runs there were: each can have a worktree.
    seen: (Seen, usize),
    /// The branch for a new one.
    name: Entity<InputState>,
    /// A new branch begins where those of the server do, and not at the present commit.
    from_base: bool,
    /// Where the user wants the folder, when that is not beside the main one.
    parent: Option<PathBuf>,
    /// The user has asked for something, and the answer has not come yet.
    asked: bool,
    /// What Git has done last.
    done: Option<SharedString>,
    problem: Option<SharedString>,
    _events: [Subscription; 2],
}

/// What the name of a branch leads to.
#[derive(Debug, PartialEq)]
enum Plan {
    /// It is here, and free.
    Present(GitName),
    /// It is only on a server, and gets a branch here with this name.
    Theirs(GitName, String),
    New,
    /// It is checked out, in this folder unless there is another one.
    Taken(Option<String>),
}

fn plan(name: &str, branches: &Branches) -> Plan {
    let mut local = branches.local.iter();
    if let Some(branch) = local.find(|branch| branch.name == name) {
        let is_here = branches.current.as_deref() == Some(name);
        return match &branch.worktree {
            None if !is_here => Plan::Present(GitName {
                kind: GitNameKind::Branch,
                name: name.to_owned(),
            }),
            folder => Plan::Taken(folder.clone()),
        };
    }
    for branch in &branches.remote {
        let own = branch.name.split_once('/').map(|(_, own)| own);
        let Some(own) = own.filter(|own| *own == name || branch.name == name) else {
            continue;
        };
        let of = GitName {
            kind: GitNameKind::Remote,
            name: branch.name.clone(),
        };
        return Plan::Theirs(of, own.to_owned());
    }
    Plan::New
}

/// The folder for a branch, named after the repository and the branch.
fn folder(worktrees: &Worktrees, parent: Option<&Path>, branch: &str) -> PathBuf {
    let letter = |letter: char| match letter.is_alphanumeric() || "-_.".contains(letter) {
        true => letter,
        false => '-',
    };
    let branch: String = branch.chars().map(letter).collect();
    let parent = parent.unwrap_or(Path::new(&worktrees.beside));
    parent.join(format!("{}-{branch}", worktrees.name))
}

/// Where the project is in a worktree.
fn project_folder(worktrees: &Worktrees, worktree: &Worktree) -> PathBuf {
    let path = PathBuf::from(&worktree.path);
    match worktrees.folder.trim_end_matches('/') {
        "" => path,
        folder => path.join(folder),
    }
}

fn seen_now(state: Option<&ProjectState>) -> (Seen, usize) {
    state.map_or_else(Default::default, |state| (seen(state), state.runs.len()))
}

impl WorktreesView {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hint = "Branch, one that exists or a new one";
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        Self {
            _events: [
                cx.observe_in(&project, window, |this, project, window, cx| {
                    let seen = seen_now(project.read(cx).state.as_ref());
                    if this.worktrees.is_some() && seen != this.seen {
                        this.read(window, cx);
                    }
                    // What Git is doing is a part of the page.
                    cx.notify();
                }),
                cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.create(window, cx);
                    }
                    cx.notify();
                }),
            ],
            project,
            worktrees: None,
            branches: None,
            seen: Default::default(),
            name,
            from_base: false,
            parent: None,
            asked: false,
            done: None,
            problem: None,
        }
    }

    /// Show the page anew.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.done = None;
        self.read(window, cx);
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.seen = seen_now(self.project.read(cx).state.as_ref());
        let command = Command::ReadWorktrees;
        ask(&self.project, command, window, cx, |this, answer, _, _| {
            this.worktrees = Some(answer.and_then(|answer| match answer {
                Answer::Worktrees { worktrees } => Ok(worktrees),
                _ => Err("ferrus did not return the worktrees".into()),
            }));
        });
        let command = Command::ReadBranches;
        ask(&self.project, command, window, cx, |this, answer, _, _| {
            this.branches = Some(answer.and_then(|answer| match answer {
                Answer::Branches { branches } => Ok(branches),
                _ => Err("ferrus did not return the branches".into()),
            }));
        });
    }

    fn is_idle(&self, cx: &App) -> bool {
        !self.asked && work::action(&self.project, cx).is_none()
    }

    /// Have Git do something, and go on once it has.
    fn order(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.asked = true;
        self.done = None;
        self.problem = None;
        ask(
            &self.project,
            command,
            window,
            cx,
            |this, answer, window, cx| {
                this.asked = false;
                match answer {
                    Ok(Answer::GitDone { text, stopped }) => {
                        this.done = Some(text.into());
                        if !stopped {
                            then(this, window, cx);
                        }
                    }
                    Ok(Answer::Done) => return then(this, window, cx),
                    Ok(_) => this.problem = Some("ferrus did not say what it did".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
                this.read(window, cx);
            },
        );
        cx.notify();
    }

    /// The branch that the user has written, with what it leads to.
    fn wanted(&self, cx: &App) -> Option<(String, Plan)> {
        let name = self.name.read(cx).value().trim().to_owned();
        let Some(Ok(branches)) = &self.branches else {
            return None;
        };
        let plan = plan(&name, branches);
        (!name.is_empty()).then_some((name, plan))
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((name, plan)), Some(Ok(worktrees))) = (self.wanted(cx), &self.worktrees) else {
            return;
        };
        if !self.is_idle(cx) {
            return;
        }

        let from = worktrees.base.clone().filter(|_| self.from_base);
        let parent = self.parent.as_deref();
        let (path, start) = match plan {
            Plan::Taken(_) => return,
            Plan::Present(of) => (
                folder(worktrees, parent, &name),
                WorktreeStart::Branch { of },
            ),
            Plan::Theirs(of, own) => (
                folder(worktrees, parent, &own),
                WorktreeStart::Branch { of },
            ),
            Plan::New => (
                folder(worktrees, parent, &name),
                WorktreeStart::New { name, from },
            ),
        };
        let command = Command::CreateWorktree {
            path: path.to_string_lossy().into_owned(),
            start,
        };
        self.order(command, window, cx, |this, window, cx| {
            this.name
                .update(cx, |name, cx| name.set_value("", window, cx));
        });
    }

    fn choose_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.parent = paths.into_iter().next();
                cx.notify();
            });
        })
        .detach();
    }

    /// Have the application ask about it, unless Git or Ferrus would refuse it.
    fn ask_to_remove(&mut self, worktree: Worktree, window: &mut Window, cx: &mut Context<Self>) {
        let path = worktree.path.clone();
        self.order(Command::CheckRemoval { path }, window, cx, |_, _, cx| {
            cx.emit(WorktreeEvent::AskToRemove(worktree));
        });
    }

    /// The user has agreed.
    pub fn remove(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.order(Command::RemoveWorktree { path }, window, cx, |_, _, cx| {
            cx.emit(WorktreeEvent::Removed);
        });
    }

    fn form(&self, worktrees: &Worktrees, branches: &Branches, cx: &mut Context<Self>) -> Div {
        let wanted = self.wanted(cx);
        let here = branches.current.as_deref();
        let here = here.unwrap_or("the commit that is checked out");
        let is_new = matches!(&wanted, Some((_, Plan::New)));
        let is_taken = matches!(&wanted, Some((_, Plan::Taken(_))));
        let branch = match &wanted {
            Some((_, Plan::Theirs(_, own))) => Some(own),
            Some((name, _)) => Some(name),
            None => None,
        };
        let what = match &wanted {
            None => "A folder with a branch of its own, beside this one. Files that Git ignores, such as .env, are not in it.".to_owned(),
            Some((name, Plan::Present(_))) => format!("{name} exists, and is checked out there."),
            Some((_, Plan::Theirs(of, own))) => {
                format!("{own} is on the server. The branch here follows {}.", of.name)
            }
            Some((name, Plan::New)) => match &worktrees.base {
                Some(_) => format!("{name} is a new branch. It begins at"),
                None => format!("{name} is a new branch. It begins at {here}."),
            },
            Some((name, Plan::Taken(Some(folder)))) => {
                format!("{name} is checked out in {folder}. A branch can only be in one worktree.")
            }
            Some((name, Plan::Taken(None))) => {
                format!("{name} is checked out here. A branch can only be in one worktree.")
            }
        };
        let begin = worktrees.base.as_ref().filter(|_| is_new).map(|base| {
            let choice = |id, name: &str, from_base: bool| {
                ui::choice(id, name.to_owned(), self.from_base == from_base).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.from_base = from_base;
                        cx.notify();
                    },
                ))
            };
            div()
                .flex()
                .flex_none()
                .gap_1()
                .child(choice("from-here", here, false))
                .child(choice("from-base", &base.name, true))
        });
        let colors = cx.colors();
        let place = folder(
            worktrees,
            self.parent.as_deref(),
            branch.map_or("...", |branch| branch),
        );
        let place = place.to_string_lossy().into_owned();
        let create = ui::main_button("create-worktree", "Create")
            .loading(work::action(&self.project, cx) == Some(GitAction::CreateWorktree))
            .disabled(wanted.is_none() || is_taken || !self.is_idle(cx))
            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)));
        let choose = ui::small_button("choose-parent", "Another place...")
            .ghost()
            .on_click(cx.listener(|this, _, window, cx| this.choose_parent(window, cx)));
        let line = || div().flex().items_center().gap_2();
        ui::card(cx)
            .flex_none()
            .child(
                line()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.name)))
                    .child(create),
            )
            .child(
                line()
                    .min_h(px(26.))
                    .child(
                        ui::hint(what, cx)
                            .min_w_0()
                            .when(is_taken, |hint| hint.text_color(colors.amber)),
                    )
                    .children(begin),
            )
            .child(
                line()
                    .child(ui::hint("Folder", cx).flex_none())
                    .child(ui::mono(place, cx).min_w_0().truncate())
                    .child(choose),
            )
    }

    fn row(
        &self,
        index: usize,
        worktree: &Worktree,
        worktrees: &Worktrees,
        cx: &Context<Self>,
    ) -> Div {
        let colors = cx.colors();
        let is_locked = worktree.locked.is_some();
        let is_linked = worktree.kind == WorktreeKind::Linked;
        let task = match &worktree.kind {
            WorktreeKind::Task { id, .. } => Some(id),
            _ => None,
        };
        let name = match (&worktree.branch, task) {
            (_, Some(id)) => format!("Task {id}"),
            (Some(branch), None) => branch.clone(),
            (None, None) => "A commit without a branch".into(),
        };
        let path = &worktree.path;
        let about = match &worktree.locked {
            _ if task.is_some() => "Nano works here. The folder goes when the task is done.".into(),
            _ if worktree.gone => format!("{path} was deleted or moved"),
            Some(reason) if !reason.is_empty() => format!("{path}, locked: {reason}"),
            _ => path.clone(),
        };
        let badge = match worktree.kind {
            _ if worktree.is_here => Some(("you are here", colors.accent)),
            _ if worktree.gone => Some(("folder is gone", colors.amber)),
            _ if is_locked => Some(("locked", colors.amber)),
            WorktreeKind::Main => Some(("main folder", colors.dim)),
            _ => None,
        };
        let open = (task.is_none() && !worktree.is_here && !worktree.gone).then(|| {
            let folder = project_folder(worktrees, worktree);
            ui::small_button(("open-worktree", index), "Open")
                .tooltip("Have the folder as a project of its own")
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(WorktreeEvent::Open(folder.clone()));
                }))
        });
        let remove = (is_linked && !worktree.is_here && !is_locked).then(|| {
            let (label, about) = match worktree.gone {
                true => ("Forget", "Git still has it in its list"),
                false => ("Remove", "Delete the folder. The branch stays."),
            };
            let worktree = worktree.clone();
            ui::small_button(("remove-worktree", index), label)
                .ghost()
                .tooltip(about)
                .disabled(!self.is_idle(cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_to_remove(worktree.clone(), window, cx);
                }))
        });
        let color = if task.is_some() {
            colors.dim
        } else {
            colors.accent
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(super::ROW_HEIGHT))
            .px_3()
            .when(index > 0, |line| line.border_t_1())
            .border_color(colors.border_soft)
            .child(
                Icon::new(IconName::Folder)
                    .xsmall()
                    .flex_none()
                    .text_color(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(colors.bright)
                            .child(SharedString::from(name)),
                    )
                    .child(ui::hint(about, cx).text_size(px(11.5)).truncate()),
            )
            .children(badge.map(|(text, color)| ui::badge(text, color, cx)))
            .children(remove)
            .children(open)
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let (worktrees, branches) = match (&self.worktrees, &self.branches) {
            (Some(Err(error)), _) | (_, Some(Err(error))) => {
                let error = SharedString::from(error);
                let callout = ui::callout(cx.colors().danger, cx).child(error);
                return callout.into_any_element();
            }
            (Some(Ok(worktrees)), Some(Ok(branches))) => (worktrees, branches),
            _ => return ui::hint("Reading the worktrees...", cx).into_any_element(),
        };
        let colors = cx.colors();
        let rows = worktrees.list.iter().enumerate();
        let rows = rows.map(|(index, worktree)| self.row(index, worktree, worktrees, cx));
        let list = div()
            .flex_none()
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel)
            .overflow_hidden()
            .children(rows.collect::<Vec<_>>());
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.form(worktrees, branches, cx))
            .child(list)
            .into_any_element()
    }
}

impl Render for WorktreesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.problem.as_ref().map(|problem| {
            let close = cx.listener(|this, _, _, cx| {
                this.problem = None;
                cx.notify();
            });
            work::problem(problem, close, cx)
        });
        let head = div()
            .flex_none()
            .child(ui::heading("Worktrees", cx).text_size(px(17.)))
            .child(ui::hint(
                "Folders of this repository, each with another branch. Opened as a project, one has tasks, chats, and model servers of its own.",
                cx,
            ));
        let column = div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .child(head)
            .children(work::progress(&self.project, cx))
            .children(self.done.clone().map(|done| work::done(done, cx)))
            .children(problem)
            .child(self.body(cx));
        div()
            .id("worktrees")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .p_6()
            .child(column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::Branch;

    fn worktrees(folder: &str) -> Worktrees {
        Worktrees {
            list: Vec::new(),
            beside: "/work".into(),
            name: "shop".into(),
            base: None,
            folder: folder.into(),
        }
    }

    #[test]
    fn a_name_leads_to_a_branch_that_exists_before_a_new_one() {
        let branch = |(name, folder): (&str, Option<&str>)| Branch {
            name: name.into(),
            written_at: String::new(),
            subject: String::new(),
            upstream: None,
            worktree: folder.map(Into::into),
        };
        let local = [("main", None), ("used", Some("/work/used")), ("fix", None)];
        let remote = [("origin/feat/x", None), ("origin/fix", None)];
        let branches = Branches {
            current: Some("main".into()),
            local: local.map(branch).into(),
            remote: remote.map(branch).into(),
            more: false,
        };
        let name = |kind, name: &str| GitName {
            kind,
            name: name.into(),
        };
        let theirs = || {
            let of = name(GitNameKind::Remote, "origin/feat/x");
            Plan::Theirs(of, "feat/x".into())
        };
        let cases = [
            ("main", Plan::Taken(None)),
            ("used", Plan::Taken(Some("/work/used".into()))),
            ("fix", Plan::Present(name(GitNameKind::Branch, "fix"))),
            ("feat/x", theirs()),
            ("origin/feat/x", theirs()),
            ("x", Plan::New),
        ];
        for (written, expected) in cases {
            assert_eq!(plan(written, &branches), expected, "{written}");
        }
    }

    #[test]
    fn the_folder_is_named_after_the_repository_and_the_branch() {
        let all = worktrees("");
        let beside = folder(&all, None, "feat/new page");
        assert_eq!(beside, Path::new("/work/shop-feat-new-page"));
        let elsewhere = folder(&all, Some(Path::new("/other")), "v1.2_x");
        assert_eq!(elsewhere, Path::new("/other/shop-v1.2_x"));

        let worktree = Worktree {
            path: "/work/side".into(),
            branch: None,
            kind: WorktreeKind::Linked,
            is_here: false,
            project: None,
            locked: None,
            gone: false,
        };
        let there = project_folder(&all, &worktree);
        assert_eq!(there.to_str(), Some("/work/side"));
        let there = project_folder(&worktrees("crates/app/"), &worktree);
        assert_eq!(there, Path::new("/work/side/crates/app"));
    }
}
