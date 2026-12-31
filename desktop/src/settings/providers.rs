//! The accounts and servers that have models for the project.

mod form;

use crate::{
    project::{Project, change_models},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Command, Provider, ProviderKind};
use form::Form;
use gpui::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{Icon, button::Button};
use gpui_kit_assets::IconName;

const ABOUT: &str = "Accounts and servers with models, for this project only. All of it is stored encrypted, the addresses too.";
const FROM_FILE: &str = "This is the server of ~/.ferrus/nano.toml, which the terminal uses too. The first change here gives the project settings of its own, and leaves that file alone.";

pub struct ProviderList {
    project: Entity<Project>,
    form: Option<Entity<Form>>,
    /// The provider whose removal waits for a second click.
    removing: Option<String>,
    _changes: Subscription,
    _form: Option<Subscription>,
}

impl ProviderList {
    pub fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&project, |_, _, cx| cx.notify()),
            project,
            form: None,
            removing: None,
            _form: None,
        }
    }

    fn edit(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project.clone();
        let form = cx.new(|cx| Form::new(project, provider, window, cx));
        self._form = Some(cx.subscribe(&form, |this, _, _: &form::Closed, cx| {
            this.form = None;
            this._form = None;
            cx.notify();
        }));
        self.form = Some(form);
        self.removing = None;
        cx.notify();
    }

    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.removing.as_ref() != Some(&id) {
            self.removing = Some(id);
            return cx.notify();
        }

        self.removing = None;
        change_models(
            &self.project,
            Command::RemoveProvider { id },
            window,
            cx,
            |_: &mut Self, removed, window, cx| {
                if let Err(error) = removed {
                    ui::complain(error, window, cx);
                }
            },
        );
        cx.notify();
    }

    fn row(&self, index: usize, provider: &Provider, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let is_removing = self.removing.as_ref() == Some(&provider.id);
        let edited = provider.clone();
        let removed = provider.id.clone();
        let is_named = provider.name != provider.kind.name();
        let count = provider.models.len();
        // The one of Copilot has the plan in it, which shows whether this is the right account.
        let address = Some(provider.base_url.clone())
            .filter(|url| !url.is_empty())
            .or(provider.endpoint.clone());
        let state = match &provider.problem {
            Some(problem) => ui::hint(problem.clone(), cx).text_color(colors.danger),
            None if count == 1 => ui::hint("1 model", cx),
            None if count > 1 => ui::hint(format!("{count} models"), cx),
            None if self.project.read(cx).is_listing() => ui::hint("Asking for its models...", cx),
            None => ui::hint("It lists no chat models. Enter the ID of one below.", cx)
                .text_color(colors.amber),
        };
        ui::card(cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.bright)
                            .child(provider.name.clone()),
                    )
                    .when(is_named, |head| {
                        head.child(ui::badge(provider.kind.name(), colors.dim, cx))
                    })
                    .child(div().flex_1())
                    .child(ui::small_button(("edit-provider", index), "Edit").on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.edit(edited.clone(), window, cx)
                        }),
                    ))
                    .child(
                        ui::small_button(
                            ("remove-provider", index),
                            if is_removing { "Sure?" } else { "Remove" },
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.remove(removed.clone(), window, cx),
                        )),
                    ),
            )
            .children(address.map(|address| {
                ui::mono(address, cx)
                    .text_size(px(11.5))
                    .text_color(colors.dim)
            }))
            .child(state)
            .into_any_element()
    }

    /// What can be added.
    fn offer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let buttons = ProviderKind::ALL.map(|kind| {
            ui::small_button(kind.name(), kind.name()).on_click(cx.listener(
                move |this, _, window, cx| {
                    let provider = Provider {
                        kind,
                        ..Provider::default()
                    };
                    this.edit(provider, window, cx);
                },
            ))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(ui::hint("Add", cx))
            .children(buttons)
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_listing = self.project.read(cx).is_listing();
        let refresh = Button::new("refresh-models")
            .icon(Icon::new(IconName::RefreshCw))
            .outline()
            .tooltip("Refresh the lists of models")
            .accessibility_label("Refresh the lists of models")
            .loading(is_listing)
            .on_click(cx.listener(|this, _, _, cx| {
                this.project
                    .update(cx, |project, cx| project.refresh_models(cx));
            }));
        div()
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(ui::heading("Providers", cx))
                    .child(ui::hint(ABOUT, cx)),
            )
            .child(refresh)
    }
}

impl Render for ProviderList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let project = self.project.read(cx);
        let settings = project.models.as_ref();
        let providers = settings.map_or_else(Vec::new, |settings| settings.providers.clone());
        let is_from_file = settings.is_some_and(|own| !own.saved && !own.providers.is_empty());
        let is_empty = settings.is_some_and(|own| own.providers.is_empty());
        let problem = project.models_problem.clone();
        let rows: Vec<_> = providers
            .iter()
            .enumerate()
            .map(|(index, provider)| self.row(index, provider, cx))
            .collect();
        let editor = match &self.form {
            Some(form) => form.clone().into_any_element(),
            None => self.offer(cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.head(cx))
            .children(problem.map(|problem| ui::callout(colors.danger, cx).child(problem)))
            .when(is_empty && self.form.is_none(), |page| {
                page.child(ui::callout(colors.amber, cx).child(
                    "Nano needs a model before it can start. Add an account or a server that has one.",
                ))
            })
            .children(rows)
            .when(is_from_file, |page| page.child(note(FROM_FILE, cx)))
            .child(editor)
    }
}

fn note(text: &'static str, cx: &App) -> gpui::Div {
    ui::hint(text, cx).text_size(px(12.))
}
