//! The language servers: what is on this computer, which of them the user turned on, and those that
//! the user has added.

mod form;

use super::choices;
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, FoundServer, LanguageServer, ServerChoice, ServerState};
use form::{Form, listed};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, Entity, SharedString, Window, div, prelude::*, px,
};
use gpui_component::Disableable;

const ABOUT: &str = "A language server shows errors and warnings in the files you open here, explains names, leads to where they are defined, and completes them as you write. Ferrus finds the servers on this computer and installs none.";
const TRUST: &str = "Turn it on in projects you trust.";
const OTHERS: &str = "For any other language, add a server with the command that starts it.";
/// The server that has a choice of features.
const RUST: &str = "rust-analyzer";
const FEATURES: &str = "Code behind a feature that is not on gets no help. With all of them on, features that exclude each other cause errors that a build does not have.";

pub struct CodeSettings {
    project: Entity<Project>,
    /// `None` until they were looked for.
    found: Option<Vec<FoundServer>>,
    is_looking: bool,
    /// The server being turned on or off.
    changing: Option<String>,
    /// The server whose removal waits for a second click.
    removing: Option<String>,
    form: Option<Form>,
    problem: Option<SharedString>,
}

impl CodeSettings {
    pub fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        // How they are is a part of the state of the project.
        cx.observe(&project, |_, _, cx| cx.notify()).detach();
        Self {
            project,
            found: None,
            is_looking: false,
            changing: None,
            removing: None,
            form: None,
            problem: None,
        }
    }

    /// One may have been installed since.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_looking = true;
        cx.notify();
        ask(
            &self.project,
            Command::FindLanguageServers,
            window,
            cx,
            |this: &mut Self, answer, _, _| {
                this.is_looking = false;
                match answer {
                    Ok(Answer::LanguageServers { servers }) => {
                        this.problem = None;
                        this.found = Some(servers);
                    }
                    Ok(_) => this.problem = Some("ferrus did not list them".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
            },
        );
    }

    fn set(
        &mut self,
        name: String,
        choice: ServerChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changing = Some(name.clone());
        self.problem = None;
        let set = Command::SetLanguageServer { name, choice };
        ask(
            &self.project,
            set,
            window,
            cx,
            |this: &mut Self, answer, _, _| {
                this.changing = None;
                this.problem = answer.err().map(Into::into);
            },
        );
        cx.notify();
    }

    fn servers(&self, cx: &Context<Self>) -> Vec<LanguageServer> {
        let state = self.project.read(cx).state.as_ref();
        state.map_or_else(Vec::new, |state| state.language_servers.clone())
    }

    fn found(&self, server: &LanguageServer) -> Option<&FoundServer> {
        let mut found = self.found.iter().flatten();
        found.find(|found| found.name == server.name)
    }

    /// The servers of the user that take files from a known one, and which.
    fn rivals(&self, server: &LanguageServer, cx: &Context<Self>) -> Vec<(String, Vec<String>)> {
        if server.command.is_some() {
            return Vec::new();
        }

        let added = self.servers(cx).into_iter();
        let added = added.filter(|other| other.command.is_some() && other.choice.enabled);
        let shared = added.map(|mut other| {
            other.files.retain(|file| server.files.contains(file));
            (other.name, other.files)
        });
        shared.filter(|(_, files)| !files.is_empty()).collect()
    }

    /// The project may use it. One that is on or added is shown in any case.
    fn is_shown(&self, server: &LanguageServer) -> bool {
        let found = self.found(server);
        let is_mine = server.choice.enabled || server.command.is_some();
        self.found.is_some() && (is_mine || found.is_some_and(|found| found.fits))
    }

    fn server(&self, server: &LanguageServer, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let found = self.found(server);
        let (label, color) = status(server);
        let color = match color {
            Mood::Quiet => colors.dim,
            Mood::Good => colors.green,
            Mood::Working => colors.accent,
            Mood::Bad => colors.danger,
        };
        let choice = server.choice;
        let failure = match &server.state {
            _ if !choice.enabled => None,
            ServerState::Failed { reason } => Some(reason.clone()),
            ServerState::Ready { problem } => problem.clone(),
            _ => None,
        };
        let is_changing = self.changing.as_ref() == Some(&server.name);
        let has_failed = choice.enabled && matches!(server.state, ServerState::Failed { .. });
        let features = (choice.enabled && server.name == RUST)
            .then(|| Self::features(server.name.clone(), choice, cx));
        let own = server.command.is_some().then(|| self.own(server, cx));
        let button = |id: &'static str, label: &'static str, enabled: bool, main: bool| {
            let name = server.name.clone();
            let button = if main {
                ui::main_button(id, label)
            } else {
                ui::small_button(id, label)
            };
            button
                .loading(is_changing && enabled != choice.enabled)
                .disabled(is_changing)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set(name.clone(), ServerChoice { enabled, ..choice }, window, cx);
                }))
        };
        let version = found.map(|found| match (&found.version, &server.command) {
            (_, Some(command)) => div()
                .child(ui::mono(command.clone(), cx).text_size(px(12.)))
                .child(ui::hint(format!("For {}", listed(&server.files)), cx)),
            (Ok(version), None) => {
                // It may say its name first, or where that comes from.
                let version = version.rsplit(&*found.name).next().unwrap_or(version);
                let version = version.trim().trim_start_matches('v');
                ui::hint(format!("{}, version {version}", found.title), cx)
            }
            (Err(_), None) => ui::hint(found.title.clone(), cx),
        });
        let is_found = found.is_some_and(|found| found.version.is_ok());
        let rivals = self.rivals(server, cx);
        let missing = found.and_then(|found| Some((found, found.version.as_ref().err()?)));
        // Nobody needs it then.
        let missing = missing.filter(|_| rivals.is_empty() || choice.enabled);
        let install = missing.map(|(found, problem)| {
            let look_again = ui::small_button("look-again", "Look again")
                .loading(self.is_looking)
                .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)));
            let callout = ui::callout(colors.amber, cx).child(problem.clone());
            let Some(install) = &found.install else {
                return callout.child(div().flex().child(look_again));
            };
            let command = SharedString::from(install.clone());
            let copied = command.clone();
            callout
                .child(ui::hint(
                    "Run this in the folder of the project, and look again:",
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            ui::code_box("install", 60., cx)
                                .flex_1()
                                .min_w_0()
                                .child(command),
                        )
                        .child(ui::small_button("copy-install", "Copy").on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copied.to_string(),
                                ));
                            },
                        ))
                        .child(look_again),
                )
        });
        let nothing = found.filter(|found| !found.fits);
        let nothing = nothing.map(|_| ui::hint("This project has no files for it yet.", cx));
        let rivals = rivals.into_iter().map(|(name, files)| {
            let text = format!(
                "{name}, which you have added, is used for {}.",
                listed(&files)
            );
            ui::hint(text, cx)
        });
        let rivals: Vec<_> = rivals.collect();
        let about = found.map(|found| match server.command {
            Some(_) => ui::hint(found.about.clone(), cx),
            None => ui::hint(format!("{} {TRUST}", found.about), cx),
        });
        ui::card(cx)
            // The buttons of the cards have the same names.
            .id(SharedString::from(server.name.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::heading(server.name.clone(), cx))
                    .child(ui::badge(label, color, cx))
                    .child(div().flex_1())
                    .children(own)
                    .when(has_failed, |row| {
                        row.child(button("again", "Start again", true, false))
                    })
                    .child(if choice.enabled {
                        button("turn-off", "Turn off", false, false)
                    } else {
                        // Another toolchain may have it, so this is possible in any case.
                        button("turn-on", "Turn on", true, is_found)
                    }),
            )
            .children(version)
            .children(nothing)
            .children(rivals)
            .children(
                failure.map(|reason| ui::callout(colors.danger, cx).child(ui::mono(reason, cx))),
            )
            .children(install)
            .children(features)
            .children(about)
            .into_any_element()
    }

    /// Change or remove a server that the user has added.
    fn own(&self, server: &LanguageServer, cx: &mut Context<Self>) -> Div {
        let (edited, name) = (server.clone(), server.name.clone());
        let is_sure = self.removing.as_ref() == Some(&server.name);
        div()
            .flex()
            .gap_2()
            .child(ui::small_button("edit", "Edit").on_click(cx.listener(
                move |this, _, window, cx| {
                    this.edit(Some(&edited), window, cx);
                },
            )))
            .child(
                ui::small_button("remove", if is_sure { "Sure?" } else { "Remove" })
                    .disabled(self.changing.as_ref() == Some(&server.name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.removing.as_ref() == Some(&name) {
                            return this.remove(name.clone(), window, cx);
                        }
                        this.removing = Some(name.clone());
                        cx.notify();
                    })),
            )
    }

    /// The servers that are known and not shown, in a sentence.
    fn others(&self, servers: &[LanguageServer]) -> String {
        let hidden = servers.iter().filter(|server| !self.is_shown(server));
        let hidden = hidden.filter_map(|server| {
            let found = self.found(server)?;
            Some(format!("{} for {}", found.name, found.title))
        });
        let hidden: Vec<_> = hidden.collect();
        if hidden.is_empty() {
            return OTHERS.into();
        }
        format!(
            "Once the project has files for them, this page also offers {}. {OTHERS}",
            hidden.join(", ")
        )
    }

    fn features(name: String, choice: ServerChoice, cx: &mut Context<Self>) -> Div {
        let options = [
            (false, "Default features".into()),
            (true, "All features".into()),
        ];
        let choose =
            move |this: &mut Self, all_features, window: &mut Window, cx: &mut Context<Self>| {
                let choice = ServerChoice {
                    all_features,
                    ..choice
                };
                this.set(name.clone(), choice, window, cx);
            };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(choices(
                "features",
                options,
                &choice.all_features,
                cx,
                choose,
            ))
            .child(ui::hint(FEATURES, cx))
    }
}

enum Mood {
    Quiet,
    Good,
    Working,
    Bad,
}

/// How a server is, in a word or two.
fn status(server: &LanguageServer) -> (SharedString, Mood) {
    if !server.choice.enabled {
        return ("off".into(), Mood::Quiet);
    }
    match &server.state {
        ServerState::Idle => ("starts with the first file".into(), Mood::Quiet),
        ServerState::Starting => ("starting".into(), Mood::Working),
        ServerState::Busy { with } => (with.clone().into(), Mood::Working),
        ServerState::Ready { problem: None } => ("running".into(), Mood::Good),
        ServerState::Ready { problem: Some(_) } => ("running, with a problem".into(), Mood::Bad),
        ServerState::Failed { .. } => ("stopped".into(), Mood::Bad),
    }
}

impl Render for CodeSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let is_found = self.found.is_some();
        let looking = (!is_found).then(|| ui::hint("Looking for language servers...", cx));
        let servers = self.servers(cx);
        let shown = servers.iter().filter(|server| self.is_shown(server));
        let cards = shown.map(|server| match &self.form {
            // In its place, where the user has pressed the button.
            Some(form) if form.replaces.as_ref() == Some(&server.name) => form.draw(cx),
            _ => self.server(server, cx),
        });
        let cards: Vec<_> = cards.collect();
        let more = is_found.then(|| match &self.form {
            Some(form) if form.replaces.is_none() => form.draw(cx),
            _ => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(ui::hint(self.others(&servers), cx))
                .child(
                    ui::small_button("add", "Add a server...")
                        .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx))),
                )
                .into_any_element(),
        });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ui::hint(ABOUT, cx).pt(px(2.)))
            .children(
                self.problem
                    .clone()
                    .map(|problem| ui::callout(colors.danger, cx).child(ui::mono(problem, cx))),
            )
            .children(looking.filter(|_| self.problem.is_none()))
            .children(cards)
            .children(more)
    }
}
