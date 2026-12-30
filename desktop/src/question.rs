//! A question in the window, for a system that has no dialog for it. The one that GPUI brings cuts off long text.

use crate::{theme::Colors, ui};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    PromptButton, PromptHandle, PromptLevel, PromptResponse, Render, RenderablePromptHandle,
    SharedString, Window, div, prelude::*, px,
};
use gpui_component::{ActiveTheme, window_paddings};

const WIDTH: f32 = 440.;

pub struct Question {
    title: SharedString,
    detail: Option<SharedString>,
    answers: Vec<PromptButton>,
    /// The answer that Enter gives.
    chosen: usize,
    focus: FocusHandle,
}

/// Goes to `App::set_prompt_builder`.
pub fn ask(
    _: PromptLevel,
    title: &str,
    detail: Option<&str>,
    answers: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let question = cx.new(|cx| Question {
        title: title.to_owned().into(),
        detail: detail.map(|detail| detail.to_owned().into()),
        answers: answers.to_vec(),
        chosen: 0,
        focus: cx.focus_handle(),
    });
    handle.with_view(question, window, cx)
}

/// What a key does to a question.
#[derive(Debug, PartialEq)]
enum Press {
    Choose(usize),
    Answer(usize),
}

fn press(key: &str, back: bool, chosen: usize, answers: &[PromptButton]) -> Option<Press> {
    let count = answers.len();
    match key {
        "enter" => (chosen < count).then_some(Press::Answer(chosen)),
        "escape" => {
            let cancel = answers.iter().position(PromptButton::is_cancel);
            cancel.map(Press::Answer)
        }
        // The first answer is the one on the right.
        "right" => Some(Press::Choose(chosen.saturating_sub(1))),
        "left" => Some(Press::Choose((chosen + 1).min(count.saturating_sub(1)))),
        "tab" if count > 0 && back => Some(Press::Choose((chosen + count - 1) % count)),
        "tab" if count > 0 => Some(Press::Choose((chosen + 1) % count)),
        _ => None,
    }
}

impl Question {
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        match press(&key.key, key.modifiers.shift, self.chosen, &self.answers) {
            Some(Press::Choose(index)) => {
                self.chosen = index;
                cx.notify();
            }
            Some(Press::Answer(index)) => cx.emit(PromptResponse(index)),
            None => {}
        }
        cx.stop_propagation();
    }
}

impl EventEmitter<PromptResponse> for Question {}

impl Focusable for Question {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Question {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        // Around a window that draws its own frame is room for its shadow.
        let shadow = window_paddings(window);
        // As in the dialogs of most Linux desktops, the answer that goes on is at the right.
        let answers = self
            .answers
            .iter()
            .enumerate()
            .rev()
            .map(|(index, answer)| {
                let label = answer.label().clone();
                let button = if index == self.chosen {
                    ui::main_button(("answer", index), label)
                } else {
                    ui::small_button(("answer", index), label)
                };
                button.on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(index))))
            });
        let card = div()
            .w(px(WIDTH))
            .max_w_full()
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(colors.border_strong)
            .bg(colors.panel)
            .shadow_lg()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.bright)
                    .child(self.title.clone()),
            )
            .children(self.detail.clone().map(|detail| {
                div()
                    .w_full()
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .child(detail)
            }))
            .child(
                div()
                    .pt_1()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children(answers),
            );
        let veil = div()
            .size_full()
            .p_4()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.4))
            .child(card);
        div()
            .id("question")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .occlude()
            .size_full()
            .pt(shadow.top)
            .pr(shadow.right)
            .pb(shadow.bottom)
            .pl(shadow.left)
            .font_family(cx.theme().font_family.clone())
            .text_color(colors.text)
            .child(veil)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_answered_from_the_keyboard() {
        let answers = ["Set up both", "Without Git", "Cancel"].map(PromptButton::from);
        let press = |key, back, chosen| press(key, back, chosen, &answers);
        assert_eq!(press("enter", false, 1), Some(Press::Answer(1)));
        assert_eq!(press("escape", false, 0), Some(Press::Answer(2)));
        assert_eq!(press("tab", false, 2), Some(Press::Choose(0)));
        assert_eq!(press("tab", true, 0), Some(Press::Choose(2)));
        assert_eq!(press("left", false, 2), Some(Press::Choose(2)));
        assert_eq!(press("right", false, 2), Some(Press::Choose(1)));
        assert_eq!(press("a", false, 0), None);
    }

    #[test]
    fn a_question_that_cannot_be_cancelled_waits_for_an_answer() {
        let answers = [PromptButton::from("OK")];
        assert_eq!(press("escape", false, 0, &answers), None);
        assert_eq!(press("enter", false, 0, &[]), None);
    }
}
