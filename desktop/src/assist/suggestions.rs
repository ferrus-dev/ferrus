//! How a model would go on at the cursor, in gray.
//!
//! The editor asks after each typed letter, draws the answer, and drops the question with the next
//! key. What is written into the text comes from here, since the editor hides what stands behind the
//! cursor, and that is drawn once more.

use super::Assist;
use crate::{
    project::{ProjectEvent, is_any_working},
    theme::Colors,
    ui,
};
use ferrus::bridge::{AFTER_BYTES, Answer, BEFORE_BYTES, Command, Suggesting, is_outside};
use futures::channel::oneshot;
use gpui::{AnyElement, Context, EntityInputHandler, SharedString, Task, Window, prelude::*};
use gpui_component::{
    Rope, RopeExt,
    button::{Button, ButtonVariants},
};
use lsp_types::{InlineCompletionItem, InlineCompletionResponse};
use std::time::{Duration, Instant};

/// Until the editor asks. A list of names that is known already opens before.
pub(super) const LIST_FIRST: Duration = Duration::from_millis(10);
/// The user writes on, or a list of names opens.
const PAUSE: Duration = Duration::from_millis(300);
/// A server that does not answer is left alone for so long.
const RECOVERY: Duration = Duration::from_secs(30);

type Response = anyhow::Result<InlineCompletionResponse>;

#[derive(Default)]
pub(super) struct Ahead {
    /// As the state of the project has it.
    on: Option<Suggesting>,
    shown: Option<Shown>,
    /// Why there was no answer the last time.
    failure: Option<(Instant, SharedString)>,
    /// The editor is made to ask, although nothing was typed.
    pub(super) is_nudging: bool,
}

/// A suggestion on screen.
struct Shown {
    text: Rope,
    cursor: usize,
    /// What the user has not written yet.
    rest: String,
}

/// The text around the cursor, for the model.
#[derive(Debug, PartialEq)]
struct Around {
    before: String,
    after: String,
}

impl Shown {
    /// The same suggestion after the user has typed the beginning of it. `None` after any other
    /// change.
    fn follow(mut self, text: &Rope, cursor: usize) -> Option<Self> {
        let typed = cursor.checked_sub(self.cursor)?;
        if text.len() != self.text.len() + typed {
            return None;
        }

        let old = &self.text;
        let is_same = old.slice(..self.cursor) == text.slice(..self.cursor)
            && old.slice(self.cursor..) == text.slice(cursor..);
        let typed = text.slice(self.cursor..cursor).to_string();
        let rest = self.rest.strip_prefix(&typed).filter(|_| is_same)?;
        if rest.is_empty() {
            return None;
        }
        self.rest = rest.to_owned();
        (self.text, self.cursor) = (text.clone(), cursor);
        Some(self)
    }

    fn item(&self) -> InlineCompletionResponse {
        let behind = behind(&self.text, self.cursor);
        // More lines are drawn below, and nothing stands behind the cursor then.
        InlineCompletionResponse::Array(vec![InlineCompletionItem {
            insert_text: format!("{}{}", self.rest, behind.trim_end()),
            filter_text: None,
            range: None,
            command: None,
            insert_text_format: None,
        }])
    }
}

fn nothing() -> InlineCompletionResponse {
    InlineCompletionResponse::Array(Vec::new())
}

/// What follows the cursor in its line.
fn behind(text: &Rope, cursor: usize) -> String {
    let at = text.offset_to_point(cursor);
    let line = text.slice_line(at.row).to_string();
    let behind = line.get(at.column..).unwrap_or_default();
    behind.trim_end_matches(['\n', '\r']).to_owned()
}

/// `None` where the user is writing within a line, or in an empty file.
fn around(text: &Rope, cursor: usize) -> Option<Around> {
    let is_end = |next: char| next.is_whitespace() || ")]}>\"'`;,".contains(next);
    if !behind(text, cursor).chars().all(is_end) {
        return None;
    }

    let start = text.ceil_char_boundary(cursor.saturating_sub(BEFORE_BYTES));
    let mut before = text.slice(start..cursor).to_string();
    if start > 0
        && let Some(end) = before.find('\n')
    {
        before.drain(..=end);
    }
    let end = text.floor_char_boundary(text.len().min(cursor + AFTER_BYTES));
    let mut after = text.slice(cursor..end).to_string();
    if end < text.len()
        && let Some(end) = after.rfind('\n')
    {
        after.truncate(end + 1);
    }
    let is_empty = before.trim().is_empty() && after.trim().is_empty();
    (!is_empty).then_some(Around { before, after })
}

impl Assist {
    /// Whether the settings have changed.
    pub(super) fn follow_suggestions(&mut self, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        let state = project.state.as_ref().filter(|_| project.failure.is_none());
        let on = state.and_then(|state| state.suggestions);
        let on = on.filter(|_| !is_outside(&self.path));
        if on != self.ahead.on {
            self.ahead = Ahead {
                on,
                ..Ahead::default()
            };
            self.provide(cx);
        }
    }

    pub(super) fn has_suggestions(&self) -> bool {
        self.ahead.on.is_some()
    }

    /// Whether they wait until Nano is done, in any project.
    fn has_to_wait(&self, cx: &gpui::App) -> bool {
        self.ahead.on.is_some_and(|on| on.shares_server) && is_any_working(cx)
    }

    /// The editor asks. It is being updated, so what it has comes with the question.
    pub(super) fn suggest(
        &mut self,
        text: &Rope,
        cursor: usize,
        cx: &mut Context<Self>,
    ) -> Task<Response> {
        self.follow_cursor(text, cursor);
        if let Some(shown) = &self.ahead.shown {
            return Task::ready(Ok(shown.item()));
        }

        let failed = self.ahead.failure.as_ref();
        let is_recovering = failed.is_some_and(|(at, _)| at.elapsed() < RECOVERY);
        let can_ask = self.has_suggestions() && self.is_loaded && !self.is_deleting;
        let around = around(text, cursor).filter(|_| can_ask && !is_recovering);
        let Some(around) = around else {
            return Task::ready(Ok(nothing()));
        };
        if self.has_to_wait(cx) {
            // The bar says so.
            cx.notify();
            return Task::ready(Ok(nothing()));
        }

        let text = text.clone();
        // The editor drops this with the next key.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let asked = this.update(cx, |this, cx| {
                let is_choice = !this.editor.read(cx).selected_range().is_empty();
                (!is_choice && !this.is_offering(cx)).then(|| this.ask_model(around, cx))
            })?;
            let Some((answer, asking)) = asked else {
                return Ok(nothing());
            };
            let answer = answer.await;
            let _ = asking.send(());
            this.update(cx, |this, cx| this.suggested(answer, text, cursor, cx))
        })
    }

    /// Dropping the sender ends the question.
    fn ask_model(
        &self,
        around: Around,
        cx: &mut Context<Self>,
    ) -> (
        impl Future<Output = Result<Answer, String>> + use<>,
        oneshot::Sender<()>,
    ) {
        let suggest = Command::Suggest {
            path: self.path.to_string(),
            before: around.before,
            after: around.after,
        };
        let answer = self
            .project
            .update(cx, |project, _| project.request(suggest));
        let (asking, is_answered) = oneshot::channel();
        let project = self.project.downgrade();
        cx.spawn(async move |_, cx| {
            if is_answered.await.is_err() {
                // Its answer says nothing new.
                let _ = project.update(cx, |project, _| {
                    drop(project.request(Command::StopSuggesting));
                });
            }
        })
        .detach();
        (answer, asking)
    }

    fn suggested(
        &mut self,
        answer: Result<Answer, String>,
        text: Rope,
        cursor: usize,
        cx: &mut Context<Self>,
    ) -> InlineCompletionResponse {
        cx.notify();
        let rest = match answer {
            Ok(Answer::Suggestion { text }) => text,
            Ok(_) => String::new(),
            Err(error) => {
                self.ahead.failure = Some((Instant::now(), error.into()));
                return nothing();
            }
        };
        self.ahead.failure = None;
        // The list of names has the keys now.
        if rest.is_empty() || self.is_offering(cx) {
            return nothing();
        }
        let shown = Shown { text, cursor, rest };
        let item = shown.item();
        self.ahead.shown = Some(shown);
        item
    }

    /// The editor hides a suggestion when the cursor moves, and so it is forgotten here.
    pub(super) fn follow_cursor(&mut self, text: &Rope, cursor: usize) {
        let shown = self.ahead.shown.take();
        self.ahead.shown = shown.and_then(|shown| shown.follow(text, cursor));
    }

    /// The user does not want it.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        // Escape closes the list first.
        if !self.is_offering(cx) {
            self.ahead.shown = None;
        }
    }

    /// Write what is suggested. Returns whether there was something.
    pub(super) fn accept_suggestion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let editor = self.editor.read(cx);
        let (text, cursor) = (editor.text().clone(), editor.cursor());
        self.follow_cursor(&text, cursor);
        let Some(shown) = self.ahead.shown.take() else {
            return false;
        };
        self.editor
            .update(cx, |editor, cx| editor.insert(shown.rest, window, cx));
        self.nudge(window, cx);
        true
    }

    /// The editor asks when a letter is typed, but not after Enter or Tab.
    pub(super) fn nudge(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_suggestions() {
            return;
        }

        let (this, editor) = (cx.entity().downgrade(), self.editor.clone());
        let set = move |is_nudging: bool, cx: &mut gpui::App| {
            let _ = this.update(cx, |this, _| this.ahead.is_nudging = is_nudging);
        };
        window.defer(cx, move |window, cx| {
            set(true, cx);
            editor.update(cx, |editor, cx| {
                if editor.selected_range().is_empty() {
                    editor.replace_text_in_range(None, "", window, cx);
                }
            });
            set(false, cx);
        });
    }

    /// Why there are none, for the bar above the text.
    pub(super) fn suggestion_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.has_to_wait(cx) {
            let wait = ui::hint("Suggestions wait for Nano", cx);
            return Some(wait.into_any_element());
        }

        let (_, failure) = self.ahead.failure.as_ref()?;
        let button: Button = ui::small_button("suggestions-failed", "Suggestions failed");
        let button = button
            .ghost()
            .text_color(cx.colors().amber)
            .tooltip(failure.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                // What the user changes there may help at once.
                this.ahead.failure = None;
                this.project
                    .update(cx, |_, cx| cx.emit(ProjectEvent::OpenModelSettings));
            }));
        Some(button.into_any_element())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A text with its cursor at `|`.
    fn place(text: &str) -> (Rope, usize) {
        let cursor = text.find('|').unwrap();
        (Rope::from(text.replacen('|', "", 1).as_str()), cursor)
    }

    fn shown(at: &str, rest: &str) -> Shown {
        let (text, cursor) = place(at);
        Shown {
            text,
            cursor,
            rest: rest.into(),
        }
    }

    #[test]
    fn a_suggestion_stays_while_the_user_writes_it() {
        let after = |now: &str| {
            let (text, cursor) = place(now);
            let shown = shown("a(\u{e9}|)\n", "bc").follow(&text, cursor)?;
            Some(shown.rest)
        };
        assert_eq!(after("a(\u{e9}|)\n").as_deref(), Some("bc"));
        assert_eq!(after("a(\u{e9}b|)\n").as_deref(), Some("c"));
        // Written, another letter, less, elsewhere, and another text.
        for now in [
            "a(\u{e9}bc|)\n",
            "a(\u{e9}x|)\n",
            "a(|)\n",
            "a(\u{e9})|\n",
            "b(\u{e9}b|)\n",
        ] {
            assert_eq!(after(now), None, "{now}");
        }
    }

    #[test]
    fn what_stands_behind_the_cursor_is_drawn_too() {
        let drawn = |at: &str, rest: &str| match shown(at, rest).item() {
            InlineCompletionResponse::Array(items) => items[0].insert_text.clone(),
            InlineCompletionResponse::List(_) => panic!("a list"),
        };
        assert_eq!(drawn("a(|);  \nb", "c, d"), "c, d);");
        assert_eq!(drawn("a |\nb", "= {\n}"), "= {\n}");
        assert_eq!(drawn("a |", "b"), "b");
    }

    #[test]
    fn the_model_gets_whole_lines_around_the_cursor() {
        let around = |text: &str| {
            let (text, cursor) = place(text);
            around(&text, cursor)
        };
        let small = around("a\n  b|);\nc").unwrap();
        assert_eq!(
            (small.before.as_str(), small.after.as_str()),
            ("a\n  b", ");\nc")
        );
        for text in ["a | b", "|", " \n|\n"] {
            assert_eq!(around(text), None, "{text:?}");
        }

        let line = "caf\u{e9}\n";
        let long = format!("{}x|\n{}", line.repeat(4000), line.repeat(4000));
        let long = around(&long).unwrap();
        assert!(long.before.starts_with(line) && long.before.ends_with("\nx"));
        assert!(long.before.len() <= BEFORE_BYTES && long.before.len() > BEFORE_BYTES - 10);
        assert!(long.after.ends_with(line) && long.after.len() <= AFTER_BYTES);
        // A line that is longer than that is cut.
        let one = around(&format!("{}|", "\u{e9}".repeat(9000))).unwrap();
        assert!(one.before.len() <= BEFORE_BYTES && one.before.len() > BEFORE_BYTES - 4);
    }
}
