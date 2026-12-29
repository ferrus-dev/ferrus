//! The pages of the repository, and what has to be asked before Git changes files.

use super::{Page, Workspace};
use crate::{
    git::{
        AskToPull, Git, OpenBranches, OpenCommit, OpenUncommitted, OpenWorktrees,
        branches::{AskToSwitch, BranchesView, Switched},
        commit::CommitView,
        uncommitted::{AskToCommit, Committed, UncommittedView},
        worktrees::{WorktreeEvent, WorktreesView},
    },
    ui,
};
use ferrus::bridge::{Command, ProjectState};
use gpui::{
    App, Context, Entity, EventEmitter, PromptLevel, SharedString, Subscription, Window, prelude::*,
};

/// What the application has to do about a worktree, since it can be a project of its own.
impl EventEmitter<WorktreeEvent> for Workspace {}

impl Workspace {
    pub(super) fn git_events(
        git: &Entity<Git>,
        uncommitted: &Entity<UncommittedView>,
        branches: &Entity<BranchesView>,
        worktrees: &Entity<WorktreesView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 11] {
        [
            cx.subscribe_in(git, window, |this, _, OpenCommit(id), window, cx| {
                this.open_commit(id.clone(), window, cx);
            }),
            cx.subscribe_in(git, window, |this, _, OpenUncommitted, window, cx| {
                this.open_uncommitted(window, cx);
            }),
            cx.subscribe_in(git, window, |this, _, OpenBranches, window, cx| {
                this.open_branches(window, cx);
            }),
            cx.subscribe_in(git, window, |this, _, OpenWorktrees, window, cx| {
                this.open_worktrees(window, cx);
            }),
            cx.subscribe(worktrees, |_, _, event: &WorktreeEvent, cx| {
                cx.emit(event.clone());
            }),
            cx.subscribe_in(git, window, |this, _, AskToPull, window, cx| {
                this.pull(window, cx);
            }),
            cx.subscribe_in(uncommitted, window, |this, _, AskToCommit, window, cx| {
                this.commit_files(window, cx);
            }),
            cx.subscribe_in(
                uncommitted,
                window,
                |this, _, Committed(done), window, cx| {
                    this.return_to_git(Page::Uncommitted, done, window, cx);
                },
            ),
            cx.subscribe_in(
                branches,
                window,
                |this, _, AskToSwitch(command), window, cx| {
                    this.switch_branch(command.clone(), window, cx);
                },
            ),
            cx.subscribe_in(branches, window, |this, _, Switched(done), window, cx| {
                this.return_to_git(Page::Branches, done, window, cx);
            }),
            // The user may come back from a terminal or from another editor.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.look_at_git(window, cx);
                }
            }),
        ]
    }

    pub fn open_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |git, cx| {
            git.tell(None, cx);
            git.read(window, cx);
        });
        self.show(Page::Git, cx);
    }

    pub(super) fn open_uncommitted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.uncommitted
            .update(cx, |view, cx| view.read(window, cx));
        self.show(Page::Uncommitted, cx);
    }

    pub(super) fn open_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.branches.update(cx, |view, cx| view.read(window, cx));
        self.show(Page::Branches, cx);
    }

    pub(super) fn open_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.worktrees.update(cx, |view, cx| view.open(window, cx));
        self.show(Page::Worktrees, cx);
    }

    pub fn remove_worktree(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.worktrees
            .update(cx, |view, cx| view.remove(path, window, cx));
    }

    /// Read again what is on the screen of the repository.
    fn look_at_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            Page::Git => self.git.update(cx, |git, cx| git.read(window, cx)),
            Page::Uncommitted => self
                .uncommitted
                .update(cx, |view, cx| view.read(window, cx)),
            Page::Branches => self.branches.update(cx, |view, cx| view.read(window, cx)),
            Page::Worktrees => self.worktrees.update(cx, |view, cx| view.read(window, cx)),
            _ => {}
        }
    }

    /// Go back to the history, and say there what Git has done.
    fn return_to_git(
        &mut self,
        from: Page,
        done: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page == from {
            self.open_git(window, cx);
        }
        self.git
            .update(cx, |git, cx| git.tell(Some(done.clone()), cx));
    }

    /// Another branch has other files, unless it begins at the present commit.
    fn switch_branch(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let branches = self.branches.clone();
        if matches!(command, Command::CreateBranch { from: None, .. }) {
            return branches.update(cx, |view, cx| view.switch(command, window, cx));
        }
        if let Some(path) = self.unsaved_files(cx).first() {
            let text = format!(
                "Save {path} first, or undo what you wrote there: the other branch may have another version of it."
            );
            return ui::complain(text, window, cx);
        }
        let state = self.project.read(cx).state.as_ref();
        let Some(tasks) = state.and_then(unfinished) else {
            return branches.update(cx, |view, cx| view.switch(command, window, cx));
        };

        let detail = format!(
            "Nano has begun {tasks}, and goes on with the files of this branch. What it changes comes to the branch that is checked out when it is done."
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            "Switch while Nano is at work?",
            Some(&detail),
            &["Switch", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |_, cx| {
            if answer.await == Ok(0) {
                let _ = branches.update_in(cx, |view, window, cx| {
                    view.switch(command, window, cx);
                });
            }
        })
        .detach();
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

    pub(super) fn open_commit(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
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
}

/// The tasks that Nano has begun and not finished, in words.
fn unfinished(state: &ProjectState) -> Option<String> {
    let tasks = state.tasks.iter();
    let begun = tasks.filter(|task| {
        let rest = ["pending", "complete", "failed", "reset", "unknown"];
        !rest.contains(&&*task.status)
    });
    let names: Vec<_> = begun.map(|task| &*task.id).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::Task;

    #[test]
    fn only_tasks_that_have_begun_are_asked_about() {
        let mut state = ProjectState::default();
        let task = |(id, status): (&str, &str)| Task {
            id: id.into(),
            title: String::new(),
            status: status.into(),
            spec_path: None,
            milestone_id: None,
            check_retries: 0,
            review_cycles: 0,
            failure: None,
        };
        state.tasks = [("t-1", "complete"), ("t-2", "pending")].map(task).into();
        assert_eq!(unfinished(&state), None);
        let begun = [("t-3", "executing"), ("t-4", "awaiting_human")];
        state.tasks.extend(begun.map(task));
        assert_eq!(unfinished(&state).as_deref(), Some("t-3, t-4"));
    }
}
