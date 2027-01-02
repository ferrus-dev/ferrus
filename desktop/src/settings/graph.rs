//! What the repository graph has, which helps Nano to find code.

use super::explained;
use crate::{project::Project, theme::Colors, ui};
use ferrus::bridge::{Command, Graph, GraphSwitch};
use gpui::{Context, Entity, Subscription, Window, div, prelude::*};
use gpui_component::{Disableable, Sizable, switch::Switch};

const ABOUT: &str = "An index of the files of the project, and for Rust also of what is in the code and how it belongs together. Nano asks it where something is, instead of reading many files. It stays on this computer.";
const PARTS: [(GraphSwitch, &str, &str); 3] = [
    (
        GraphSwitch::Untracked,
        "New files",
        "Files that Git does not track yet. Those that it ignores are never in the graph.",
    ),
    (
        GraphSwitch::Generated,
        "Folders of builds",
        "What is in target, dist, build, out, coverage, .next, and generated, if Git does not ignore it.",
    ),
    (
        GraphSwitch::Vendor,
        "Code of others",
        "What is in vendor, node_modules, and third_party, if Git does not ignore it.",
    ),
];

pub struct GraphSettings {
    project: Entity<Project>,
    _changes: Subscription,
}

impl GraphSettings {
    pub fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&project, |_, _, cx| cx.notify()),
            project,
        }
    }

    fn switch(
        &self,
        switch: GraphSwitch,
        label: &'static str,
        graph: &Graph,
        cx: &mut Context<Self>,
    ) -> Switch {
        Switch::new(label)
            .small()
            .checked(graph.get(switch))
            .accessibility_label(label)
            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                let command = Command::SetGraph { switch, on: *on };
                this.project
                    .update(cx, |project, cx| project.order(command, cx));
            }))
    }
}

impl Render for GraphSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.project.read(cx).state.as_ref();
        let graph = state.map(|state| state.graph.clone()).unwrap_or_default();
        let label = "Repository graph";
        let enabled = self.switch(GraphSwitch::Enabled, label, &graph, cx);
        let parts = PARTS.map(|(switch, label, about)| {
            let control = self
                .switch(switch, label, &graph, cx)
                .disabled(!graph.enabled);
            explained(label, about, control, None, cx)
        });
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(explained(label, ABOUT, enabled, None, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .pt_6()
                    .border_t_1()
                    .border_color(cx.colors().border)
                    .child(ui::heading("What is in it", cx))
                    .children(parts),
            )
    }
}
