//! Which model each role has, and the limits of a session.

use super::{field, model::ModelField};
use crate::{
    project::{Project, change_models},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Command, Level, Roles};
use gpui::{Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    Disableable,
    input::{Input, InputEvent, InputState},
};

pub struct RoleSettings {
    project: Entity<Project>,
    executor: Entity<ModelField>,
    supervisor: Entity<ModelField>,
    /// In the order of [`LIMITS`].
    limits: [Entity<InputState>; 3],
    /// What is saved. Until the form differs it follows that.
    saved: Option<Roles>,
    saving: bool,
    _events: Vec<Subscription>,
}

/// What a session can be limited in.
const LIMITS: [&str; 3] = ["minutes", "tokens", "requests"];

impl RoleSettings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limits =
            LIMITS.map(|_| cx.new(|cx| InputState::new(window, cx).placeholder("No limit")));
        // What is wrong with a limit is said under the fields.
        let mut events: Vec<_> = limits
            .iter()
            .map(|limit| {
                cx.subscribe(limit, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect();
        events.push(cx.observe_in(&project, window, |this, _, window, cx| {
            this.follow(window, cx);
        }));
        let mut settings = Self {
            _events: events,
            executor: cx.new(|cx| ModelField::new("Executor", false, window, cx)),
            supervisor: cx.new(|cx| ModelField::new("Supervisor", true, window, cx)),
            limits,
            project,
            saved: None,
            saving: false,
        };
        settings.follow(window, cx);
        settings
    }

    /// Show what the project has now, unless the user has changed the form.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.project.read(cx).models.clone() else {
            return;
        };
        for field in [&self.executor, &self.supervisor] {
            field.update(cx, |field, cx| field.list(&settings.providers, window, cx));
        }
        let is_new = self.saved.as_ref() != Some(&settings.roles);
        let is_untouched = self
            .saved
            .as_ref()
            .is_none_or(|saved| self.form(cx).is_ok_and(|form| form == *saved));
        if is_new && is_untouched {
            self.show(settings.roles, window, cx);
        }
        cx.notify();
    }

    fn show(&mut self, roles: Roles, window: &mut Window, cx: &mut Context<Self>) {
        let limits = [
            roles.session_minutes,
            roles.session_tokens,
            roles.session_requests,
        ]
        .map(|limit| limit.map_or_else(String::new, |limit| limit.to_string()));
        for (input, text) in self.limits.iter().zip(limits) {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.executor.update(cx, |field, cx| {
            field.show(&roles.executor, false, window, cx);
        });
        self.supervisor.update(cx, |field, cx| {
            let own = roles.supervisor.as_ref();
            let choice = own.unwrap_or(&roles.executor);
            field.show(choice, own.is_none(), window, cx);
        });
        self.saved = Some(roles);
    }

    /// The settings as they stand in the form.
    fn form(&self, cx: &gpui::App) -> Result<Roles, String> {
        let [session_minutes, session_tokens, session_requests] = self.limits(cx)?;
        Ok(Roles {
            executor: self.executor.read(cx).value(cx).unwrap_or_default(),
            supervisor: self.supervisor.read(cx).value(cx),
            session_minutes,
            session_tokens,
            session_requests,
        })
    }

    fn limits(&self, cx: &gpui::App) -> Result<[Option<u64>; 3], String> {
        let mut limits = [None; 3];
        for ((limit, input), unit) in limits.iter_mut().zip(&self.limits).zip(LIMITS) {
            *limit = parse_limit(&input.read(cx).value(), unit)?;
        }
        Ok(limits)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(roles) = self.form(cx) else {
            return;
        };
        self.saving = true;
        let save = Command::SaveRoles {
            roles: roles.clone(),
        };
        change_models(
            &self.project,
            save,
            window,
            cx,
            move |this: &mut Self, saved, window, cx| {
                this.saving = false;
                match saved {
                    Ok(()) => {
                        this.saved = Some(roles);
                        this.follow(window, cx);
                        let text = "Saved. New chats and tasks use these settings.";
                        ui::notify(Level::Success, text, window, cx);
                    }
                    Err(error) => ui::complain(error, window, cx),
                }
            },
        );
        cx.notify();
    }
}

/// The limit in a field, where nothing is no limit. Long numbers may have spaces.
fn parse_limit(text: &str, unit: &str) -> Result<Option<u64>, String> {
    let digits: String = text.split_whitespace().collect();
    if digits.is_empty() {
        return Ok(None);
    }

    match digits.parse() {
        Ok(limit) if limit > 0 => Ok(Some(limit)),
        _ => Err(format!(
            "Enter a whole number of {unit}, or nothing for no limit."
        )),
    }
}

impl Render for RoleSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let limit = self.limits(cx).err();
        let is_chosen = self
            .saved
            .as_ref()
            .is_some_and(|saved| !saved.executor.model.is_empty());
        div()
            .flex()
            .flex_col()
            .gap_4()
            .pt_6()
            .border_t_1()
            .border_color(colors.border)
            .child(ui::heading("Models of Nano", cx))
            .when(!is_chosen, |form| {
                form.child(
                    ui::callout(colors.amber, cx)
                        .child("Choose a model for the Executor. Nano cannot start before that."),
                )
            })
            .child(field(
                "Executor",
                self.executor.clone(),
                Some("Works on tasks, and answers in chats."),
                cx,
            ))
            .child(field(
                "Supervisor",
                self.supervisor.clone(),
                Some("Writes specifications and tasks with you, and answers the questions of the Executor."),
                cx,
            ))
            .child(
                field(
                    "Session limits",
                    div()
                        .flex()
                        .gap_2()
                        .children(self.limits.iter().zip(LIMITS).map(|(limit, unit)| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(limit).suffix(ui::hint(unit, cx)))
                        })),
                    None,
                    cx,
                )
                .child(match &limit {
                    Some(problem) => ui::hint(problem.clone(), cx).text_color(colors.danger),
                    None => ui::hint("Empty is no limit. Minutes include the time Nano waits for you, and tokens the whole history, which goes with every request.", cx),
                }.text_size(px(12.))),
            )
            .child(
                div().flex().justify_end().child(
                    ui::main_button("save-roles", "Save")
                        .loading(self.saving)
                        .disabled(self.saving || limit.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_limit_is_none() {
        assert_eq!(parse_limit(" ", "minutes"), Ok(None));
        assert_eq!(parse_limit(" 90 ", "minutes"), Ok(Some(90)));
        assert_eq!(parse_limit("2 000 000", "tokens"), Ok(Some(2_000_000)));
        for text in ["0", "-1", "1.5", "1,5", "an hour"] {
            assert!(parse_limit(text, "minutes").is_err(), "{text}");
        }
    }
}
