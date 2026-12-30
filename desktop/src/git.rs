//! The repository of the project: its commits, what is not committed yet, and the way to its server.

pub mod branches;
pub mod commit;
pub mod uncommitted;
mod work;
pub mod worktrees;

use crate::{
    project::{Project, ask},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{
    Answer, Command, Commit, GitAction, GitHistory, GitName, GitNameKind, ProjectState,
};
use gpui::{
    App, Context, Div, Entity, EventEmitter, SharedString, Stateful, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
};
use gpui_kit_assets::IconName;
use std::ops::Range;

const ROW_HEIGHT: f32 = 50.;
const NAME_WIDTH: f32 = 180.;
/// More branches and tags of one commit are only counted.
const NAMES: usize = 3;
/// Older commits are read when this few are left below.
const AHEAD: usize = 30;

/// A commit was chosen, by its ID.
pub struct OpenCommit(pub String);

/// The files that are not committed yet are to be shown.
pub struct OpenUncommitted;

/// The branches are to be shown.
pub struct OpenBranches;

/// The worktrees are to be shown.
pub struct OpenWorktrees;

/// The user wants to pull. That changes files, and text of them may not be saved yet.
pub struct AskToPull;

impl EventEmitter<OpenCommit> for Git {}
impl EventEmitter<OpenUncommitted> for Git {}
impl EventEmitter<OpenBranches> for Git {}
impl EventEmitter<OpenWorktrees> for Git {}
impl EventEmitter<AskToPull> for Git {}

pub struct Git {
    project: Entity<Project>,
    history: Option<Result<GitHistory, String>>,
    /// The state that the history was read in: a commit or another branch changes it.
    seen: Seen,
    older: Older,
    /// The user has asked for it, and the state of the project does not have it yet.
    asked: bool,
    /// What Git has done last.
    done: Option<SharedString>,
    problem: Option<SharedString>,
    /// Where the user was in the list, for the way back from a commit.
    scroll: UniformListScrollHandle,
    _project: Subscription,
}

/// Whether there is a repository, its branch, its commit, and how many tasks are complete: each of
/// them has changed files.
type Seen = (bool, Option<String>, Option<String>, usize);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Older {
    Waiting,
    Reading,
    /// They are not asked for again until the user does.
    Failed,
}

fn seen(state: &ProjectState) -> Seen {
    let tasks = state.tasks.iter();
    let complete = tasks.filter(|task| task.status == "complete").count();
    let (branch, head) = (state.branch.clone(), state.head.clone());
    (state.git, branch, head, complete)
}

impl Git {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            _project: cx.observe_in(&project, window, |this, project, window, cx| {
                let state = project.read(cx).state.as_ref();
                let seen = state.map(seen).unwrap_or_default();
                // Until the page is opened there is no history to keep up to date.
                if this.history.is_some() && seen != this.seen {
                    this.read(window, cx);
                }
                // What Git is doing is a part of the page.
                cx.notify();
            }),
            project,
            history: None,
            seen: Seen::default(),
            older: Older::Waiting,
            asked: false,
            done: None,
            problem: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.project.read(cx).state.as_ref();
        self.seen = state.map(seen).unwrap_or_default();
        let command = Command::ReadHistory {
            head: None,
            skip: 0,
        };
        ask(&self.project, command, window, cx, |this, answer, _, _| {
            let before = this.history.take().and_then(Result::ok);
            this.older = Older::Waiting;
            this.history = Some(answer.and_then(|answer| match answer {
                Answer::History { history } => Ok(renewed(before, history)),
                _ => Err("ferrus did not return the history".into()),
            }));
        });
    }

    /// Say what Git has done. It stays until the page is opened anew, or Git does something else.
    pub fn tell(&mut self, done: Option<SharedString>, cx: &mut Context<Self>) {
        self.done = done;
        cx.notify();
    }

    /// Have Git ask the server, or send it something.
    pub fn synchronize(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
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
                    Ok(Answer::GitDone { text, .. }) => this.done = Some(text.into()),
                    Ok(_) => this.problem = Some("ferrus did not say what it did".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
                this.read(window, cx);
            },
        );
        cx.notify();
    }

    /// Nothing asks the server but the last three.
    fn buttons(&self, history: &GitHistory, cx: &mut Context<Self>) -> Div {
        let action = work::action(&self.project, cx);
        let is_idle = !self.asked && action.is_none() && history.remote.is_some();
        let (ahead, behind) = match &history.upstream {
            Some(upstream) => (upstream.ahead, upstream.behind),
            None => (0, 0),
        };
        let counted = |name: &str, count: usize| match count {
            0 => name.to_owned(),
            count => format!("{name} {count}"),
        };
        let is_new = history.upstream.is_none();
        let push = match is_new {
            true => "Push the branch".to_owned(),
            false => counted("Push", ahead),
        };
        let can_push = history.branch.is_some() && history.head.is_some();
        let fetch = ui::small_button("fetch", "Fetch")
            .tooltip("Ask the server what is new. Your files stay as they are.")
            .loading(action == Some(GitAction::Fetch))
            .disabled(!is_idle)
            .on_click(cx.listener(|this, _, window, cx| {
                this.synchronize(Command::Fetch, window, cx);
            }));
        let pull = ui::small_button("pull", counted("Pull", behind))
            .tooltip("Fetch, and bring your files to where the server is. Nothing is merged.")
            .loading(action == Some(GitAction::Pull))
            .disabled(!is_idle || is_new)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AskToPull)));
        let push = ui::small_button("push", push)
            .tooltip("Send the commits of this branch to the server")
            .loading(action == Some(GitAction::Push))
            .disabled(!is_idle || !can_push)
            .on_click(cx.listener(|this, _, window, cx| {
                this.synchronize(Command::Push, window, cx);
            }));
        let branches = ui::small_button("branches", "Branches")
            .tooltip("Go to another branch, or create one")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenBranches)));
        let worktrees = ui::small_button("worktrees", "Worktrees")
            .tooltip("Have another branch in a folder of its own")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenWorktrees)));
        div()
            .flex()
            .flex_none()
            .gap_2()
            .child(branches)
            .child(worktrees)
            .child(fetch)
            .child(pull)
            .child(push)
    }

    /// The way to what is not committed yet.
    fn uncommitted(&self, count: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = cx.colors();
        let files = match count {
            1 => "1 file".to_owned(),
            count => format!("{count} files"),
        };
        div()
            .id("uncommitted")
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(44.))
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel)
            .cursor_pointer()
            .hover(|row| row.bg(colors.hover))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenUncommitted)))
            .child(
                Icon::new(IconName::Pencil)
                    .xsmall()
                    .text_color(colors.amber),
            )
            .child(
                div()
                    .flex_1()
                    .text_color(colors.bright)
                    .child("Changes that are not committed"),
            )
            .child(ui::mono(files, cx).text_color(colors.dim))
            .child(
                Icon::new(IconName::ChevronRight)
                    .xsmall()
                    .text_color(colors.dim),
            )
    }

    /// Go on with the list, once the user comes near its end.
    fn read_older(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(history)) = &self.history else {
            return;
        };
        if !history.more || self.older != Older::Waiting {
            return;
        }

        self.older = Older::Reading;
        let (head, skip) = (history.head.clone(), history.commits.len());
        let command = Command::ReadHistory {
            head: head.clone(),
            skip,
        };
        ask(
            &self.project,
            command,
            window,
            cx,
            move |this, answer, window, cx| {
                let Some(Ok(history)) = &mut this.history else {
                    return;
                };
                // The list may have been read anew meanwhile.
                if history.head != head || history.commits.len() != skip {
                    return;
                }
                match answer {
                    Ok(Answer::History { history: older }) => {
                        this.older = Older::Waiting;
                        history.commits.extend(older.commits);
                        history.more = older.more;
                    }
                    Ok(_) => this.older = Older::Failed,
                    Err(error) => {
                        this.older = Older::Failed;
                        ui::complain(error, window, cx);
                    }
                }
            },
        );
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let Some(Ok(history)) = &self.history else {
            return Vec::new();
        };
        let is_near_the_end = range.end + AHEAD > history.commits.len();
        let commits = history.commits.get(range.clone()).unwrap_or_default();
        let rows = range
            .zip(commits)
            .map(|(index, commit)| {
                let id = commit.id.clone();
                row(index, commit, cx)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenCommit(id.clone()))))
            })
            .collect();
        if is_near_the_end {
            self.read_older(window, cx);
        }
        rows
    }
}

/// The history as it is now. Older commits that were read before stay, when nothing has changed.
fn renewed(before: Option<GitHistory>, mut now: GitHistory) -> GitHistory {
    let same = before.filter(|before| {
        before.head == now.head
            && before.upstream == now.upstream
            && before.commits.len() > now.commits.len()
    });
    if let Some(mut before) = same {
        let older = before.commits.split_off(now.commits.len());
        now.commits.extend(older);
        now.more = before.more;
    }
    now
}

/// The branch, and how far it is from its server.
fn place(history: &GitHistory) -> String {
    let branch = match (&history.branch, &history.head) {
        (Some(branch), Some(_)) => branch,
        (Some(branch), None) => return format!("{branch}, without commits yet."),
        (None, _) => return "A single commit is checked out, and no branch.".into(),
    };
    let Some(upstream) = &history.upstream else {
        if let Some(remote) = &history.remote {
            return format!("{branch}, which is not on {remote} yet.");
        }
        return format!("{branch}. The repository has no server.");
    };
    let commits = |count| match count {
        1 => "1 commit".to_owned(),
        count => format!("{count} commits"),
    };
    let name = &upstream.name;
    match (upstream.ahead, upstream.behind) {
        (0, 0) => format!("{branch}, the same as {name}."),
        (ahead, 0) => format!("{branch}, {} ahead of {name}.", commits(ahead)),
        (0, behind) => format!("{branch}, {} behind {name}.", commits(behind)),
        (ahead, behind) => {
            format!(
                "{branch}, {} ahead of {name} and {behind} behind.",
                commits(ahead)
            )
        }
    }
}

/// How people write the ID of a commit.
fn short(id: &str) -> SharedString {
    id.get(..8).unwrap_or(id).to_owned().into()
}

fn name_badge(name: &GitName, cx: &App) -> Div {
    let colors = cx.colors();
    let color = match name.kind {
        GitNameKind::Branch => colors.accent,
        GitNameKind::Remote => colors.teal,
        GitNameKind::Tag => colors.dim,
    };
    ui::badge(name.name.clone(), color, cx)
        .max_w(px(NAME_WIDTH))
        .truncate()
}

fn row(index: usize, commit: &Commit, cx: &App) -> Stateful<Div> {
    let colors = cx.colors();
    let about = format!("{}, {}", commit.author, ui::long_time(&commit.written_at));
    let names = commit.names.iter().take(NAMES);
    let more = commit.names.len().saturating_sub(NAMES);
    div()
        .id(("commit", index))
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .when(index > 0, |row| row.border_t_1())
        .border_color(colors.border_soft)
        .cursor_pointer()
        .hover(|row| row.bg(colors.hover))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(colors.bright)
                        .child(SharedString::from(commit.subject.clone())),
                )
                .child(ui::hint(about, cx).text_size(px(11.5)).truncate()),
        )
        .children(names.map(|name| name_badge(name, cx)))
        .when(more > 0, |row| {
            row.child(ui::badge(format!("+{more}"), colors.dim, cx))
        })
        .when(commit.unpushed, |row| {
            row.child(ui::badge("not pushed", colors.amber, cx))
        })
        .child(ui::mono(short(&commit.id), cx).text_color(colors.dim))
        .child(
            Icon::new(IconName::ChevronRight)
                .xsmall()
                .text_color(colors.dim),
        )
}

impl Render for Git {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let history = self.history.as_ref();
        let history = history.and_then(|history| history.as_ref().ok());
        let place = history.map(|history| ui::hint(place(history), cx));
        let buttons = history.map(|history| self.buttons(history, cx));
        let uncommitted = history.map(|history| history.uncommitted);
        let uncommitted = uncommitted.filter(|count| *count > 0);
        let uncommitted = uncommitted.map(|count| self.uncommitted(count, cx));
        let problem = self.problem.as_ref().map(|problem| {
            let close = cx.listener(|this, _, _, cx| {
                this.problem = None;
                cx.notify();
            });
            work::problem(problem, close, cx)
        });
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::heading("Git", cx).text_size(px(17.)))
                    .children(place),
            )
            .children(buttons)
            .child(
                Button::new("read-history")
                    .icon(Icon::new(IconName::RefreshCw))
                    .ghost()
                    .small()
                    .tooltip("Read the history again")
                    .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
            );
        let column = div()
            .size_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .child(head)
            .children(work::progress(&self.project, cx))
            .children(self.done.clone().map(|done| work::done(done, cx)))
            .children(problem)
            .children(uncommitted);
        let column = match &self.history {
            None => column.child(ui::hint("Reading the history...", cx)),
            Some(Err(error)) => {
                column.child(ui::callout(colors.danger, cx).child(SharedString::from(error)))
            }
            Some(Ok(history)) if history.commits.is_empty() => {
                column.child(ui::hint("The commits of the project appear here.", cx))
            }
            Some(Ok(history)) => {
                let count = history.commits.len();
                let list = uniform_list("commits", count, cx.processor(Self::rows));
                let list = list.track_scroll(&self.scroll);
                // As high as its commits, as long as there is room for them.
                let height = px(count as f32 * ROW_HEIGHT + 2.);
                column.child(
                    div().flex_1().min_h_0().child(
                        div()
                            .h(height)
                            .max_h_full()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.panel)
                            .overflow_hidden()
                            .child(list.size_full()),
                    ),
                )
            }
        };
        div()
            .size_full()
            .flex()
            .justify_center()
            .p_6()
            .child(column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::Upstream;

    fn history(count: usize, head: &str, more: bool) -> GitHistory {
        let commit = |index: usize| Commit {
            id: index.to_string(),
            parents: Vec::new(),
            author: String::new(),
            email: String::new(),
            written_at: String::new(),
            subject: String::new(),
            names: Vec::new(),
            unpushed: false,
        };
        GitHistory {
            head: Some(head.into()),
            branch: Some("main".into()),
            commits: (0..count).map(commit).collect(),
            more,
            ..GitHistory::default()
        }
    }

    #[test]
    fn older_commits_stay_until_the_history_changes() {
        let read = |before, now| {
            let history = renewed(before, now);
            (history.commits.len(), history.more)
        };
        let now = || history(3, "a", true);
        assert_eq!(read(None, now()), (3, true));
        assert_eq!(read(Some(history(5, "a", false)), now()), (5, false));
        assert_eq!(read(Some(history(5, "b", false)), now()), (3, true));
        let mut pushed = now();
        pushed.upstream = Some(Upstream {
            name: "origin/main".into(),
            ahead: 0,
            behind: 0,
        });
        assert_eq!(read(Some(history(5, "a", false)), pushed), (3, true));
    }

    #[test]
    fn the_branch_is_described_with_its_server() {
        let mut history = history(1, "a", false);
        assert_eq!(place(&history), "main. The repository has no server.");
        history.remote = Some("origin".into());
        assert_eq!(place(&history), "main, which is not on origin yet.");
        let said = [
            ((0, 0), "main, the same as origin/main."),
            ((1, 0), "main, 1 commit ahead of origin/main."),
            ((0, 2), "main, 2 commits behind origin/main."),
            ((2, 1), "main, 2 commits ahead of origin/main and 1 behind."),
        ];
        for ((ahead, behind), text) in said {
            history.upstream = Some(Upstream {
                name: "origin/main".into(),
                ahead,
                behind,
            });
            assert_eq!(place(&history), text);
        }
        history.head = None;
        assert_eq!(place(&history), "main, without commits yet.");
        history.branch = None;
        assert_eq!(
            place(&history),
            "A single commit is checked out, and no branch."
        );
    }
}
