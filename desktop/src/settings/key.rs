//! The key of a provider. The saved one is not known here, only that there is one.

use super::field;
use crate::{theme::Colors, ui};
use ferrus::bridge::{KeyChange, ProviderKind, Secret, same_server};
use gpui::{App, Context, Entity, EventEmitter, Subscription, Window, div, prelude::*, px};
use gpui_component::{
    button::Button,
    input::{Input, InputEvent, InputState},
};

pub struct KeyField {
    kind: ProviderKind,
    /// A new key.
    input: Entity<InputState>,
    /// The server that the saved key is for, if there is one.
    saved_for: Option<String>,
    /// The server in the form.
    server: String,
    /// Saving removes the saved key.
    is_forgotten: bool,
    _input: Subscription,
}

/// The user has pressed Enter in it.
pub struct Entered;

impl EventEmitter<Entered> for KeyField {}

impl KeyField {
    /// For a provider of this kind, whose saved key is for the server `saved_for`.
    pub fn new(
        kind: ProviderKind,
        saved_for: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let field = Self {
            _input: cx.subscribe(&input, |_, _, event, cx| match event {
                InputEvent::PressEnter { .. } => cx.emit(Entered),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            kind,
            input,
            server: saved_for.clone().unwrap_or_default(),
            saved_for,
            is_forgotten: false,
        };
        field.describe(window, cx);
        field
    }

    /// The form has this server now.
    pub fn follow(&mut self, server: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.server = server.to_owned();
        self.describe(window, cx);
    }

    fn is_saved_here(&self) -> bool {
        let saved_for = self.saved_for.as_ref();
        saved_for.is_some_and(|saved_for| same_server(saved_for, &self.server))
    }

    /// The empty field says what becomes of a saved key.
    fn describe(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match (self.is_saved_here(), self.is_forgotten) {
            (true, false) => "Saved. Enter another one to replace it",
            (true, true) => "Removed when you save",
            (false, _) if self.kind.needs_key() => "Paste it here",
            (false, _) => "Only if the server asks for one",
        };
        self.input
            .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        cx.notify();
    }

    /// A key that is not saved yet.
    fn entered(&self, cx: &App) -> Option<Secret> {
        let key = self.input.read(cx).value();
        let key = key.trim();
        (!key.is_empty()).then(|| Secret(key.into()))
    }

    pub fn change(&self, cx: &App) -> KeyChange {
        match self.entered(cx) {
            Some(key) => KeyChange::Set(key),
            None if self.is_forgotten => KeyChange::Remove,
            None => KeyChange::Keep,
        }
    }

    /// Whether a provider that needs a key has none after saving.
    pub fn is_missing(&self, cx: &App) -> bool {
        self.kind.needs_key() && !self.is_saved_here() && self.entered(cx).is_none()
    }
}

impl Render for KeyField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_here = self.is_saved_here();
        let is_empty = self.entered(cx).is_none();
        let (label, about) = match self.kind {
            ProviderKind::GithubCopilot => (
                "Token",
                "A fine-grained personal access token of your account with the permission \"Copilot Requests\". Classic tokens (ghp_) do not work.",
            ),
            _ => (
                "API key",
                "Encrypted in the files of this project, and sent only to this provider.",
            ),
        };
        let hint = match &self.saved_for {
            Some(server) if !is_here && is_empty => ui::hint(
                format!("The saved key is for {server}. This server does not get it, and saving removes it."),
                cx,
            )
            .text_color(cx.colors().amber),
            _ => ui::hint(about, cx),
        };
        let forget = if self.is_forgotten { "Keep" } else { "Remove" };
        let input = Input::new(&self.input).mask_toggle();
        let row =
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(input))
                .when(is_here && is_empty && !self.kind.needs_key(), |row| {
                    row.child(Button::new("forget-key").label(forget).outline().on_click(
                        cx.listener(|this, _, window, cx| {
                            this.is_forgotten = !this.is_forgotten;
                            this.describe(window, cx);
                        }),
                    ))
                });
        field(label, row, None, cx).child(hint.text_size(px(12.)))
    }
}
