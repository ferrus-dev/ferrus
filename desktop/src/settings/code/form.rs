//! The form for a language server that Ferrus does not know.

use super::{super::field, CodeSettings};
use crate::{project::ask, theme::Colors, ui};
use ferrus::bridge::{AddedServer, Command, LanguageServer};
use gpui::{AnyElement, App, Context, Entity, SharedString, Window, prelude::*};
use gpui_component::{
    Disableable,
    input::{Input, InputState},
};

const COMMAND: &str = "The program and its arguments. It is on your PATH, or you give its full path. Most servers need an argument to speak over their standard input and output, often --stdio.";
const FILES: &str = "The endings of the files it is for, or whole names such as Dockerfile.";
const NAME: &str = "As it is shown here. Leave it empty for the name of the program.";
const RUNS: &str = "The server runs in the folder of this project with your rights, once you open one of its files. For these files it comes before a server that Ferrus knows. It is kept on this computer for this project, not in the repository.";

pub(super) struct Form {
    /// The server that is changed.
    pub(super) replaces: Option<String>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    files: Entity<InputState>,
    is_busy: bool,
    problem: Option<SharedString>,
}

impl Form {
    pub(super) fn new(
        server: Option<&LanguageServer>,
        window: &mut Window,
        cx: &mut Context<CodeSettings>,
    ) -> Self {
        let mut input = |value: String, hint: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(value)
            })
        };
        let command = server.and_then(|server| server.command.clone());
        let files = server.map(|server| listed(&server.files));
        let replaces = server.map(|server| server.name.clone());
        Self {
            name: input(replaces.clone().unwrap_or_default(), "clangd"),
            command: input(command.unwrap_or_default(), "clangd --background-index"),
            files: input(files.unwrap_or_default(), ".c .h"),
            replaces,
            is_busy: false,
            problem: None,
        }
    }

    fn server(&self, cx: &App) -> AddedServer {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        AddedServer {
            name: text(&self.name),
            command: text(&self.command),
            files: vec![text(&self.files)],
        }
    }

    pub(super) fn draw(&self, cx: &mut Context<CodeSettings>) -> AnyElement {
        let colors = cx.colors();
        let (title, save) = match &self.replaces {
            Some(name) => (format!("Edit {name}"), "Save"),
            None => ("Add a language server".into(), "Add"),
        };
        let problem = self.problem.clone();
        let problem = problem.map(|problem| ui::callout(colors.danger, cx).child(problem));
        ui::card(cx)
            .gap_4()
            .child(ui::heading(title, cx))
            .child(field(
                "Command",
                Input::new(&self.command),
                Some(COMMAND),
                cx,
            ))
            .child(field("Files", Input::new(&self.files), Some(FILES), cx))
            .child(field("Name", Input::new(&self.name), Some(NAME), cx))
            .child(ui::hint(RUNS, cx))
            .children(problem)
            .child(
                gpui::div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(ui::small_button("cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.form = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        ui::main_button("save", save)
                            .loading(self.is_busy)
                            .disabled(self.is_busy)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// The files of a server, for people.
pub(super) fn listed(files: &[String]) -> String {
    let files = files.iter().map(|file| {
        let is_name = file.starts_with(|first: char| first.is_uppercase());
        if is_name {
            file.clone()
        } else {
            format!(".{file}")
        }
    });
    files.collect::<Vec<_>>().join(" ")
}

impl CodeSettings {
    pub(super) fn edit(
        &mut self,
        server: Option<&LanguageServer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form = Some(Form::new(server, window, cx));
        self.removing = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let save = Command::SaveLanguageServer {
            server: form.server(cx),
            replaces: form.replaces.clone(),
        };
        form.is_busy = true;
        form.problem = None;
        ask(
            &self.project,
            save,
            window,
            cx,
            |this: &mut Self, answer, window, cx| match (answer, &mut this.form) {
                (Ok(_), _) => {
                    this.form = None;
                    this.open(window, cx);
                }
                (Err(error), Some(form)) => {
                    form.is_busy = false;
                    form.problem = Some(error.into());
                }
                (Err(_), None) => {}
            },
        );
        cx.notify();
    }

    pub(super) fn remove(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.removing = None;
        self.changing = Some(name.clone());
        ask(
            &self.project,
            Command::RemoveLanguageServer { name },
            window,
            cx,
            |this: &mut Self, answer, window, cx| {
                this.changing = None;
                this.problem = answer.err().map(Into::into);
                this.open(window, cx);
            },
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings_are_shown_with_a_dot() {
        let files = ["c", "d.ts", "Dockerfile"].map(str::to_owned);
        assert_eq!(listed(&files), ".c .d.ts Dockerfile");
    }
}
