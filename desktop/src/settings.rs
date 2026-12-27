//! The settings of a project: the model, its checks, its language and MCP servers, and its skills.

use crate::{project::Project, theme::Colors, ui};
use gpui::{Context, Entity, ScrollHandle, Window, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement;

mod checks;
mod code;
mod key;
mod model;
mod provider;
mod servers;
mod skills;
mod suggestions;

const WIDTH: f32 = 680.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Model,
    Checks,
    Code,
    Servers,
    Skills,
}

pub struct Settings {
    tab: Tab,
    scroll: ScrollHandle,
    provider: Entity<provider::ProviderSettings>,
    suggestions: Entity<suggestions::SuggestionForm>,
    checks: Entity<checks::ChecksSettings>,
    code: Entity<code::CodeSettings>,
    servers: Entity<servers::ServerSettings>,
    skills: Entity<skills::SkillSettings>,
}

impl Settings {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            tab: Tab::Model,
            scroll: ScrollHandle::new(),
            provider: cx.new(|cx| provider::ProviderSettings::new(project.clone(), window, cx)),
            suggestions: cx.new(|cx| suggestions::SuggestionForm::new(project.clone(), window, cx)),
            checks: cx.new(|cx| checks::ChecksSettings::new(project.clone(), window, cx)),
            code: cx.new(|cx| code::CodeSettings::new(project.clone(), cx)),
            servers: cx.new(|cx| servers::ServerSettings::new(project.clone(), window, cx)),
            skills: cx.new(|cx| skills::SkillSettings::new(project, window, cx)),
        }
    }

    /// The page is about to be shown.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.provider
            .update(cx, |provider, cx| provider.open(window, cx));
        self.suggestions
            .update(cx, |suggestions, cx| suggestions.open(window, cx));
        self.checks.update(cx, |checks, cx| checks.open(window, cx));
        self.code.update(cx, |code, cx| code.open(window, cx));
    }

    /// The model for suggestions is at the end of its tab.
    pub fn choose_suggestions(&mut self) {
        self.tab = Tab::Model;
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
            (Tab::Model, "Model"),
            (Tab::Checks, "Checks"),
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
            Tab::Model => div()
                .flex()
                .flex_col()
                .gap_6()
                .child(self.provider.clone())
                .child(self.suggestions.clone())
                .into_any_element(),
            Tab::Checks => self.checks.clone().into_any_element(),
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
