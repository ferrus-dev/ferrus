//! How Nano works on the tasks of a project.

use super::{choices, field};
use crate::project::Project;
use ferrus::bridge::Command;
use gpui::{Context, Entity, Subscription, Window, prelude::*};

const COUNTS: [usize; 5] = [1, 2, 3, 4, 6];
const ABOUT: &str = "Each task has its own copy of the project. With more than one at a time, tasks that change the same places take longer: the later one goes back to Nano, which merges them. The model server must be able to answer several requests at once, or the tasks only wait for each other. A change counts from the next task on.";

pub struct TaskSettings {
    project: Entity<Project>,
    _changes: Subscription,
}

impl TaskSettings {
    pub fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&project, |_, _, cx| cx.notify()),
            project,
        }
    }
}

impl Render for TaskSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.project.read(cx).state.as_ref();
        let now = state.map_or(1, |state| state.parallel_tasks.max(1));
        let mut counts = COUNTS.to_vec();
        // `ferrus.toml` may have another number.
        if !counts.contains(&now) {
            counts.push(now);
            counts.sort_unstable();
        }

        let options = counts
            .into_iter()
            .map(|count| (count, count.to_string().into()));
        let buttons = choices("parallel-tasks", options, &now, cx, |this, count, _, cx| {
            this.project.update(cx, |project, cx| {
                project.order(Command::SetParallelTasks { count }, cx);
            });
        });
        field("Tasks at the same time", buttons, Some(ABOUT), cx)
    }
}
