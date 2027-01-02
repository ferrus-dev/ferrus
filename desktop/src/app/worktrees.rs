//! The worktrees of a repository as projects: opening one, and removing one with the project in it.

use super::Desktop;
use crate::{git::worktrees::WorktreeEvent, ui, workspace::Workspace};
use ferrus::bridge::Worktree;
use gpui::{Context, Entity, PromptLevel, Window};
use std::path::{Path, PathBuf};

impl Desktop {
    pub(super) fn on_worktree(
        &mut self,
        workspace: &Entity<Workspace>,
        event: &WorktreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            WorktreeEvent::Open(folder) => self.open_worktree(folder.clone(), window, cx),
            WorktreeEvent::AskToRemove(worktree) => {
                self.remove_worktree(workspace.clone(), worktree.clone(), window, cx);
            }
            // It may have been a project.
            WorktreeEvent::Removed => self.reload(None, window, cx),
        }
    }

    fn open_worktree(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !folder.is_dir() {
            let text = format!(
                "There is no folder {}: this branch does not have the folder of the project.",
                folder.display()
            );
            return ui::complain(text, window, cx);
        }
        match self.find(&folder) {
            Some(project) => self.open(project, window, cx),
            None => self.add(folder, window, cx),
        }
    }

    /// The projects that are open in a folder. The list on the page can be older than they are.
    fn opened_in(&self, folder: &str, cx: &Context<Self>) -> Vec<String> {
        let opened = self.opened.iter().filter(|(_, workspace)| {
            let project = workspace.read(cx).project.read(cx);
            is_inside(&project.info.workspace, folder)
        });
        opened.map(|(id, _)| id.clone()).collect()
    }

    /// Delete a worktree from the page of `from`, after the project in it has ended.
    fn remove_worktree(
        &mut self,
        from: Entity<Workspace>,
        worktree: Worktree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = worktree.path.clone();
        if let Some(reason) = self.unfinished(&self.opened_in(&path, cx), cx) {
            return ui::complain(reason, window, cx);
        }

        let mut projects = self.projects.iter();
        let is_project = projects.any(|project| is_inside(&project.workspace, &path));
        let (title, detail, yes) = question(&worktree, is_project);
        let answer = window.prompt(
            PromptLevel::Warning,
            title,
            Some(&detail),
            &[yes, "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            // Nano may have begun something while the question was open.
            let closed = this.update_in(cx, |this, window, cx| {
                let opened = this.opened_in(&path, cx);
                if let Some(reason) = this.unfinished(&opened, cx) {
                    ui::complain(reason, window, cx);
                    return None;
                }
                Some(this.close(&opened, window, cx))
            });
            let Ok(Some(closed)) = closed else {
                return;
            };
            if !closed.await {
                return;
            }
            let _ = from.update_in(cx, |workspace, window, cx| {
                workspace.remove_worktree(path, window, cx);
            });
        })
        .detach();
    }
}

/// Whether a project is in a folder. It can have the whole folder or a part of it.
fn is_inside(project: &str, folder: &str) -> bool {
    let real = |path: &str| {
        let path = Path::new(path);
        path.canonicalize().unwrap_or_else(|_| path.to_owned())
    };
    real(project).starts_with(real(folder))
}

/// A title, what happens, and the answer that agrees.
fn question(worktree: &Worktree, is_project: bool) -> (&'static str, String, &'static str) {
    let path = &worktree.path;
    if worktree.gone {
        let detail = format!(
            "{path}\n\nIf the folder was moved, or is on a disk that is not connected, Git no longer works in it."
        );
        return ("Forget this worktree?", detail, "Forget");
    }
    let project = match is_project {
        true => " Its chats and tasks in Ferrus go with it.",
        false => "",
    };
    let branch = match &worktree.branch {
        Some(branch) => format!(" The branch {branch} stays."),
        None => String::new(),
    };
    let detail = format!(
        "{path}\n\nThe folder is deleted, also the files in it that Git ignores, such as .env.{project}{branch}"
    );
    ("Remove this worktree?", detail, "Remove")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ferrus::bridge::WorktreeKind;

    #[test]
    fn a_project_is_found_in_its_worktree_by_any_path() {
        let folder = tempfile::tempdir().unwrap();
        let side = folder.path().join("side");
        std::fs::create_dir_all(side.join("crates/app")).unwrap();
        std::fs::create_dir(folder.path().join("side-2")).unwrap();
        // The system itself has a link on the way there on macOS.
        let real = side.canonicalize().unwrap();
        let (side, real) = (side.to_str().unwrap(), real.to_str().unwrap());
        assert!(is_inside(side, real) && is_inside(real, side));
        assert!(is_inside(&format!("{side}/crates/app"), real));
        assert!(!is_inside(&format!("{side}-2"), real));
        assert!(is_inside("/gone/side", "/gone/side"));
    }

    #[test]
    fn the_question_says_what_is_lost_and_what_stays() {
        let mut worktree = Worktree {
            path: "/work/side".into(),
            branch: Some("side".into()),
            kind: WorktreeKind::Linked,
            is_here: false,
            project: None,
            locked: None,
            gone: false,
        };
        let (_, detail, yes) = question(&worktree, false);
        assert!(detail.contains("/work/side") && detail.contains(".env"));
        assert!(detail.ends_with("The branch side stays.") && !detail.contains("chats"));
        assert_eq!(yes, "Remove");
        assert!(question(&worktree, true).1.contains("chats and tasks"));
        worktree.gone = true;
        let (_, detail, yes) = question(&worktree, true);
        assert!(!detail.contains("is deleted") && yes == "Forget");
    }
}
