//! Adding a folder to the projects: what it lacks is found out here, and set up when the user agrees.

use super::Desktop;
use crate::locate::{Ferrus, is_set_up};
use gpui::{AppContext, Context, PathPromptOptions, PromptLevel, Window};
use std::path::PathBuf;

/// A folder to add to the projects.
#[derive(Clone)]
pub struct Addition {
    pub directory: PathBuf,
    /// Run `git init` there first.
    pub create_repository: bool,
}

/// What to ask before a folder is added: a title, what happens, and the answers. The first answer is
/// yes. In a folder without a Git repository the second one goes on without it.
fn setup_question(
    set_up: bool,
    repository: bool,
) -> Option<(&'static str, String, &'static [&'static str])> {
    const FILES: &str =
        "This adds ferrus.toml, .agents/skills, docs/specs, and .ferrus, which git ignores.";
    const GIT: &str = "The folder is not in a Git repository, and tasks need one: Nano works on each in a worktree of its own.";
    Some(match (set_up, repository) {
        (true, true) => return None,
        (false, true) => (
            "Set up Ferrus in this folder?",
            FILES.into(),
            &["Set up", "Cancel"],
        ),
        (false, false) => (
            "Set up Ferrus and Git in this folder?",
            format!("{GIT} \"Set up both\" runs git init first.\n\n{FILES}"),
            &["Set up both", "Without Git", "Cancel"],
        ),
        (true, false) => (
            "Create a Git repository in this folder?",
            GIT.into(),
            &["Run git init", "Not now", "Cancel"],
        ),
    })
}

impl Desktop {
    pub(super) fn choose_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(directory) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.add(directory, window, cx));
            }
        })
        .detach();
    }

    /// Add a project, after the question its folder raises.
    pub fn add(&mut self, directory: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.ferrus.clone();
        let folder = directory.clone();
        let look = cx.background_spawn(async move {
            // Without `ferrus` there is nothing to ask: adding the project says so.
            let ferrus = known.map_or_else(Ferrus::locate, Ok);
            let repository = ferrus.map_or(true, |ferrus| ferrus.has_repository(&folder));
            (is_set_up(&folder), repository)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (set_up, repository) = look.await;
            let mut create_repository = false;
            if let Some((title, detail, answers)) = setup_question(set_up, repository) {
                let detail = format!("{}\n\n{detail}", directory.display());
                let answer = this.update_in(cx, |_, window, cx| {
                    window.prompt(PromptLevel::Info, title, Some(&detail), answers, cx)
                });
                let Ok(answer) = answer else {
                    return;
                };
                match answer.await {
                    Ok(0) => create_repository = !repository,
                    Ok(1) if !repository => {}
                    _ => return,
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let add = Addition {
                    directory,
                    create_repository,
                };
                this.reload(Some(add), window, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_only_asked_about_what_it_lacks() {
        assert!(setup_question(true, true).is_none());
        for (set_up, repository) in [(false, true), (false, false), (true, false)] {
            let (_, detail, answers) = setup_question(set_up, repository).unwrap();
            assert_eq!(detail.contains("ferrus.toml"), !set_up);
            assert_eq!(detail.contains("Git repository"), !repository);
            assert_eq!(answers.len(), if repository { 2 } else { 3 });
            assert_eq!(answers.last(), Some(&"Cancel"));
        }
    }
}
