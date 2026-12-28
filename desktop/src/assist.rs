//! What a language server says about the text in an editor: the problems under the text, what is
//! known about the name under the pointer, and how the one at the cursor may go on. A model may suggest
//! more than a name.

mod completions;
pub mod places;
mod suggestions;
mod texts;

pub use texts::Texts;

use crate::{
    project::{Project, ProjectEvent},
    theme::Colors,
    ui,
};
use ferrus::bridge::{
    Answer, Command, Diagnostic, Hover, LanguageServer, ServerState, Severity, Spot,
};
use futures::future::{Either, select};
use gpui::{
    App, Context, Entity, HighlightStyle, SharedString, Subscription, Task, UnderlineStyle,
    WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    Rope, RopeExt, Theme,
    button::{Button, ButtonVariants},
    input::{
        EditorState, HoverProvider, InputEvent, OverviewRulerDecoration,
        OverviewRulerDecorationCollection, OverviewRulerLane, Position, TextDecoration,
        TextDecorationCollection,
    },
};
use std::{
    cmp::Reverse,
    collections::VecDeque,
    ops::Range,
    pin::pin,
    rc::Rc,
    sync::atomic::{AtomicI32, Ordering},
    time::Duration,
};

/// After a key the server gets the text, unless another key follows.
const REST: Duration = Duration::from_millis(200);
/// For what the server says about a name with a problem.
const PROBLEM_WAITS: Duration = Duration::from_millis(400);
/// What rust-analyzer calls a file that it cannot help with.
const UNLINKED: &str = "rust-analyzer unlinked-file";
const UNLINKED_WHY: &str = "No crate has this file, so there is no help for it. If it is behind a feature, turn on all features in Settings.";
/// Of texts the server may still speak about.
const KEPT: usize = 64;

pub struct Assist {
    project: Entity<Project>,
    editor: Entity<EditorState>,
    path: SharedString,
    /// The server that is on for this file, by its name.
    asked: Option<String>,
    /// The editor has the text of the file.
    is_loaded: bool,
    /// The texts the server got, the last one at the end. Empty while it is off.
    sent: VecDeque<(i32, Rope)>,
    /// No crate has the file, says the server.
    is_unlinked: bool,
    /// The problems, and where they are in `text`.
    problems: Vec<(Range<usize>, Diagnostic)>,
    text: Rope,
    underlines: TextDecorationCollection,
    /// On the scrollbar.
    marks: OverviewRulerDecorationCollection,
    /// Where the link leads that the editor draws.
    linked: Option<Rc<places::Found>>,
    is_looking: bool,
    /// The names for the cursor that the server gave last.
    offer: Option<completions::Offer>,
    /// The user has moved in the list of them.
    is_choosing: bool,
    /// The last change of the text took something away.
    is_deleting: bool,
    ahead: suggestions::Ahead,
    _refresh: Task<()>,
    _look: Task<()>,
    _send: Task<()>,
    _events: Vec<Subscription>,
}

/// Asks about a name in the text.
struct Names(WeakEntity<Assist>);

impl HoverProvider for Names {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<lsp_types::Hover>>> {
        // The editor is being updated, so what it has comes from here.
        let asked = self.0.update(cx, |assist, cx| {
            assist.send(text.clone(), false, cx);
            let at = text.offset_to_position(offset);
            let hover = Command::Hover {
                path: assist.path.to_string(),
                at: Spot {
                    line: at.line,
                    character: at.character,
                },
            };
            let answer = assist
                .project
                .update(cx, |project, _| project.request(hover));
            (assist.problems_at(offset), answer)
        });
        let Ok((problems, answer)) = asked else {
            return Task::ready(Ok(None));
        };
        cx.spawn(async move |cx| {
            let answer = pin!(answer);
            let answer = match problems.is_some() {
                // What is wrong is known already, and does not wait for long.
                true => match select(answer, cx.background_executor().timer(PROBLEM_WAITS)).await {
                    Either::Left((answer, _)) => answer.ok(),
                    Either::Right(_) => None,
                },
                false => answer.await.ok(),
            };
            let name = match answer {
                Some(Answer::Hover { hover }) => hover,
                _ => None,
            };
            Ok(together(problems, name))
        })
    }
}

/// One popover for what is wrong and for what the name is: two would cover each other.
fn together(
    problems: Option<(Range<Position>, String)>,
    name: Option<Hover>,
) -> Option<lsp_types::Hover> {
    let place = |(start, end)| position(start)..position(end);
    let range = name.as_ref().and_then(|name| name.range).map(place);
    let range = range.or(problems.as_ref().map(|(range, _)| range.clone()));
    let texts = problems
        .map(|(_, text)| text)
        .into_iter()
        .chain(name.map(|name| name.text));
    let texts: Vec<_> = texts.collect();
    let markdown = lsp_types::MarkupContent {
        kind: lsp_types::MarkupKind::Markdown,
        value: texts.join("\n\n---\n\n"),
    };
    (!texts.is_empty()).then(|| lsp_types::Hover {
        contents: lsp_types::HoverContents::Markup(markdown),
        range: range.map(|range| lsp_types::Range {
            start: range.start,
            end: range.end,
        }),
    })
}

impl Assist {
    pub fn new(
        project: Entity<Project>,
        editor: Entity<EditorState>,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _events = vec![
            cx.observe(&project, |this, _, cx| this.follow_server(cx)),
            cx.subscribe(&project, |this, _, event, cx| match event {
                ProjectEvent::Diagnostics {
                    path,
                    version,
                    items,
                } if *this.path == *path => this.receive(*version, items, cx),
                ProjectEvent::TextLeft(path) if *this.path == *path => {
                    this.send(this.text.clone(), false, cx);
                }
                _ => {}
            }),
            cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.edited(cx),
                InputEvent::PressEnter {
                    secondary: false, ..
                } => this.nudge(window, cx),
                _ => {}
            }),
            cx.observe(&editor, |this, editor, cx| {
                let editor = editor.read(cx);
                let (text, cursor) = (editor.text().clone(), editor.cursor());
                this.follow_cursor(&text, cursor);
            }),
            cx.on_release(|this, cx| this.leave(true, cx)),
            cx.observe_global::<Theme>(|this, cx| this.show(cx)),
        ];
        let (underlines, marks) = editor.update(cx, |editor, cx| {
            (
                editor.create_decorations_collection(Vec::new(), cx),
                editor.create_overview_ruler_decorations_collection(Vec::new(), cx),
            )
        });
        Self {
            project,
            editor,
            path,
            asked: None,
            is_loaded: false,
            sent: VecDeque::new(),
            is_unlinked: false,
            problems: Vec::new(),
            text: Rope::new(),
            underlines,
            marks,
            linked: None,
            is_looking: false,
            offer: None,
            is_choosing: false,
            is_deleting: false,
            ahead: suggestions::Ahead::default(),
            _refresh: Task::ready(()),
            _look: Task::ready(()),
            _send: Task::ready(()),
            _events,
        }
    }

    /// The server for this file, on or off.
    fn server<'a>(&self, cx: &'a App) -> Option<&'a LanguageServer> {
        let project = self.project.read(cx);
        let state = project.state.as_ref();
        let state = state.filter(|_| project.failure.is_none())?;
        LanguageServer::of(&self.path, &state.language_servers)
    }

    fn follow_server(&mut self, cx: &mut Context<Self>) {
        self.follow_suggestions(cx);
        let server = self.server(cx).filter(|server| server.choice.enabled);
        let server = server.map(|server| server.name.clone());
        if server != self.asked {
            // The last one may still be there for other files.
            self.leave(server.is_some(), cx);
            self.asked = server;
            self.stop(cx);
        }
        if self.asked.is_some() && self.is_loaded && self.sent.is_empty() {
            self.start(cx);
        }
        cx.notify();
    }

    /// Forget what the server said.
    fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.sent.is_empty() {
            self.sent.clear();
            self.problems.clear();
            self.is_unlinked = false;
            self.show(cx);
            self.linked = None;
            self.is_looking = false;
            self._look = Task::ready(());
            self.offer = None;
            self._refresh = Task::ready(());
            self.editor.update(cx, |editor, _| {
                let lsp = editor.lsp_mut();
                lsp.hover_provider = None;
                lsp.definition_provider = None;
            });
            self.provide(cx);
        }
    }

    /// The server and the model for suggestions share a place in the editor.
    fn provide(&self, cx: &mut Context<Self>) {
        let is_wanted = !self.sent.is_empty() || self.has_suggestions();
        let names = is_wanted.then(|| Rc::new(Names(cx.entity().downgrade())));
        self.editor.update(cx, |editor, _| {
            let lsp = editor.lsp_mut();
            match names {
                Some(names) => completions::set_up(lsp, names),
                None => lsp.completion_provider = None,
            }
        });
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let names = Rc::new(Names(cx.entity().downgrade()));
        let assist = cx.entity().downgrade();
        let text = self.editor.update(cx, |editor, _| {
            let lsp = editor.lsp_mut();
            lsp.hover_provider = Some(names.clone());
            lsp.definition_provider = Some(names);
            lsp.show_document = Some(Rc::new(move |_, window, cx| {
                let follow = |assist: &mut Self, cx: &mut Context<Self>| {
                    assist.follow_link(window, cx);
                };
                assist.update(cx, follow).is_ok()
            }));
            editor.text().clone()
        });
        self.text = text.clone();
        let version = self.sending(text.clone());
        self.provide(cx);
        self.project
            .update(cx, |project, _| project.texts.open(&self.path, version));
        let open = Command::OpenDocument {
            path: self.path.to_string(),
            version,
            text: text.to_string(),
        };
        self.order(open, cx);
    }

    /// The editor has what is in the file now: it was read, or saved.
    pub fn loaded(&mut self, cx: &mut Context<Self>) {
        self.is_loaded = true;
        if self.sent.is_empty() {
            return self.follow_server(cx);
        }

        self.follow_text(cx);
        let text = self.text.clone();
        self.send(text, true, cx);
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        if self.sent.is_empty() {
            return;
        }

        self.follow_text(cx);
        self._send = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| {
                let text = this.text.clone();
                this.send(text, false, cx);
            });
        });
    }

    fn send(&mut self, text: Rope, saved: bool, cx: &mut Context<Self>) {
        // Empty while the server is off. Another editor with this file may have sent its text since.
        let texts = &self.project.read(cx).texts;
        let is_new = self
            .sent
            .back()
            .is_some_and(|(version, last)| *last != text || !texts.has(&self.path, *version));
        if !is_new && (!saved || self.sent.is_empty()) {
            return;
        }

        let version = self.sending(text.clone());
        self.project
            .update(cx, |project, _| project.texts.send(&self.path, version));
        let change = Command::ChangeDocument {
            path: self.path.to_string(),
            version,
            text: text.to_string(),
            saved,
        };
        self.order(change, cx);
    }

    fn sending(&mut self, text: Rope) -> i32 {
        // Another editor may show the same file.
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let version = NEXT.fetch_add(1, Ordering::Relaxed);
        self.sent.push_back((version, text));
        if self.sent.len() > KEPT {
            self.sent.pop_front();
        }
        version
    }

    fn order(&self, command: Command, cx: &mut Context<Self>) {
        self.project
            .update(cx, |project, cx| project.order(command, cx));
    }

    /// The editor closes, or its server is another one now. `tell` is false when there is none to tell.
    fn leave(&mut self, tell: bool, cx: &mut App) {
        if self.sent.is_empty() {
            return;
        }

        let path = self.path.to_string();
        self.project.update(cx, |project, cx| {
            let is_last = project.texts.close(&path);
            match (tell, is_last) {
                (true, true) => project.order(Command::CloseDocument { path }, cx),
                (true, false) => cx.emit(ProjectEvent::TextLeft(path)),
                (false, _) => {}
            }
        });
    }

    /// The server says nothing about problems that only moved, so they move with the text here.
    fn follow_text(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text().clone();
        self.problems = moved(&self.problems, &self.text, &text);
        self.text = text;
        self.show(cx);
    }

    fn receive(&mut self, version: i32, items: &[Diagnostic], cx: &mut Context<Self>) {
        let mut sent = self.sent.iter();
        // Otherwise it is about the text in another editor.
        let Some((_, about)) = sent.find(|(sent, _)| *sent == version) else {
            return;
        };
        let is_unlinked = |item: &&Diagnostic| item.source.as_deref() == Some(UNLINKED);
        self.is_unlinked = items.iter().any(|item| is_unlinked(&item));
        let items = items
            .iter()
            .filter(|item| !is_unlinked(item))
            .map(|item| (visible(about, item), item.clone()));
        let items: Vec<_> = items.collect();
        self.problems = moved(&items, about, &self.text);
        self.show(cx);
        cx.notify();
    }

    fn show(&self, cx: &mut Context<Self>) {
        let colors = cx.colors();
        let color = |severity| match severity {
            Severity::Error => colors.danger,
            Severity::Warning => colors.amber,
            Severity::Info | Severity::Hint => colors.dim,
        };
        // The last one drawn is seen, so the worst come last.
        let mut problems: Vec<_> = self.problems.iter().collect();
        problems.sort_by_key(|(_, item)| Reverse(item.severity));
        let underlines = problems.into_iter().map(|(range, item)| {
            let underline = UnderlineStyle {
                color: Some(color(item.severity)),
                thickness: px(1.),
                wavy: true,
            };
            let style = HighlightStyle {
                // Text that does nothing is pale, and a line under it only when it matters.
                underline: (!item.unnecessary || item.severity <= Severity::Warning)
                    .then_some(underline),
                fade_out: item.unnecessary.then_some(0.4),
                ..HighlightStyle::default()
            };
            TextDecoration::new(range.clone(), style)
        });
        self.underlines.set(underlines.collect(), cx);
        let severe = self.problems.iter();
        let severe = severe.filter(|(_, item)| item.severity <= Severity::Warning);
        let marks = severe.map(|(range, item)| {
            OverviewRulerDecoration::new(range.clone())
                .with_lane(OverviewRulerLane::Right)
                .with_color(color(item.severity))
        });
        self.marks.set(marks.collect(), cx);
    }

    /// What is wrong at this place, the worst first, and where.
    fn problems_at(&self, offset: usize) -> Option<(Range<Position>, String)> {
        let problems = self.problems.iter();
        let mut here: Vec<_> = problems
            .filter(|(range, _)| range.contains(&offset))
            .collect();
        here.sort_by_key(|(range, item)| (item.severity, range.len()));
        let (range, _) = here.first()?;
        let range =
            self.text.offset_to_position(range.start)..self.text.offset_to_position(range.end);
        let texts: Vec<_> = here.iter().map(|(_, item)| prose(item)).collect();
        Some((range, texts.join("\n\n")))
    }

    fn count(&self, severity: Severity) -> usize {
        let problems = self.problems.iter();
        problems
            .filter(|(_, item)| item.severity == severity)
            .count()
    }

    /// Go to the next error, or to the next warning when there is none, around the end of the text.
    fn next_problem(&self, window: &mut Window, cx: &mut Context<Self>) {
        let severity = match self.count(Severity::Error) {
            0 => Severity::Warning,
            _ => Severity::Error,
        };
        let cursor = self.editor.read(cx).cursor();
        let problems = self.problems.iter();
        let starts = problems
            .filter(|(_, item)| item.severity == severity)
            .map(|(range, _)| range.start);
        let starts: Vec<_> = starts.collect();
        let after = starts.iter().find(|start| **start > cursor);
        if let Some(start) = after.or(starts.first()) {
            let at = self.text.offset_to_position(*start);
            self.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(at, window, cx);
                editor.focus(window, cx);
            });
        }
    }

    fn set_up(&self, cx: &mut Context<Self>) {
        self.project
            .update(cx, |_, cx| cx.emit(ProjectEvent::OpenLanguageServers));
    }
}

pub fn position(spot: Spot) -> Position {
    Position::new(spot.line, spot.character)
}

/// Where a problem is, with at least one character to draw a line under.
fn visible(text: &Rope, item: &Diagnostic) -> Range<usize> {
    let start = text.position_to_offset(&position(item.start));
    let end = text.position_to_offset(&position(item.end)).max(start);
    if start < end {
        return start..end;
    }

    let next = Position::new(item.start.line, item.start.character + 1);
    let next = text.position_to_offset(&next);
    // Nothing follows at the end of a line.
    let has_next = next > start && text.char_at(start).is_some_and(|next| next != '\n');
    if has_next || item.start.character == 0 {
        return start..next;
    }
    let before = Position::new(item.start.line, item.start.character - 1);
    text.position_to_offset(&before)..start
}

/// The problems in a text that was made of another one by replacing a part of it. Those that the part
/// cuts are gone.
fn moved(
    problems: &[(Range<usize>, Diagnostic)],
    old: &Rope,
    new: &Rope,
) -> Vec<(Range<usize>, Diagnostic)> {
    if problems.is_empty() {
        return Vec::new();
    }

    let shorter = old.len().min(new.len());
    let same = |(a, b): &(u8, u8)| a == b;
    let start = old.bytes().zip(new.bytes()).take_while(same).count();
    let after = backwards(old).zip(backwards(new)).take_while(same).count();
    let after = after.min(shorter - start);
    let end = old.len() - after;
    let shifted = |at: usize| at + new.len() - old.len();
    let problems = problems.iter().filter_map(|(range, item)| {
        let range = if range.end <= start {
            range.clone()
        } else if range.start >= end {
            shifted(range.start)..shifted(range.end)
        } else if range.start <= start && range.end >= end {
            range.start..shifted(range.end)
        } else {
            return None;
        };
        (!range.is_empty()).then(|| (range, item.clone()))
    });
    problems.collect()
}

fn backwards(text: &Rope) -> impl Iterator<Item = u8> {
    let mut bytes = text.bytes_at(text.len());
    std::iter::from_fn(move || bytes.prev())
}

/// A message as Markdown that shows each of its characters, under what kind it is and who says it.
fn prose(item: &Diagnostic) -> String {
    let kind = match item.severity {
        Severity::Error => "Error",
        Severity::Warning => "Warning",
        Severity::Info | Severity::Hint => "Hint",
    };
    let source = item.source.iter().map(|source| format!(" `{source}`"));
    let mut text = format!("**{kind}**{}  \n", source.collect::<String>());
    let mut is_code = false;
    for character in item.message.trim().chars() {
        match character {
            '`' => is_code = !is_code,
            '\n' => {
                // A line break alone is only a space.
                text.push_str(if is_code { "\n" } else { "  \n" });
                continue;
            }
            '\\' | '*' | '_' | '<' | '>' | '[' | ']' | '#' | '~' | '|' | '&' if !is_code => {
                text.push('\\');
            }
            _ => {}
        }
        text.push(character);
    }
    text
}

impl Render for Assist {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let line = div().flex().flex_none().items_center().gap_2();
        let line = line.children(self.suggestion_status(cx));
        let Some(server) = self.server(cx).cloned().filter(|_| self.is_loaded) else {
            return line;
        };
        let to_settings = |id: &'static str, label: SharedString, cx: &mut Context<Self>| {
            ui::small_button(id, label)
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.set_up(cx)))
        };
        if !server.choice.enabled {
            let tooltip = format!("Turn on {} in the settings of the project", server.name);
            return line.child(
                to_settings("set-up-code", "Show errors and hints...".into(), cx).tooltip(tooltip),
            );
        }

        let name = &server.name;
        let status = match &server.state {
            ServerState::Failed { reason } => {
                let label = SharedString::from(format!("{name} stopped"));
                return line.child(
                    to_settings("code-failed", label, cx)
                        .text_color(colors.danger)
                        .tooltip(reason.clone()),
                );
            }
            ServerState::Starting => Some(format!("{name} starts")),
            ServerState::Busy { with } => Some(format!("{name}: {with}")),
            ServerState::Idle | ServerState::Ready { .. } => None,
        };
        let status = match self.is_looking {
            true => Some("Looking...".into()),
            false => status,
        };
        let problem = match &server.state {
            ServerState::Ready {
                problem: Some(problem),
            } => Some(
                to_settings("code-problem", format!("{name} has a problem").into(), cx)
                    .text_color(colors.amber)
                    .tooltip(problem.clone()),
            ),
            // While it reads the project it says so of every file.
            ServerState::Ready { problem: None } if self.is_unlinked => Some(
                to_settings("code-unlinked", "Not in any crate".into(), cx)
                    .text_color(colors.dim)
                    .tooltip(UNLINKED_WHY),
            ),
            _ => None,
        };
        let (errors, warnings) = (self.count(Severity::Error), self.count(Severity::Warning));
        let count = |count: usize, one: &str| {
            let end = if count == 1 { "" } else { "s" };
            (count > 0).then(|| format!("{count} {one}{end}"))
        };
        let counts = [count(errors, "error"), count(warnings, "warning")];
        let counts: Vec<_> = counts.into_iter().flatten().collect();
        let counts = (!counts.is_empty()).then(|| {
            let color = if errors > 0 {
                colors.danger
            } else {
                colors.amber
            };
            Button::new("next-problem")
                .label(counts.join(", "))
                .ghost()
                .text_size(px(12.5))
                .text_color(color)
                .tooltip("Go to the next one")
                .on_click(cx.listener(|this, _, window, cx| this.next_problem(window, cx)))
        });
        line.children(status.map(|status| ui::hint(status, cx)))
            .children(problem)
            .children(counts)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn problem(message: &str) -> Diagnostic {
        Diagnostic {
            start: Spot::default(),
            end: Spot::default(),
            severity: Severity::Error,
            message: message.into(),
            source: None,
            unnecessary: false,
        }
    }

    /// The words of `old` that are still marked after it became `new`.
    fn marked(old: &str, words: &[&str], new: &str) -> Vec<String> {
        let problems: Vec<_> = words
            .iter()
            .map(|word| {
                let start = old.find(word).unwrap();
                (start..start + word.len(), problem(word))
            })
            .collect();
        moved(&problems, &Rope::from(old), &Rope::from(new))
            .into_iter()
            .map(|(range, _)| new[range].to_owned())
            .collect()
    }

    #[test]
    fn problems_move_with_their_text() {
        let old = "let a = bad;\nlet \u{e9} = worse;\n";
        let both = ["bad", "worse"];
        assert_eq!(marked(old, &both, old), both);
        let above = format!("// new\n{old}");
        assert_eq!(marked(old, &both, &above), both);
        let between = old.replace(";\nlet", ";\n\nlet");
        assert_eq!(marked(old, &both, &between), both);
        // The name is still being written.
        let longer = old.replace("bad", "baad");
        assert_eq!(marked(old, &both, &longer), ["baad", "worse"]);
        let without = old.replace("a = bad;\n", "");
        assert_eq!(marked(old, &both, &without), ["worse"]);
        assert!(marked(old, &both, "").is_empty());
        // Of repeated text any part may be the new one.
        assert_eq!(marked("aa b", &["b"], "aaa b"), ["b"]);
    }

    #[test]
    fn a_problem_between_two_characters_can_be_seen() {
        let text = Rope::from("a\u{e9};\n\nx");
        let at = |line, character| {
            let spot = Spot { line, character };
            let item = Diagnostic {
                start: spot,
                end: spot,
                ..problem("")
            };
            visible(&text, &item)
        };
        assert_eq!(at(0, 0), 0..1);
        assert_eq!(at(0, 1), 1..3);
        assert_eq!(at(0, 3), 3..4);
        assert_eq!(at(2, 1), 6..7);
    }

    #[test]
    fn a_message_is_shown_as_it_is() {
        let mut item = problem("expected `Vec<u8>`, found Vec<_>\nnote: *a*");
        item.source = Some("rustc E0308".into());
        assert_eq!(
            prose(&item),
            "**Error** `rustc E0308`  \nexpected `Vec<u8>`, found Vec\\<\\_\\>  \nnote: \\*a\\*"
        );
    }

    #[test]
    fn a_problem_and_a_name_share_a_popover() {
        let spot = |character| Spot { line: 0, character };
        let name = || Hover {
            text: "name".into(),
            range: Some((spot(1), spot(2))),
        };
        let wrong = || (Position::new(0, 5)..Position::new(0, 9), "wrong".to_owned());
        let shown = |problems, name| {
            let hover = together(problems, name)?;
            let lsp_types::HoverContents::Markup(text) = hover.contents else {
                panic!("not Markdown");
            };
            Some((text.value, hover.range?.start.character))
        };
        let both = "wrong\n\n---\n\nname".to_owned();
        assert_eq!(shown(Some(wrong()), Some(name())), Some((both, 1)));
        assert_eq!(shown(Some(wrong()), None), Some(("wrong".into(), 5)));
        assert_eq!(shown(None, Some(name())), Some(("name".into(), 1)));
        assert!(together(None, None).is_none());
    }
}
