//! The settings of a project: its models, its tasks and checks, its repository graph, its language and MCP servers,
//! and its skills.

use crate::{project::Project, theme::Colors, ui};
use gpui::{Context, Entity, ScrollHandle, Subscription, Window, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement;

mod checks;
mod code;
mod graph;
mod key;
mod limit;
mod model;
mod providers;
mod roles;
mod servers;
mod skills;
mod suggestions;
mod tasks;

const WIDTH: f32 = 680.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Models,
    Tasks,
    Checks,
    Graph,
    Code,
    Servers,
    Skills,
}

pub struct Settings {
    tab: Tab,
    scroll: ScrollHandle,
    project: Entity<Project>,
    providers: Entity<providers::ProviderList>,
    roles: Entity<roles::RoleSettings>,
    suggestions: Entity<suggestions::SuggestionForm>,
    tasks: Entity<tasks::TaskSettings>,
    checks: Entity<checks::ChecksSettings>,
    graph: Entity<graph::GraphSettings>,
    code: Entity<code::CodeSettings>,
    servers: Entity<servers::ServerSettings>,
    skills: Entity<skills::SkillSettings>,
    _changes: Subscription,
}

impl Settings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            tab: Tab::Models,
            scroll: ScrollHandle::new(),
            _changes: cx.observe(&project, |_, _, cx| cx.notify()),
            providers: cx.new(|cx| providers::ProviderList::new(project.clone(), cx)),
            roles: cx.new(|cx| roles::RoleSettings::new(project.clone(), window, cx)),
            suggestions: cx.new(|cx| suggestions::SuggestionForm::new(project.clone(), window, cx)),
            tasks: cx.new(|cx| tasks::TaskSettings::new(project.clone(), window, cx)),
            checks: cx.new(|cx| checks::ChecksSettings::new(project.clone(), window, cx)),
            graph: cx.new(|cx| graph::GraphSettings::new(project.clone(), cx)),
            code: cx.new(|cx| code::CodeSettings::new(project.clone(), cx)),
            servers: cx.new(|cx| servers::ServerSettings::new(project.clone(), window, cx)),
            skills: cx.new(|cx| skills::SkillSettings::new(project.clone(), window, cx)),
            project,
        }
    }

    /// The page is about to be shown.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.project
            .update(cx, |project, cx| project.refresh_models(cx));
        self.checks.update(cx, |checks, cx| checks.open(window, cx));
        self.code.update(cx, |code, cx| code.open(window, cx));
    }

    /// The model for suggestions is at the end of its tab.
    pub fn choose_suggestions(&mut self) {
        self.tab = Tab::Models;
        self.scroll.scroll_to_bottom();
    }

    /// Have the page show the checks.
    pub fn choose_checks(&mut self) {
        self.tab = Tab::Checks;
    }

    pub fn choose_language_servers(&mut self) {
        self.tab = Tab::Code;
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let tabs = [
            (Tab::Models, "Models"),
            (Tab::Tasks, "Tasks"),
            (Tab::Checks, "Checks"),
            (Tab::Graph, "Repository graph"),
            (Tab::Code, "Language servers"),
            (Tab::Servers, "MCP servers"),
            (Tab::Skills, "Skills"),
        ]
        .into_iter()
        .map(|(tab, label)| {
            let on = tab == self.tab;
            div()
                .id(label)
                .px(px(10.))
                .pt(px(7.))
                .pb(px(9.))
                .text_size(px(13.))
                .cursor_pointer()
                .border_b_2()
                .border_color(if on {
                    colors.accent
                } else {
                    gpui::transparent_black()
                })
                .text_color(if on { colors.bright } else { colors.dim })
                .hover(|tab| tab.text_color(colors.bright))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
                .child(label)
        });
        let body = match self.tab {
            Tab::Models => {
                let settings = self.project.read(cx).models.as_ref();
                let has_providers = settings.is_some_and(|own| !own.providers.is_empty());
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(self.providers.clone())
                    // Without one there is no model to choose.
                    .when(has_providers, |page| {
                        page.child(self.roles.clone())
                            .child(self.suggestions.clone())
                    })
                    .into_any_element()
            }
            Tab::Tasks => self.tasks.clone().into_any_element(),
            Tab::Checks => self.checks.clone().into_any_element(),
            Tab::Graph => self.graph.clone().into_any_element(),
            Tab::Code => self.code.clone().into_any_element(),
            Tab::Servers => self.servers.clone().into_any_element(),
            Tab::Skills => self.skills.clone().into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_center()
                    .border_b_1()
                    .border_color(colors.border_soft)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(WIDTH))
                            .flex()
                            .gap_1()
                            .children(tabs),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("settings")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .flex()
                                    .justify_center()
                                    .p_6()
                                    .child(div().w_full().max_w(px(WIDTH)).child(body)),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

/// A labeled control with an explanation under it.
fn field(
    label: &'static str,
    control: impl IntoElement,
    explanation: Option<&'static str>,
    cx: &gpui::App,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(ui::caption(label, cx))
        .child(control)
        .children(explanation.map(|text| ui::hint(text, cx).text_size(px(12.))))
}

/// A small control beside what it is for. `problem` is under the control.
fn explained(
    label: &'static str,
    about: &'static str,
    control: impl IntoElement,
    problem: Option<String>,
    cx: &gpui::App,
) -> gpui::Div {
    let colors = cx.colors();
    div()
        .flex()
        .items_start()
        .gap_6()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(colors.text)
                        .child(label),
                )
                .child(ui::hint(about, cx).text_size(px(12.))),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .child(control)
                .children(problem.map(|problem| {
                    ui::hint(problem, cx)
                        .text_size(px(12.))
                        .text_color(colors.danger)
                })),
        )
}

/// Buttons of which one is chosen.
fn choices<T: Clone + PartialEq + 'static, V: 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = (T, gpui::SharedString)>,
    chosen: &T,
    cx: &mut Context<V>,
    choose: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + Clone + 'static,
) -> gpui::Div {
    let colors = cx.colors();
    let buttons: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(index, (value, label))| {
            let on = value == *chosen;
            let choose = choose.clone();
            ui::mono(label, cx)
                .id((id, index))
                .px(px(9.))
                .py(px(4.))
                .rounded(px(7.))
                .border_1()
                .cursor_pointer()
                .border_color(if on { colors.accent } else { colors.border })
                .bg(if on {
                    colors.soft(colors.accent)
                } else {
                    colors.panel
                })
                .text_color(if on { colors.accent } else { colors.text })
                .hover(|button| button.border_color(colors.border_strong))
                .on_click(cx.listener(move |this, _, window, cx| {
                    choose(this, value.clone(), window, cx);
                    cx.notify();
                }))
        })
        .collect();
    div().flex().flex_wrap().gap(px(6.)).children(buttons)
}
