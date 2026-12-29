//! Long texts that show their beginning until the user asks for the rest.

use crate::{theme::Colors, ui};
use gpui::{
    AnyElement, Context, Div, Pixels, SharedString, div, linear_color_stop, linear_gradient,
    prelude::*, px,
};
use gpui_component::{Icon, Sizable, text::TextView};
use gpui_kit_assets::IconName;
use std::collections::HashSet;

/// How much of a long text is shown at first.
const EXCERPT: f32 = 220.;
/// A text that is only a little longer is shown whole.
const SPARE: f32 = 60.;
const FADE: f32 = 56.;

/// Which texts of a page are open, and which are too long to show whole.
#[derive(Default)]
pub struct Folds {
    open: HashSet<SharedString>,
    long: HashSet<SharedString>,
}

/// A page that has such texts.
pub trait Foldable: Sized + 'static {
    fn folds(&mut self) -> &mut Folds;
}

impl Folds {
    pub fn is_open(&self, id: &str) -> bool {
        self.open.contains(id)
    }

    fn toggle(&mut self, id: &SharedString) {
        if !self.open.remove(id) {
            self.open.insert(id.clone());
        }
    }

    /// Learn how high a text is. Returns whether that changes what is shown.
    fn measure(&mut self, id: &SharedString, height: Pixels) -> bool {
        if height > px(EXCERPT + SPARE) {
            self.long.insert(id.clone())
        } else {
            self.long.remove(id)
        }
    }
}

/// A card with a title and a Markdown text.
pub fn card<V: Foldable>(
    id: &'static str,
    title: &'static str,
    text: impl Into<SharedString>,
    view: &mut V,
    cx: &mut Context<V>,
) -> AnyElement {
    let colors = cx.colors();
    let folds = view.folds();
    let (open, long) = (folds.is_open(id), folds.long.contains(id));
    let toggle = cx.listener(move |view: &mut V, _, _, cx| {
        view.folds().toggle(&id.into());
        cx.notify();
    });
    let head = div()
        .id(SharedString::from(format!("{id}-head")))
        .flex()
        .items_center()
        .justify_between()
        .child(ui::caption(title, cx))
        .when(long, |head| {
            head.cursor_pointer()
                .text_color(colors.dim)
                .hover(|head| head.text_color(colors.bright))
                .on_click(toggle)
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall(),
                )
        });
    ui::card(cx)
        .child(head)
        .child(text_of(id, text, view, cx))
        .into_any_element()
}

/// Only the text, in a card.
pub fn text_of<V: Foldable>(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    view: &mut V,
    cx: &mut Context<V>,
) -> Div {
    let id = id.into();
    let folds = view.folds();
    let (open, long) = (folds.is_open(&id), folds.long.contains(&id));
    let more = long.then(|| {
        let label = if open { "Show less" } else { "Read more..." };
        let id = id.clone();
        ui::small_button(SharedString::from(format!("{id}-more")), label).on_click(cx.listener(
            move |view: &mut V, _, _, cx| {
                view.folds().toggle(&id);
                cx.notify();
                cx.stop_propagation();
            },
        ))
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(excerpt(id, open, long, text.into(), cx))
        .children(more.map(|more| div().flex().child(more)))
}

fn excerpt<V: Foldable>(
    id: SharedString,
    open: bool,
    long: bool,
    text: SharedString,
    cx: &mut Context<V>,
) -> Div {
    let panel = cx.colors().panel;
    let view = cx.entity().downgrade();
    let measured = id.clone();
    div()
        .relative()
        .when(!open, |body| {
            body.max_h(px(if long { EXCERPT } else { EXCERPT + SPARE }))
                .overflow_hidden()
        })
        .on_children_prepainted(move |bounds, window, cx| {
            let Some(height) = bounds.first().map(|bounds| bounds.size.height) else {
                return;
            };
            let (view, id) = (view.clone(), measured.clone());
            // The page is being drawn, so it changes afterwards.
            window.defer(cx, move |_, cx| {
                let _ = view.update(cx, |view, cx| {
                    if view.folds().measure(&id, height) {
                        cx.notify();
                    }
                });
            });
        })
        .child(
            div()
                .flex_none()
                .child(TextView::markdown(id, text).selectable(true)),
        )
        .when(long && !open, |body| {
            body.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(FADE))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(panel.opacity(0.), 0.),
                        linear_color_stop(panel, 1.),
                    )),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_texts_fold_and_each_remembers_its_state() {
        let mut folds = Folds::default();
        let task = SharedString::from("task");
        assert!(!folds.measure(&task, px(EXCERPT + SPARE)));
        assert!(folds.measure(&task, px(EXCERPT + SPARE + 1.)));
        assert!(!folds.measure(&task, px(2_000.)));
        folds.toggle(&task);
        assert!(folds.is_open("task") && !folds.is_open("submission"));
        folds.toggle(&task);
        assert!(!folds.is_open("task"));
        // Another text took its place.
        assert!(folds.measure(&task, px(40.)));
    }
}
