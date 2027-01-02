//! Ending projects that are open, and deleting one with all that Ferrus keeps about it.

use super::Desktop;
use crate::{project, ui};
use ferrus::bridge::{Level, Project};
use futures::future::{Either, select};
use gpui::{AppContext, Context, Entity, PromptLevel, Task, Window};
use std::time::Duration;

/// How long a bridge may take to end.
const END: Duration = Duration::from_secs(20);

impl Desktop {
    /// Why one of these projects cannot be closed now.
    pub(super) fn unfinished(&self, ids: &[String], cx: &Context<Self>) -> Option<String> {
        ids.iter().find_map(|id| {
            let workspace = self.opened.get(id)?.read(cx);
            let project = workspace.project.read(cx);
            let name = &project.info.name;
            if project.is_working() {
                return Some(format!("Nano is working in {name}. Stop it there first."));
            }
            workspace.has_unsaved_text(cx).then(|| {
                format!("Text you wrote in {name} is not saved. Save it there first, or undo it.")
            })
        })
    }

    /// Take projects from the window, and wait until their bridges are gone: one writes to its folders until then.
    /// The result is whether all have ended. Otherwise the user is told.
    pub(super) fn close(
        &mut self,
        ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let projects: Vec<_> = ids.iter().filter_map(|id| self.take(id, cx)).collect();
        cx.spawn_in(window, async move |this, cx| {
            for project in projects {
                let Some(closed) = project.update(cx, |project, _| project.close()) else {
                    continue;
                };
                let late = cx.background_executor().timer(END);
                if let Either::Right(_) = select(closed, late).await {
                    let _ = this.update_in(cx, |_, window, cx| {
                        let text =
                            "The project in the folder does not end. Quit Ferrus, and try again.";
                        ui::complain(text, window, cx);
                    });
                    return false;
                }
            }
            true
        })
    }

    /// Nothing leads to the project any more. Its bridge goes on until the result is closed.
    fn take(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Entity<project::Project>> {
        let workspace = self.opened.remove(id)?;
        self.history.forget_project(id);
        if self.current.as_deref() == Some(id) {
            self.current = None;
        }
        cx.notify();
        Some(workspace.read(cx).project.clone())
    }

    /// Delete what Ferrus keeps about a project, once the user is sure.
    pub(super) fn delete_project(
        &mut self,
        project: Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = [project.id.clone()];
        if let Some(reason) = self.unfinished(&ids, cx) {
            return ui::complain(reason, window, cx);
        }

        let (title, detail) = question(&project);
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &["Delete", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            // Nano may have begun something while the question was open.
            let closed = this.update_in(cx, |this, window, cx| {
                if let Some(reason) = this.unfinished(&ids, cx) {
                    ui::complain(reason, window, cx);
                    return None;
                }
                let ferrus = this.ferrus.clone()?;
                // It is not opened again meanwhile.
                this.deleting.insert(project.id.clone());
                Some((this.close(&ids, window, cx), ferrus))
            });
            let Ok(Some((closed, ferrus))) = closed else {
                return;
            };
            let id = project.id.clone();
            let deleted = match closed.await {
                true => {
                    let delete = cx.background_spawn(async move { ferrus.delete_project(&id) });
                    Some(delete.await)
                }
                false => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.deleting.remove(&project.id);
                match deleted {
                    Some(Ok(())) => {
                        this.projects.retain(|known| known.id != project.id);
                        let text = format!("Deleted {}", project.name);
                        ui::notify(Level::Success, text, window, cx);
                    }
                    Some(Err(error)) => {
                        let text = format!("{} was not deleted. {error:#}", project.name);
                        ui::complain(text, window, cx);
                    }
                    None => {}
                }
                this.reload(None, window, cx);
            });
        })
        .detach();
    }
}

/// A title, and what is lost and what stays.
fn question(project: &Project) -> (String, String) {
    let Project {
        name, workspace, ..
    } = project;
    let title = format!("Are you sure you want to delete {name}?");
    let detail = format!(
        "{workspace}\n\nFerrus deletes what it keeps about this project: its chats, tasks, reviews, comments, and settings, with the keys of its model providers. Work of tasks that is not in the project yet is lost as well. This cannot be undone.\n\nThe folder stays, with your files, the specifications, and ferrus.toml."
    );
    (title, detail)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{app::prepare, locate::Ferrus};
    use gpui::{TestAppContext, VisualTestContext};
    use gpui_component::Root;

    fn shop() -> Project {
        Project {
            id: "P-shop".into(),
            name: "shop".into(),
            workspace: "/work/shop".into(),
            last_opened_at: None,
            available: true,
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<Desktop>, &mut VisualTestContext) {
        cx.update(prepare);
        // On Linux the window draws its questions itself. A test can only answer those of the system.
        cx.update(|cx| cx.reset_prompt_builder());
        let mut desktop = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = desktop.insert(cx.new(|cx| Desktop::new(window, cx)));
            Root::new(view.clone(), window, cx)
        });
        let desktop = desktop.unwrap();
        desktop.update_in(cx, |desktop, window, cx| {
            desktop.ferrus = Some(Ferrus::at("/no/ferrus".into()));
            desktop.projects = vec![shop()];
            desktop.open(shop(), window, cx);
        });
        (desktop, cx)
    }

    #[test]
    fn the_question_names_the_project_and_what_stays() {
        let (title, detail) = question(&shop());
        assert_eq!(title, "Are you sure you want to delete shop?");
        assert!(detail.starts_with("/work/shop\n") && detail.contains("cannot be undone"));
        assert!(detail.contains("The folder stays"));
    }

    #[gpui::test]
    fn a_project_is_deleted_only_when_the_user_is_sure(cx: &mut TestAppContext) {
        let (desktop, cx) = open(cx);
        let delete = |cx: &mut VisualTestContext, answer| {
            desktop.update_in(cx, |desktop, window, cx| {
                desktop.delete_project(shop(), window, cx);
            });
            cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            desktop.read_with(cx, |desktop, _| {
                (desktop.opened.len(), desktop.current.is_some())
            })
        };
        assert_eq!(delete(cx, "Cancel"), (1, true));
        assert_eq!(delete(cx, "Delete"), (0, false));
        // This `ferrus` cannot delete anything, so the project is still there, and can be opened again.
        desktop.read_with(cx, |desktop, _| {
            assert_eq!(desktop.projects.len(), 1);
            assert!(desktop.deleting.is_empty() && !desktop.history.can_go_back());
        });
    }

    #[gpui::test]
    fn a_project_with_text_that_is_not_saved_stays(cx: &mut TestAppContext) {
        let (desktop, cx) = open(cx);
        desktop.update_in(cx, |desktop, window, cx| {
            let workspace = desktop.workspace().unwrap().clone();
            workspace.update(cx, |workspace, cx| {
                workspace.write_unsaved("# Shop", window, cx);
            });
            desktop.delete_project(shop(), window, cx);
        });
        assert!(!cx.has_pending_prompt());
        desktop.read_with(cx, |desktop, _| assert_eq!(desktop.opened.len(), 1));
    }
}
