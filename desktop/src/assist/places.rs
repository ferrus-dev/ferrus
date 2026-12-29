//! Where the name at the cursor is defined and used, as the language server of its file says.

use super::{Assist, Names, position};
use crate::{project::ProjectEvent, ui};
use ferrus::bridge::{Answer, CodePlace, Command, Level, ServerState, Spot};
use gpui::{App, Context, Entity, SharedString, Task, Window, actions};
use gpui_component::{
    Rope, RopeExt,
    input::{DefinitionProvider, EditorState, Position, default_context_menu},
    native_menu::NativeMenu,
};
use std::rc::Rc;

actions!(ferrus_desktop, [GoToDefinition, FindUses]);

/// The editor wants an address for a definition, and gives it back when the user goes there. The
/// places themselves stay here.
const LINK: &str = "ferrus:definition";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Definitions,
    /// With the definition.
    Uses,
}

/// A place in a file, by the path of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: SharedString,
    pub at: Position,
}

/// What was found for a name.
pub struct Found {
    pub what: What,
    pub name: SharedString,
    /// Where it was asked about.
    pub from: Place,
    pub places: Vec<CodePlace>,
    /// There are more.
    pub cut: bool,
}

impl Found {
    /// The name was asked about at one of the places.
    fn is_at_place(&self) -> bool {
        let at = self.from.at;
        self.places.iter().any(|place| {
            *place.path == *self.from.path
                && position(place.start) <= at
                && at <= position(place.end)
        })
    }
}

/// An answer, and which text the name is.
type Asked = Result<(Found, Option<(Spot, Spot)>), String>;

impl DefinitionProvider for Names {
    /// The editor draws a link with this while the user holds the key for it.
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<lsp_types::LocationLink>>> {
        let assist = self.0.clone();
        // The editor is being updated, so what it has comes from here.
        let asked = assist.update(cx, |assist, cx| {
            assist.ask(What::Definitions, text, offset, cx)
        });
        let Ok(asked) = asked else {
            return Task::ready(Ok(Vec::new()));
        };
        cx.spawn(async move |cx| {
            let Ok((found, name)) = asked.await else {
                return Ok(Vec::new());
            };
            let at = found.from.at;
            let link = found.places.first().map(|_| -> anyhow::Result<_> {
                let nowhere = lsp_types::Range::default();
                Ok(lsp_types::LocationLink {
                    origin_selection_range: name.map(|(start, end)| lsp_types::Range {
                        start: position(start),
                        // The second half of its last character counts as the place after it, and
                        // a click there would miss the link.
                        end: position(end).max(Position::new(at.line, at.character + 1)),
                    }),
                    target_uri: LINK.parse()?,
                    target_range: nowhere,
                    target_selection_range: nowhere,
                })
            });
            assist.update(cx, |assist, _| assist.linked = Some(Rc::new(found)))?;
            Ok(link.transpose()?.into_iter().collect())
        })
    }
}

impl Assist {
    fn ask(
        &mut self,
        what: What,
        text: &Rope,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Asked> + use<> {
        self.send(text.clone(), false, cx);
        let at = text.offset_to_position(offset);
        let path = self.path.to_string();
        let spot = Spot {
            line: at.line,
            character: at.character,
        };
        let command = match what {
            What::Definitions => Command::FindDefinitions { path, at: spot },
            What::Uses => Command::FindUses { path, at: spot },
        };
        let name = name_at(text, at).into();
        let from = Place {
            path: self.path.clone(),
            at,
        };
        let answer = self
            .project
            .update(cx, |project, _| project.request(command));
        async move {
            let Answer::Places {
                name: range,
                places,
                cut,
            } = answer.await?
            else {
                return Err("ferrus did not say where the name is".into());
            };
            let found = Found {
                what,
                name,
                from,
                places,
                cut,
            };
            Ok((found, range))
        }
    }

    /// Find the name at the cursor.
    pub fn look(&mut self, what: What, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.editor.read(cx).cursor();
        self.look_at(what, cursor, window, cx);
    }

    fn look_at(&mut self, what: What, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        // It is off.
        if self.sent.is_empty() {
            return;
        }

        let text = self.editor.read(cx).text().clone();
        let answer = self.ask(what, &text, offset, cx);
        self.is_looking = true;
        self._look = cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_looking = false;
                match answer {
                    Ok((found, _)) => this.arrive(Rc::new(found), window, cx),
                    Err(error) => ui::complain(error, window, cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Go where the link leads that the editor draws.
    pub(super) fn follow_link(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(found) = self.linked.clone() {
            // The editor is being updated.
            cx.defer_in(window, move |this, window, cx| {
                this.arrive(found, window, cx);
            });
        }
    }

    fn arrive(&mut self, found: Rc<Found>, window: &mut Window, cx: &mut Context<Self>) {
        if found.places.is_empty() {
            let state = self.server(cx).map(|server| &server.state);
            let is_ready = matches!(state, Some(ServerState::Ready { .. }));
            let text = match is_ready {
                _ if found.name.is_empty() => "There is no name at the cursor".into(),
                true => format!("Nothing was found for \"{}\"", found.name),
                false => "The language server is still reading the project".into(),
            };
            return ui::notify(Level::Info, text, window, cx);
        }
        if found.what == What::Definitions && found.is_at_place() {
            // The user is there already, so the question is who uses it.
            let offset = self.text.position_to_offset(&found.from.at);
            return self.look_at(What::Uses, offset, window, cx);
        }
        self.project
            .update(cx, |_, cx| cx.emit(ProjectEvent::Found(found)));
    }
}

/// The name that this place is in or after. Empty when there is none.
fn name_at(text: &Rope, at: Position) -> String {
    let line = text.slice_line(at.line as usize).to_string();
    let line: Vec<_> = line.chars().collect();
    let at = (at.character as usize).min(line.len());
    let is_part = |character: &&char| character.is_alphanumeric() || **character == '_';
    let before = line[..at].iter().rev().take_while(is_part).count();
    let after = line[at..].iter().take_while(is_part).count();
    line[at - before..at + after].iter().collect()
}

/// The menu of the editor, with what its language server can do.
pub fn menu(
    menu: NativeMenu,
    assist: &Entity<Assist>,
    editor: &Entity<EditorState>,
    cx: &App,
) -> NativeMenu {
    let menu = match assist.read(cx).sent.is_empty() {
        true => menu,
        false => menu
            .menu("Go to Definition", Box::new(GoToDefinition))
            .menu("Find All Uses", Box::new(FindUses))
            .separator(),
    };
    // Its own first items are for code, and would be there twice.
    let capabilities = editor.read(cx).context_menu_capabilities();
    default_context_menu(menu, capabilities.code_editor(false))
}

/// The path of a library without the part that only says where all of them are.
pub fn shown_path(path: &str) -> &str {
    let after = |mark: &str| path.split_once(mark).map(|(_, rest)| rest);
    after("/rustlib/src/rust/library/")
        .or_else(|| Some(after("/registry/src/")?.split_once('/')?.1))
        .unwrap_or(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_from_each_of_its_places() {
        let text = Rope::from("a\n\u{e9}t\u{e9}_1.go(b)\n");
        let name = |line, character| name_at(&text, Position::new(line, character));
        for character in 0..=5 {
            assert_eq!(name(1, character), "\u{e9}t\u{e9}_1");
        }
        assert_eq!([name(1, 6), name(1, 8), name(1, 9)], ["go", "go", "b"]);
        assert_eq!([name(1, 50), name(0, 1), name(2, 0)], ["", "a", ""]);
    }

    #[test]
    fn a_name_knows_when_it_is_at_its_definition() {
        let spot = |character| Spot { line: 2, character };
        let place = |path: &str| CodePlace {
            path: path.into(),
            start: spot(3),
            end: spot(6),
            line: String::new(),
        };
        let is_there = |character, places: Vec<CodePlace>| {
            let found = Found {
                what: What::Definitions,
                name: "a".into(),
                from: Place {
                    path: "a.rs".into(),
                    at: Position::new(2, character),
                },
                places,
                cut: false,
            };
            found.is_at_place()
        };
        assert!(is_there(3, vec![place("a.rs")]) && is_there(6, vec![place("a.rs")]));
        assert!(!is_there(7, vec![place("a.rs")]) && !is_there(3, vec![place("b.rs")]));
    }

    #[test]
    fn a_library_is_shown_by_its_name() {
        let shown = [
            "/home/a/.cargo/registry/src/index.crates.io-1949/serde-1.0.1/src/lib.rs",
            "/home/a/.rustup/toolchains/stable/lib/rustlib/src/rust/library/core/src/str/mod.rs",
            "/home/a/other/src/lib.rs",
            "src/main.rs",
        ]
        .map(shown_path);
        let expected = [
            "serde-1.0.1/src/lib.rs",
            "core/src/str/mod.rs",
            "/home/a/other/src/lib.rs",
            "src/main.rs",
        ];
        assert_eq!(shown, expected);
    }
}
