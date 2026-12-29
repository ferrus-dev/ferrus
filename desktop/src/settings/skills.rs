//! The skills in the repository: what is there, and a look at a package before it is installed.

use super::field;
use crate::{
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Installed, Level, Skill, SkillPackage};
use gpui::{AnyElement, Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable,
    input::{Input, InputEvent, InputState},
    text::TextView,
};

pub struct SkillSettings {
    project: Entity<Project>,
    skills: Vec<Skill>,
    url: Entity<InputState>,
    package: Option<SkillPackage>,
    problem: Option<String>,
    /// What is under way: a URL being read, or the name of a skill.
    busy: Option<String>,
    removing: Option<String>,
    reading: bool,
    _enter: Subscription,
}

impl SkillSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        ask(
            &project,
            Command::ListSkills,
            window,
            cx,
            |this, answer, _, _| {
                this.listed(answer);
            },
        );
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://example.com/skill.zip, or a raw SKILL.md")
        });
        Self {
            _enter: cx.subscribe_in(&url, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.preview(window, cx);
                }
            }),
            project,
            skills: Vec::new(),
            url,
            package: None,
            problem: None,
            busy: None,
            removing: None,
            reading: false,
        }
    }

    fn listed(&mut self, answer: crate::link::Reply) -> bool {
        match answer {
            Ok(Answer::Skills { skills }) => {
                self.skills = skills;
                self.problem = None;
                true
            }
            Ok(_) => false,
            Err(error) => {
                self.problem = Some(error);
                false
            }
        }
    }

    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().trim().to_owned();
        if !url.is_empty() && self.busy.is_none() {
            self.look(Command::PreviewSkill { url }, String::new(), window, cx);
        }
    }

    /// Show what a URL serves, or whether an installed skill has changed at its source.
    fn look(
        &mut self,
        command: Command,
        busy: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let update = matches!(command, Command::CheckSkill { .. });
        self.busy = Some(busy);
        self.package = None;
        self.problem = None;
        self.reading = false;
        ask(
            &self.project,
            command,
            window,
            cx,
            move |this, answer, window, cx| {
                this.busy = None;
                match answer {
                    Ok(Answer::SkillPackage { package }) => {
                        if update && package.installed == Installed::Same {
                            ui::notify(
                                Level::Info,
                                format!("{} is up to date", package.name),
                                window,
                                cx,
                            );
                        } else {
                            this.package = Some(package);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => this.problem = Some(error),
                }
            },
        );
        cx.notify();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(package) = &self.package else {
            return;
        };
        self.busy = Some(package.name.clone());
        let command = Command::InstallSkill {
            url: package.url.clone(),
            digest: package.digest.clone(),
        };
        ask(
            &self.project,
            command,
            window,
            cx,
            |this, answer, window, cx| {
                this.busy = None;
                if this.listed(answer) {
                    this.package = None;
                    this.url.update(cx, |url, cx| url.set_value("", window, cx));
                }
            },
        );
        cx.notify();
    }

    fn remove(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.removing.as_ref() != Some(&name) {
            self.removing = Some(name);
            cx.notify();
            return;
        }
        self.removing = None;
        ask(
            &self.project,
            Command::RemoveSkill { name },
            window,
            cx,
            |this, answer, _, _| {
                this.listed(answer);
            },
        );
    }

    fn row(&self, index: usize, skill: &Skill, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let checked = skill.name.clone();
        let removed = skill.name.clone();
        let sure = self.removing.as_ref() == Some(&skill.name);
        let busy = self.busy.as_ref() == Some(&skill.name);
        ui::card(cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        ui::mono(skill.name.clone(), cx)
                            .text_size(px(13.))
                            .text_color(colors.bright),
                    )
                    .when_some(skill.version.clone(), |head, version| {
                        head.child(ui::mono(version, cx).text_color(colors.dim))
                    })
                    .when(skill.builtin, |head| {
                        head.child(ui::badge("part of ferrus", colors.teal, cx))
                    })
                    .when(skill.modified, |head| {
                        head.child(ui::badge("edited here", colors.amber, cx))
                    })
                    .child(div().flex_1())
                    .when(skill.source.is_some(), |head| {
                        head.child(
                            ui::small_button(("check", index), "Check for update")
                                .loading(busy)
                                .disabled(self.busy.is_some())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let name = checked.clone();
                                    this.look(
                                        Command::CheckSkill { name: name.clone() },
                                        name,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when(!skill.builtin, |head| {
                        head.child(
                            ui::small_button(
                                ("remove", index),
                                if sure { "Sure?" } else { "Remove" },
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.remove(removed.clone(), window, cx);
                                },
                            )),
                        )
                    }),
            )
            .when(!skill.description.is_empty(), |card| {
                card.child(
                    div()
                        .text_size(px(12.5))
                        .line_clamp(3)
                        .child(skill.description.clone()),
                )
            })
            .when_some(skill.source.clone(), |card, source| {
                card.child(
                    ui::mono(source, cx)
                        .text_size(px(11.5))
                        .text_color(colors.dim)
                        .truncate(),
                )
            })
            .when_some(skill.problem.clone(), |card, problem| {
                card.child(ui::hint(problem, cx).text_color(colors.danger))
            })
            .into_any_element()
    }

    fn package(&self, package: &SkillPackage, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let (action, note) = match package.installed {
            Installed::No => ("Install", None),
            Installed::Same => (
                "Install again",
                Some("The project has exactly this version."),
            ),
            Installed::Different => (
                "Replace",
                Some("The project has another version. It moves to the trash of Ferrus."),
            ),
        };
        let files = format!("Files: {}", package.files.join(", "));
        let skipped = (!package.skipped.is_empty()).then(|| {
            let skipped: Vec<_> = package
                .skipped
                .iter()
                .map(|(path, reason)| format!("{path} ({reason})"))
                .collect();
            format!("Left out: {}", skipped.join(", "))
        });
        ui::callout(colors.accent, cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::heading(package.name.clone(), cx))
                    .when_some(package.version.clone(), |head, version| {
                        head.child(ui::mono(version, cx).text_color(colors.dim))
                    }),
            )
            .child(div().text_size(px(13.)).child(package.description.clone()))
            .child(ui::hint(files, cx))
            .children(skipped.map(|skipped| ui::hint(skipped, cx).text_color(colors.amber)))
            .children(note.map(|note| ui::hint(note, cx)))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        ui::small_button(
                            "read",
                            if self.reading {
                                "Hide instructions"
                            } else {
                                "Read instructions"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reading = !this.reading;
                            cx.notify();
                        })),
                    )
                    .child(div().flex_1())
                    .child(ui::small_button("forget", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.package = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        ui::main_button("install", action)
                            .loading(self.busy.is_some())
                            .disabled(self.busy.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
                    ),
            )
            .when(self.reading, |card| {
                card.child(
                    div()
                        .id("instructions")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .p_3()
                        .rounded(px(7.))
                        .bg(colors.panel)
                        .child(
                            TextView::markdown("skill", package.instructions.clone())
                                .selectable(true),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for SkillSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let rows: Vec<_> = self
            .skills
            .iter()
            .enumerate()
            .map(|(index, skill)| self.row(index, skill, cx))
            .collect();
        let package = self
            .package
            .as_ref()
            .map(|package| self.package(package, cx));
        let looking = self.busy.as_deref() == Some("");
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(ui::hint(
                "Instructions for kinds of tasks, in .agents/skills of the repository. Nano reads one when a request matches its description.",
                cx,
            ))
            .child(field(
                "Install from a URL",
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.url)))
                    .child(
                        ui::small_button("look", "Look at it")
                            .h_auto()
                            .loading(looking)
                            .disabled(self.busy.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.preview(window, cx))),
                    ),
                None,
                cx,
            ))
            .children(self.problem.clone().map(|problem| {
                ui::callout(colors.danger, cx).child(problem)
            }))
            .children(package)
            .children(rows)
    }
}
