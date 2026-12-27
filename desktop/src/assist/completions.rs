//! What the user may want to write at the cursor, as the language server of the file says.
//!
//! The editor asks for a list with each letter. The last answer is shown again at once, without what
//! no longer fits, and the next one replaces it.

use super::{Assist, Names, position, suggestions::LIST_FIRST};
use ferrus::bridge::{Answer, Command, Completion, Spot, TextChange, fit, is_in_name, word_before};
use gpui::{App, Context, Pixels, Task, Window, px};
use gpui_component::{
    Rope, RopeExt,
    input::{CompletionProvider, Enter, Lsp},
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, Documentation, InlineCompletionContext, InlineCompletionResponse,
    MarkupContent, MarkupKind, TextEdit,
};
use std::{ops::Range, rc::Rc, time::Duration};

/// Of the list, and of the documentation below it or beside it.
const WIDTH: Pixels = px(420.);
/// In a row of the list. The detail is left out when it gets fewer than these.
const ROW_CHARS: usize = 50;
const DETAIL_CHARS: usize = 14;
/// The files of languages where `->` leads to a member. In others a type follows it.
const ARROWS: [&str; 13] = [
    "c", "cc", "cpp", "cxx", "h", "hh", "hpp", "hxx", "m", "mm", "php", "pl", "pm",
];

/// An answer, and the text that it is about.
pub(super) struct Offer {
    text: Rope,
    cursor: usize,
    items: Vec<Completion>,
}

pub(super) fn set_up(lsp: &mut Lsp, names: Rc<Names>) {
    lsp.completion_provider = Some(names);
    lsp.completion_menu.max_width = WIDTH;
    lsp.set_completion_highlighter(Rc::new(matched));
}

impl CompletionProvider for Names {
    fn is_completion_trigger(&self, _: usize, typed: &str, cx: &mut App) -> bool {
        let mut letters = typed.chars();
        let one = letters.next().filter(|_| letters.next().is_none());
        let is_trigger = self.0.update(cx, |assist, _| {
            assist.is_deleting = typed.is_empty() && !assist.ahead.is_nudging;
            match one {
                // The model for suggestions alone knows no names.
                _ if assist.sent.is_empty() => false,
                Some(letter) => is_in_name(letter) || matches!(letter, '.' | ':' | '>'),
                None => assist.is_deleting && assist.offer.is_some(),
            }
        });
        is_trigger.unwrap_or(false)
    }

    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        context: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        // The editor is being updated, so what it has comes from here.
        let is_called = context.trigger_kind == CompletionTriggerKind::INVOKED;
        let items = self.0.update(cx, |assist, cx| {
            assist.complete(text, offset, is_called, cx)
        });
        items.unwrap_or_else(|_| listed(Vec::new()))
    }

    fn inline_completion(
        &self,
        text: &Rope,
        offset: usize,
        _: InlineCompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<InlineCompletionResponse>> {
        let suggest =
            |assist: &mut Assist, cx: &mut Context<Assist>| assist.suggest(text, offset, cx);
        let nothing = InlineCompletionResponse::Array(Vec::new());
        let suggested = self.0.update(cx, suggest);
        suggested.unwrap_or_else(|_| Task::ready(Ok(nothing)))
    }

    fn inline_completion_debounce(&self) -> Duration {
        LIST_FIRST
    }
}

fn listed(items: Vec<CompletionItem>) -> Task<anyhow::Result<CompletionResponse>> {
    Task::ready(Ok(CompletionResponse::Array(items)))
}

impl Assist {
    fn complete(
        &mut self,
        text: &Rope,
        cursor: usize,
        is_called: bool,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        if self.sent.is_empty() {
            return listed(Vec::new());
        }

        self.is_choosing = false;
        self._refresh = Task::ready(());
        let last = self.offer.take();
        let last = last.and_then(|last| last.moved(text, cursor));
        let is_started = last.is_some() || !self.is_deleting;
        let has_arrows = ARROWS.contains(&self.path.rsplit('.').next().unwrap_or_default());
        if !is_called && !(is_started && is_wanted(text, cursor, has_arrows)) {
            return listed(Vec::new());
        }

        let now = last.as_ref().map(|last| last.items()).unwrap_or_default();
        self.offer = last;
        self.send(text.clone(), false, cx);
        let at = text.offset_to_position(cursor);
        let complete = Command::Complete {
            path: self.path.to_string(),
            at: Spot {
                line: at.line,
                character: at.character,
            },
        };
        let answer = self
            .project
            .update(cx, |project, _| project.request(complete));
        let text = text.clone();
        let fresh = cx.spawn(async move |this, cx| {
            let items = match answer.await {
                Ok(Answer::Completions { items }) => items,
                _ => Vec::new(),
            };
            let offer = Offer {
                text,
                cursor,
                items,
            };
            let items = offer.items();
            this.update(cx, |this, _| this.offer = Some(offer))?;
            Ok(items)
        });
        if now.is_empty() {
            return cx.spawn(async move |_, _| fresh.await.map(CompletionResponse::Array));
        }

        self._refresh = cx.spawn(async move |this, cx| {
            if let Ok(items) = fresh.await {
                let _ = this.update(cx, |this, cx| this.refresh(items, cx));
            }
        });
        listed(now)
    }

    /// Show the answer in the place of the last one, unless the user is choosing from that already.
    fn refresh(&self, items: Vec<CompletionItem>, cx: &mut Context<Self>) {
        let Some(offer) = self.offer.as_ref().filter(|_| !self.is_choosing) else {
            return;
        };
        self.editor.update(cx, |editor, cx| {
            let menu = editor.completion_menu_state();
            let is_same = editor.cursor() == offer.cursor && *editor.text() == offer.text;
            if menu.open && is_same && menu.items != items {
                let start = menu.trigger_start_offset.unwrap_or(offer.cursor);
                let query = menu.query.clone();
                editor.present_completion_items(start, query, items, cx);
            }
        });
    }

    pub(super) fn is_offering(&self, cx: &App) -> bool {
        self.editor.read(cx).completion_menu_state().open
    }

    /// The user goes up or down, maybe in the list.
    pub fn choosing(&mut self, cx: &mut Context<Self>) {
        self.is_choosing = self.is_offering(cx);
    }

    /// Take the chosen item, as Enter does, or what is suggested. Returns whether there was one.
    pub fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_offering(cx) {
            return self.accept_suggestion(window, cx);
        }

        let enter = Box::new(Enter {
            secondary: false,
            shift: false,
        });
        self.editor.update(cx, |editor, cx| {
            editor.route_overlay_action(enter, window, cx)
        })
    }

    /// Enter begins a new line when the user has written the first item of the list already.
    pub fn before_enter(&self, cx: &mut Context<Self>) {
        if self.is_choosing || !self.is_offering(cx) {
            return;
        }

        self.editor.update(cx, |editor, cx| {
            let first = editor.completion_menu_state().items.first();
            if first.is_some_and(|item| is_written(item, editor.text())) {
                editor.dismiss_completion_overlay(cx);
            }
        });
    }
}

/// Whether what stands before the cursor can lead to a name.
fn is_wanted(text: &Rope, cursor: usize, has_arrows: bool) -> bool {
    let is_number = |word: &str| word.starts_with(|first: char| first.is_numeric());
    let word = word_at(text, cursor);
    if !word.is_empty() {
        return !is_number(&word);
    }

    let ends_with = |cursor: usize, end: &str| {
        let start = cursor.checked_sub(end.len());
        start.is_some_and(|start| text.bytes_at(start).take(end.len()).eq(end.bytes()))
    };
    if !ends_with(cursor, ".") {
        return ends_with(cursor, "::") || has_arrows && ends_with(cursor, "->");
    }
    // `1.` may become a number, and `..` is a range, but `a.0.` leads on.
    let before = word_at(text, cursor - 1);
    let is_part = ends_with(cursor - 1 - before.len(), ".");
    !(is_part && before.is_empty() || !is_part && is_number(&before))
}

fn word_at(text: &Rope, cursor: usize) -> String {
    let at = text.offset_to_position(cursor);
    let line = text.slice_line(at.line as usize).to_string();
    word_before(&line, at.character).to_owned()
}

impl Offer {
    /// The same names after the user has typed more of one, or less. `None` if it is another place.
    fn moved(mut self, text: &Rope, cursor: usize) -> Option<Self> {
        let words = [word_at(&self.text, self.cursor), word_at(text, cursor)];
        let [start, new_start] = [self.cursor - words[0].len(), cursor - words[1].len()];
        if start != new_start || self.text.len() + cursor != text.len() + self.cursor {
            return None;
        }

        let at = self.text.offset_to_position(self.cursor);
        let [before, now] = words.map(|word| word.chars().count() as u32);
        let shift = |spot: &mut Spot| {
            if spot.line == at.line && spot.character >= at.character {
                spot.character = spot.character + now - before;
            }
        };
        for item in &mut self.items {
            shift(&mut item.change.end);
            for change in &mut item.others {
                shift(&mut change.start);
                shift(&mut change.end);
            }
        }
        self.text = text.clone();
        self.cursor = cursor;
        Some(self)
    }

    /// What fits, for the editor. The server has put the items in order, and it stays among those
    /// that fit in the same way.
    fn items(&self) -> Vec<CompletionItem> {
        let typed = word_at(&self.text, self.cursor);
        let found = self.items.iter().filter_map(|item| {
            let (how, _) = fit(&typed, &item.name)?;
            Some((how, item))
        });
        let mut found: Vec<_> = found.collect();
        found.sort_by_key(|(how, _)| *how);
        let mut items: Vec<_> = found.into_iter().map(|(_, item)| shown(item)).collect();
        if matches!(&items[..], [item] if is_written(item, &self.text)) {
            items.clear();
        }
        items
    }
}

fn shown(item: &Completion) -> CompletionItem {
    let edit = |change: &TextChange| {
        let range = lsp_types::Range::new(position(change.start), position(change.end));
        TextEdit::new(range, change.text.clone())
    };
    let room = ROW_CHARS.saturating_sub(item.label.chars().count() + "  ".len());
    let detail = item.detail.as_ref().filter(|_| room >= DETAIL_CHARS);
    let detail = detail.map(|detail| {
        if detail.chars().count() <= room {
            return detail.clone();
        }
        let start = detail.chars().take(room - "...".len());
        start.chain("...".chars()).collect()
    });
    let documentation = item.documentation.as_ref().map(|text| {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            // Below the list the editor shows only what comes before the first `\n`. For Markdown
            // `\r` ends a line as well.
            value: text.replace('\n', "\r"),
        })
    });
    CompletionItem {
        label: item.label.clone(),
        detail,
        documentation,
        deprecated: Some(item.deprecated),
        text_edit: Some(CompletionTextEdit::Edit(edit(&item.change))),
        additional_text_edits: Some(item.others.iter().map(edit).collect()),
        ..CompletionItem::default()
    }
}

/// Whether the item changes nothing.
fn is_written(item: &CompletionItem, text: &Rope) -> bool {
    let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
        return false;
    };
    let [start, end] =
        [edit.range.start, edit.range.end].map(|place| text.position_to_offset(&place));
    let has_others = item.additional_text_edits.as_ref();
    has_others.is_none_or(Vec::is_empty) && text.slice(start..end) == *edit.new_text
}

/// The letters of the label that the user has typed. `query` may begin before the name.
fn matched(query: &str, item: &CompletionItem) -> Vec<Range<usize>> {
    let typed = word_before(query, u32::MAX);
    let found = fit(typed, &item.label);
    found.map(|(_, places)| places).unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const LINE: u32 = 1;

    fn spot(character: u32) -> Spot {
        Spot {
            line: LINE,
            character,
        }
    }

    fn change(start: Spot, end: Spot, text: &str) -> TextChange {
        TextChange {
            start,
            end,
            text: text.into(),
        }
    }

    /// For a name after "\n\u{e9}.", of which some letters are typed.
    fn offer(typed: &str, names: &[&str]) -> Offer {
        let end = spot(2 + typed.len() as u32);
        let items = names.iter().map(|name| Completion {
            label: format!("{name}(...)"),
            name: (*name).into(),
            detail: Some("fn(".repeat(20)),
            documentation: Some("a\n\nb".into()),
            deprecated: false,
            change: change(spot(2), end, name),
            others: vec![
                change(Spot::default(), Spot::default(), "use a;"),
                change(end, end, "!"),
            ],
        });
        Offer {
            items: items.collect(),
            text: Rope::from(format!("\n\u{e9}.{typed}\n").as_str()),
            cursor: 4 + typed.len(),
        }
    }

    fn labels(offer: &Offer) -> Vec<String> {
        offer.items().into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn a_list_follows_the_name_that_is_being_typed() {
        let names = ["spread", "pus", "push", "Put", "pop"];
        let text = |typed: &str| Rope::from(format!("\n\u{e9}.{typed}\n").as_str());
        let more = offer("p", &names).moved(&text("pu"), 6).unwrap();
        assert_eq!(labels(&more), ["pus(...)", "push(...)", "Put(...)"]);
        let push = &more.items()[1];
        let Some(CompletionTextEdit::Edit(edit)) = &push.text_edit else {
            panic!("no edit");
        };
        assert_eq!(
            (edit.range.start.character, edit.range.end.character),
            (2, 4)
        );
        // What is behind the name moves along, and what is above it stays.
        let others = push.additional_text_edits.as_ref().unwrap();
        let places = others.iter().map(|edit| edit.range.start);
        let places: Vec<_> = places.map(|place| (place.line, place.character)).collect();
        assert_eq!(places, [(0, 0), (1, 4)]);

        let less = more.moved(&text(""), 4).unwrap();
        assert_eq!(less.items().len(), names.len());
        assert_eq!(less.items[0].change.end, spot(2));

        // Another name, another line, and a text that has changed elsewhere.
        assert!(offer("p", &names).moved(&text("p.o"), 7).is_none());
        assert!(offer("p", &names).moved(&Rope::from("p"), 1).is_none());
        let elsewhere = Rope::from("\n\u{e9}.pu\nmore");
        assert!(offer("p", &names).moved(&elsewhere, 6).is_none());
    }

    #[test]
    fn a_list_opens_where_a_name_can_be() {
        let wanted = |text: &str| is_wanted(&Rope::from(text), text.len(), false);
        let arrow = |text: &str| is_wanted(&Rope::from(text), text.len(), true);
        assert!(arrow("a->") && !arrow("a>") && !wanted("a->"));
        for text in [
            "g", "\u{e9}.", "a::", "a.b", "f(x", ".", "x\n_", "a.0.", "b1.",
        ] {
            assert!(wanted(text), "{text}");
        }
        for text in ["", "1", "0x", "0..", "a:", "a ", "(", "a\n", "1.", "1.5"] {
            assert!(!wanted(text), "{text}");
        }
    }

    #[test]
    fn an_item_is_shown_in_the_room_that_there_is() {
        let item = &offer("pu", &["push"]).items()[0];
        assert_eq!(matched(".pu", item).first(), Some(&(0..2)));
        assert!(matched(".x", item).is_empty());
        let detail = item.detail.as_ref().unwrap();
        assert_eq!(item.label.len() + "  ".len() + detail.len(), ROW_CHARS);
        let long = &offer("pu", &["push".repeat(10).as_str()]).items()[0];
        assert_eq!(long.detail, None);
        let Some(Documentation::MarkupContent(text)) = &item.documentation else {
            panic!("no documentation");
        };
        assert_eq!(text.value, "a\r\rb");
    }

    #[test]
    fn enter_takes_nothing_that_is_written_already() {
        let written = |typed: &str, has_others: bool| {
            let mut offer = offer(typed, &["push"]);
            if !has_others {
                offer.items[0].others.clear();
            }
            is_written(&shown(&offer.items[0]), &offer.text)
        };
        assert!(written("push", false));
        assert!(!written("push", true) && !written("pus", false));

        // And a list of nothing else does not open.
        let mut offer = offer("push", &["push", "push_str"]);
        offer.items.iter_mut().for_each(|item| item.others.clear());
        assert_eq!(offer.items().len(), 2);
        offer.items.pop();
        assert!(offer.items().is_empty());
    }
}
