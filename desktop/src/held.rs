//! Pages that may hold text of the user, so that leaving one does not lose it.

use gpui::{App, Entity, SharedString, Subscription};

pub trait Unsaved: 'static {
    /// Whether dropping the page would lose text of the user.
    fn has_unsaved_text(&self, cx: &App) -> bool;
}

type Page<V> = (SharedString, Entity<V>, Vec<Subscription>);

/// The page of one kind that is shown, and the others with text that is not saved.
pub struct Held<V> {
    shown: Option<Page<V>>,
    kept: Vec<Page<V>>,
}

impl<V> Default for Held<V> {
    fn default() -> Self {
        Self {
            shown: None,
            kept: Vec::new(),
        }
    }
}

impl<V: Unsaved> Held<V> {
    pub fn id(&self) -> Option<&SharedString> {
        self.shown.as_ref().map(|(id, ..)| id)
    }

    pub fn view(&self) -> Option<&Entity<V>> {
        self.shown.as_ref().map(|(_, view, _)| view)
    }

    /// Show this page, if it is still held.
    pub fn switch(&mut self, id: &str, cx: &App) -> Option<&Entity<V>> {
        if self.shown.as_ref().is_none_or(|(held, ..)| *held != id) {
            let left = self.shown.take();
            self.kept.extend(left.filter(|page| is_unsaved(page, cx)));
            let known = self.kept.iter().position(|(held, ..)| *held == id);
            self.shown = known.map(|at| self.kept.swap_remove(at));
        }
        self.view()
    }

    pub fn show(&mut self, id: String, view: Entity<V>, events: Vec<Subscription>) {
        self.shown = Some((id.into(), view, events));
    }

    /// The page starts from the top again, unless that loses something.
    pub fn renew(&mut self, cx: &App) {
        self.shown.take_if(|page| !is_unsaved(page, cx));
    }

    /// All that are held, on the screen or not.
    pub fn views(&self) -> impl Iterator<Item = &Entity<V>> {
        self.shown.iter().chain(&self.kept).map(|(_, view, _)| view)
    }

    /// The IDs of the pages with text that is not saved.
    pub fn unsaved<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a SharedString> {
        let pages = self.shown.iter().chain(&self.kept);
        pages.filter(|page| is_unsaved(page, cx)).map(|(id, ..)| id)
    }
}

fn is_unsaved<V: Unsaved>((_, view, _): &Page<V>, cx: &App) -> bool {
    view.read(cx).has_unsaved_text(cx)
}
