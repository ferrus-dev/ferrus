//! How Nano works on the tasks of a project, and where its specifications are.

use super::limit::LimitField;
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Command, Level, Limit};
use gpui::{Context, Entity, SharedString, Subscription, Window, div, prelude::*};
use gpui_component::{
    Disableable, Sizable,
    input::{Input, InputEvent, InputState},
};

type Number = (Limit, &'static str, &'static str);

const PARALLEL: Number = (
    Limit::ParallelTasks,
    "Tasks at the same time",
    "Each task has its own copy of the project. With more than one at a time, tasks that change the same places take longer: the later one goes back to Nano, which merges them. The model server must be able to answer several requests at once, or the tasks only wait for each other.",
);
const ENDS: [Number; 3] = [
    (
        Limit::CheckRetries,
        "Failed checks in a row",
        "Nano runs the checks, corrects what they find, and runs them again. With this many failures in a row the task fails.",
    ),
    (
        Limit::ReviewCycles,
        "Returns to Nano",
        "Work that does not fit your files, or does not pass the checks there, goes back to Nano. When it comes back this many times the task fails.",
    ),
    (
        Limit::ExecutorDispatches,
        "Starts of Nano",
        "How many times Nano starts on a task without getting to the end of it. Work that came back counts anew. 0 is no limit.",
    ),
];
const REST: [Number; 2] = [
    (
        Limit::FeedbackLines,
        "Lines of a failed check",
        "How much Nano reads of what each failed command printed, from its end, and 4 KB at most. More lines cost more tokens. The log has all of them.",
    ),
    (
        Limit::LeaseSeconds,
        "Seconds to wait after a crash",
        "When Nano ends without a word, as in a power cut, another one goes on with its task after this time.",
    ),
];

pub struct TaskSettings {
    project: Entity<Project>,
    parallel: Entity<LimitField>,
    ends: [Entity<LimitField>; 3],
    rest: [Entity<LimitField>; 2],
    folder: Entity<InputState>,
    /// What is in `ferrus.toml`. Until the text differs it follows the file.
    saved: Option<SharedString>,
    saving: bool,
    _events: [Subscription; 2],
}

impl TaskSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut number =
            |number: Number| cx.new(|cx| LimitField::new(project.clone(), number, window, cx));
        let (parallel, ends, rest) = (number(PARALLEL), ENDS.map(&mut number), REST.map(number));
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder("docs/specs"));
        let mut settings = Self {
            _events: [
                cx.observe_in(&project, window, |this, _, window, cx| {
                    this.follow(window, cx);
                }),
                cx.subscribe_in(&folder, window, |this, _, event, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Focus | InputEvent::Blur => {}
                }),
            ],
            project,
            parallel,
            ends,
            rest,
            folder,
            saved: None,
            saving: false,
        };
        settings.follow(window, cx);
        settings
    }

    /// Show the folder that the project has now, unless the user has changed the text.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.project.read(cx).state.as_ref();
        let Some(now) = state.map(|state| SharedString::from(&state.spec_directory)) else {
            return;
        };
        if self.saved.as_ref() == Some(&now) {
            return;
        }

        if !self.is_changed(cx) {
            let text = now.clone();
            self.folder
                .update(cx, |folder, cx| folder.set_value(text, window, cx));
        }
        self.saved = Some(now);
        cx.notify();
    }

    fn is_changed(&self, cx: &gpui::App) -> bool {
        let text = self.folder.read(cx).value();
        self.saved
            .as_ref()
            .is_some_and(|saved| text.trim() != saved.trim())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.is_changed(cx) {
            return;
        }

        self.saving = true;
        let path = self.folder.read(cx).value().to_string();
        let project = self.project.clone();
        ask(
            &project,
            Command::SetSpecDirectory { path },
            window,
            cx,
            |this: &mut Self, answer, window, cx| {
                this.saving = false;
                match answer {
                    Ok(_) => {
                        // The bridge may write the folder in another way. The state has it.
                        this.saved = Some(this.folder.read(cx).value());
                        let text = "Saved. New specifications go there.";
                        ui::notify(Level::Success, text, window, cx);
                    }
                    // The text stays, so that it can be corrected.
                    Err(error) => ui::complain(error, window, cx),
                }
            },
        );
        cx.notify();
    }
}

impl Render for TaskSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.colors().border;
        let part = || {
            div()
                .flex()
                .flex_col()
                .gap_4()
                .pt_6()
                .border_t_1()
                .border_color(border)
        };
        let can_save = self.is_changed(cx) && !self.saving;
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(self.parallel.clone())
            .child(
                part()
                    .child(ui::heading("When a task fails", cx))
                    .children(self.ends.clone()),
            )
            .child(
                part()
                    .child(ui::heading("How Nano works", cx))
                    .children(self.rest.clone())
                    .child(ui::hint(
                        "These numbers are in ferrus.toml and are saved by themselves. A change counts for what starts after it.",
                        cx,
                    )),
            )
            .child(
                part().child(ui::heading("Specifications", cx)).child(super::field(
                    "Folder",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.folder).small().disabled(self.saving)),
                        )
                        .child(
                            ui::main_button("save-spec-folder", "Save")
                                .loading(self.saving)
                                .disabled(!can_save)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save(window, cx);
                                })),
                        ),
                    Some("In the project, such as docs/specs. The files that are in the present folder do not move, and those that stay there are no longer listed."),
                    cx,
                )),
            )
    }
}
