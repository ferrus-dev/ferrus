//! The places where a name is used, below the file that is open.

use crate::{
    assist::places::{Found, What, shown_path},
    theme::Colors,
    ui,
};
use gpui::{
    Context, EventEmitter, FontWeight, HighlightStyle, SharedString, StyledText, Window, div,
    prelude::*, px, uniform_list,
};
use gpui_component::{ActiveTheme, button::ButtonVariants};
use std::{ops::Range, rc::Rc};

const HEIGHT: f32 = 210.;
const ROW: f32 = 22.;

pub struct FoundList {
    found: Rc<Found>,
    rows: Vec<Row>,
    /// The place that was opened last.
    chosen: Option<usize>,
}

/// The rows are of one height, so that only those on the screen are drawn.
enum Row {
    File { path: SharedString, count: usize },
    Place(usize),
}

pub enum FoundEvent {
    /// Go to this one of the places.
    Open(usize),
    Close,
}

impl EventEmitter<FoundEvent> for FoundList {}

impl FoundList {
    pub fn new(found: Rc<Found>) -> Self {
        let mut rows = Vec::new();
        for (index, place) in found.places.iter().enumerate() {
            let is_new = index == 0 || found.places[index - 1].path != place.path;
            if is_new {
                let same = found.places[index..].iter();
                rows.push(Row::File {
                    path: shown_path(&place.path).to_owned().into(),
                    count: same.take_while(|next| next.path == place.path).count(),
                });
            }
            rows.push(Row::Place(index));
        }
        Self {
            found,
            rows,
            chosen: None,
        }
    }

    fn title(&self) -> String {
        let count = self.found.places.len();
        let places = match (self.found.cut, count) {
            (true, _) => format!("more than {count} places"),
            (false, 1) => "1 place".into(),
            (false, _) => format!("{count} places"),
        };
        match self.found.what {
            What::Definitions => format!("is defined in {places}"),
            What::Uses => format!("is in {places}"),
        }
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = cx.colors();
        let line = div()
            .id(index)
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .h(px(ROW))
            .px(px(12.));
        Some(match self.rows.get(index)? {
            Row::File { path, count } => line
                .child(ui::mono(path.clone(), cx).truncate().text_color(colors.dim))
                .child(ui::badge(count.to_string(), colors.dim, cx)),
            Row::Place(at) => {
                let (at, place) = (*at, self.found.places.get(*at)?);
                let (text, name) = trimmed(
                    &place.line,
                    place.start.character as usize,
                    (place.end.line == place.start.line).then_some(place.end.character as usize),
                );
                let strong = HighlightStyle {
                    color: Some(colors.accent),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..HighlightStyle::default()
                };
                let marks = (!name.is_empty()).then_some((name, strong));
                line.cursor_pointer()
                    .hover(|row| row.bg(colors.hover))
                    .when(self.chosen == Some(at), |row| row.bg(colors.hover))
                    .child(
                        ui::mono((place.start.line + 1).to_string(), cx)
                            .flex_none()
                            .w(px(44.))
                            .text_right()
                            .text_color(colors.dim),
                    )
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(12.))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(StyledText::new(text).with_highlights(marks)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chosen = Some(at);
                        cx.emit(FoundEvent::Open(at));
                        cx.notify();
                    }))
            }
        })
    }
}

/// A line without the space around it, and where the name is in it. The name is given in
/// characters, and without an end it goes on in the next line.
fn trimmed(line: &str, start: usize, end: Option<usize>) -> (String, Range<usize>) {
    let text = line.trim();
    let cut = line.len() - line.trim_start().len();
    let byte = |character: usize| {
        let at = line.char_indices().nth(character).map(|(at, _)| at);
        at.unwrap_or(line.len()).saturating_sub(cut).min(text.len())
    };
    let start = byte(start);
    let end = end.map_or(text.len(), byte);
    (text.to_owned(), start..end.max(start))
}

impl Render for FoundList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let rows = cx.processor(|this, range: Range<usize>, _, cx| {
            range
                .filter_map(|index| this.row(index, cx))
                .collect::<Vec<_>>()
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .w_full()
            .h(px(HEIGHT))
            .border_t_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(34.))
                    .px(px(12.))
                    .child(ui::mono(self.found.name.clone(), cx).text_color(colors.bright))
                    .child(ui::hint(self.title(), cx).flex_1())
                    .child(
                        ui::small_button("close-found", "Close")
                            .ghost()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FoundEvent::Close))),
                    ),
            )
            .child(
                uniform_list("found", self.rows.len(), rows)
                    .flex_1()
                    .min_h_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assist::places::Place;
    use ferrus::bridge::{CodePlace, Spot};
    use gpui_component::input::Position;

    #[test]
    fn a_line_is_shown_from_its_first_word() {
        let marked = |line: &str, start, end| {
            let (text, name) = trimmed(line, start, end);
            (text.clone(), text[name].to_owned())
        };
        let both = |text: &str, name: &str| (text.to_owned(), name.to_owned());
        let line = "    let \u{e9} = go(\u{1f600}); ";
        let shown = "let \u{e9} = go(\u{1f600});";
        assert_eq!(marked(line, 12, Some(14)), both(shown, "go"));
        assert_eq!(marked(line, 12, None), both(shown, "go(\u{1f600});"));
        // The file may have changed since.
        assert_eq!(marked("a", 5, Some(9)), both("a", ""));
        assert_eq!(marked("  a", 0, Some(1)), both("a", ""));
        assert_eq!(marked("", 0, Some(0)), both("", ""));
    }

    #[test]
    fn places_stand_below_their_files() {
        let place = |path: &str, line| CodePlace {
            path: path.into(),
            start: Spot { line, character: 0 },
            end: Spot { line, character: 1 },
            line: "a".into(),
        };
        let list = FoundList::new(Rc::new(Found {
            what: What::Uses,
            name: "a".into(),
            from: Place {
                path: "a.rs".into(),
                at: Position::default(),
            },
            places: vec![place("a.rs", 1), place("a.rs", 2), place("b.rs", 1)],
            cut: false,
        }));
        let rows = list.rows.iter().map(|row| match row {
            Row::File { path, count } => format!("{path} {count}"),
            Row::Place(at) => at.to_string(),
        });
        let rows: Vec<_> = rows.collect();
        assert_eq!(rows, ["a.rs 2", "0", "1", "b.rs 1", "2"]);
        assert_eq!(list.title(), "is in 3 places");
    }
}
