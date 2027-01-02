//! The files of the project: their tree, and those that are read, edited, and commented on.

use crate::{
    assist::{
        places::{Found, Place, What},
        position,
    },
    comments::Comments,
    edit::{EditFile, Edited},
    found::{FoundEvent, FoundList},
    history::Stay,
    project::{Project, ask},
    theme::Colors,
    ui,
};
use ferrus::bridge::{Answer, Command, Level, Subject, is_outside};
use gpui::{
    App, Context, Entity, Focusable, PromptLevel, ScrollStrategy, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, Placement, Sizable,
    diff::DiffFile,
    dock::DockEvent,
    input::{Input, InputEvent, InputState, Position},
    list::ListItem,
    tree::{TreeEvent, TreeItem, TreeState, tree},
};
use gpui_kit_assets::IconName;
use std::{
    collections::{BTreeMap, HashSet},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

mod tabs;

use tabs::{Tab, TabEvent, Tabs};

const TREE_WIDTH: f32 = 270.;
const INDENT: f32 = 14.;
/// Names that match are listed, not searched further.
const MATCHES: usize = 200;
/// More than the history of the window has places.
const STAYS: usize = 200;

pub struct Files {
    project: Entity<Project>,
    pub comments: Entity<Comments>,
    tree: Entity<TreeState>,
    search: Entity<InputState>,
    /// The paths of all files. `None` until they are read.
    paths: Option<Vec<String>>,
    cut: bool,
    problem: Option<SharedString>,
    /// The folders that are open in the tree.
    expanded: HashSet<SharedString>,
    tabs: Tabs,
    /// The file that the user is in. Others can be on the screen beside it.
    current: Option<Entity<Tab>>,
    /// Those that are closed once they are saved.
    closing: HashSet<SharedString>,
    /// The number of the stay in the file that is open, see [`Stay`].
    number: u64,
    /// Where the cursor was at the end of each stay.
    left: BTreeMap<u64, Position>,
    /// The places of a name, below the file.
    found: Option<(Entity<FoundList>, Subscription)>,
    /// How it was when the files were read.
    seen: Work,
    _events: Vec<Subscription>,
}

/// What changes files: another commit, and the tasks with how far they are.
type Work = (Option<String>, Vec<(String, String)>);

impl Files {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let comments = cx.new(|cx| Comments::new(project.clone(), Subject::Files, cx));
        let tree = cx.new(|cx| TreeState::new(cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file"));
        let tabs = Tabs::new(window, cx);
        let _events = vec![
            cx.subscribe_in(&tabs.area, window, |this, _, event, window, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.settle(window, cx);
                }
            }),
            cx.observe(&comments, |_, _, cx| cx.notify()),
            cx.observe_in(&project, window, |this, _, window, cx| {
                if this.paths.is_some() && this.work(cx) != this.seen {
                    this.refresh(window, cx);
                }
            }),
            cx.subscribe(&tree, |this, _, event, _| {
                match event {
                    TreeEvent::Expanded(id) => this.expanded.insert(id.clone()),
                    TreeEvent::Collapsed(id) => this.expanded.remove(id),
                };
            }),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.list(cx);
                }
            }),
        ];
        Self {
            project,
            comments,
            tree,
            search,
            paths: None,
            cut: false,
            problem: None,
            expanded: HashSet::new(),
            tabs,
            current: None,
            closing: HashSet::new(),
            number: 0,
            left: BTreeMap::new(),
            found: None,
            seen: Work::default(),
            _events,
        }
    }

    /// The file that the user is in, for the history.
    pub fn stay(&self, cx: &App) -> Option<Stay> {
        Some(Stay {
            path: self.path(cx)?.to_string(),
            number: self.number,
        })
    }

    fn path<'a>(&self, cx: &'a App) -> Option<&'a SharedString> {
        Some(self.current.as_ref()?.read(cx).path())
    }

    /// Open the file of the history again, where the user was in it.
    pub fn return_to(&mut self, stay: &Stay, window: &mut Window, cx: &mut Context<Self>) {
        if self.stay(cx).as_ref() != Some(stay) {
            self.leave(cx);
            self.number = stay.number;
            let at = self.left.get(&stay.number).copied();
            self.show(&stay.path, at, window, cx);
        }
    }

    /// Go to a place, in this file or in another one.
    pub fn go_to(&mut self, path: &str, at: Position, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(cx);
        self.number = next_stay();
        self.show(path, Some(at), window, cx);
    }

    /// Remember where the user was, for the way back.
    fn leave(&mut self, cx: &App) {
        if let Some(tab) = &self.current {
            let at = tab.read(cx).file.read(cx).cursor(cx);
            self.left.insert(self.number, at);
            if self.left.len() > STAYS {
                self.left.pop_first();
            }
        }
    }

    /// Go to the one definition of a name, or list the places where it is.
    pub fn arrive(&mut self, found: &Rc<Found>, window: &mut Window, cx: &mut Context<Self>) {
        let Place { path, at } = &found.from;
        if let Some(tab) = self.tabs.find(path, cx).cloned() {
            self.enter(&tab, cx);
            // A click on a link does not move the cursor to it.
            let file = tab.read(cx).file.clone();
            file.update(cx, |file, cx| file.go_to(*at, window, cx));
        }
        if let (What::Definitions, [place]) = (found.what, &*found.places) {
            return self.go_to(&place.path, position(place.start), window, cx);
        }

        let list = cx.new(|_| FoundList::new(found.clone()));
        let found = found.clone();
        let events = cx.subscribe_in(&list, window, move |this, _, event, window, cx| {
            match event {
                FoundEvent::Open(index) => {
                    if let Some(place) = found.places.get(*index) {
                        this.go_to(&place.path, position(place.start), window, cx);
                    }
                }
                FoundEvent::Close => this.found = None,
            }
            cx.notify();
        });
        self.found = Some((list, events));
        cx.notify();
    }

    pub fn has_unsaved_text(&self, cx: &App) -> bool {
        self.comments.read(cx).has_draft(cx) || self.unsaved_files(cx).next().is_some()
    }

    pub fn unsaved_files<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a SharedString> {
        let tabs = self.tabs.iter().map(|tab| tab.read(cx));
        let unsaved = tabs.filter(|tab| tab.file.read(cx).is_changed(cx));
        unsaved.map(Tab::path)
    }

    fn work(&self, cx: &App) -> Work {
        let Some(state) = self.project.read(cx).state.as_ref() else {
            return Work::default();
        };
        let tasks = state.tasks.iter();
        let tasks = tasks.map(|task| (task.id.clone(), task.status.clone()));
        (state.head.clone(), tasks.collect())
    }

    /// Read what may have changed since the page was shown.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.seen = self.work(cx);
        let comments = self.comments.clone();
        let revision = comments.read(cx).revision();
        ask(
            &self.project,
            Command::ListFiles,
            window,
            cx,
            |this: &mut Self, answer, _, cx| match answer {
                Ok(Answer::Files { files, cut }) => {
                    this.problem = None;
                    this.cut = cut;
                    // The same files keep their place on the screen.
                    if this.paths.as_ref() != Some(&files) {
                        this.paths = Some(files);
                        this.list(cx);
                    }
                }
                Ok(_) => this.problem = Some("ferrus did not list the files".into()),
                Err(error) => this.problem = Some(error.into()),
            },
        );
        let on = Subject::Files;
        ask(
            &self.project,
            Command::ReadComments { on },
            window,
            cx,
            move |this, answer, window, cx| {
                match answer {
                    Ok(Answer::Comments { comments: all }) => {
                        comments.update(cx, |comments, cx| comments.set(all, revision, cx));
                    }
                    Ok(_) => {}
                    Err(error) => ui::complain(error, window, cx),
                }
                // The others are read again when they come to the front.
                for tab in this.tabs.shown(cx) {
                    let file = tab.read(cx).file.clone();
                    file.update(cx, |file, cx| file.refresh(window, cx));
                }
            },
        );
    }

    /// Show the files, or those whose names have what the user looks for.
    fn list(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.as_deref().unwrap_or_default();
        let wanted = self.search.read(cx).value();
        let items = match wanted.trim() {
            "" => items(&folder(paths), "", &self.expanded),
            wanted => found(paths, wanted)
                .into_iter()
                .map(|path| TreeItem::new(path.to_owned(), path.to_owned()))
                .collect(),
        };
        self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        self.mark(cx);
        cx.notify();
    }

    /// Mark the open file in the tree, which otherwise marks what was clicked last.
    fn mark(&self, cx: &mut Context<Self>) {
        let id = self.path(cx).cloned();
        self.tree.update(cx, |tree, cx| {
            let index = id.and_then(|id| tree.index_of(&id));
            tree.set_selected_index(index, cx);
        });
    }

    /// Open the file that the user chose by its name.
    fn open(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.path(cx).is_none_or(|open| open != path) {
            self.leave(cx);
            self.number = next_stay();
            self.show(path, None, window, cx);
        }
    }

    /// Bring a file to the front, in the tab that it has or in a new one beside that of the user.
    fn show(
        &mut self,
        path: &str,
        at: Option<Position>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = match self.tabs.find(path, cx).cloned() {
            Some(tab) => tab,
            None => self.add(path, window, cx),
        };
        self.current = Some(tab.clone());
        self.tabs.select(&tab, window, cx);
        tab.focus_handle(cx).focus(window, cx);
        if let Some(at) = at {
            let file = tab.read(cx).file.clone();
            file.update(cx, |file, cx| file.go_to(at, window, cx));
        }
        self.reveal(cx);
    }

    fn add(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<Tab> {
        // Comments are only on files of the project.
        let comments = (!is_outside(path)).then(|| self.comments.clone());
        let project = self.project.clone();
        let name = SharedString::from(path.to_owned());
        let language = language(path);
        let file = cx.new(|cx| EditFile::new(project, name, language, 1, comments, window, cx));
        let tab = cx.new(|cx| Tab::new(file.clone(), window, cx));
        let edited = tab.clone();
        let events = vec![
            cx.subscribe_in(&file, window, move |this, file, event, window, cx| {
                let wanted = this.closing.remove(file.read(cx).path());
                if matches!(event, Edited::Saved { .. }) {
                    ui::notify(Level::Success, "Saved", window, cx);
                    // The user may have gone on writing meanwhile.
                    if wanted && !file.read(cx).is_changed(cx) {
                        this.close(&edited, window, cx);
                    }
                }
                cx.notify();
            }),
            // The tree marks files with unsaved text.
            cx.observe(&file, |_, _, cx| cx.notify()),
            cx.subscribe_in(&tab, window, |this, tab, event, window, cx| match event {
                TabEvent::Entered => this.enter(tab, cx),
                TabEvent::Close => this.ask_to_close(vec![tab.clone()], window, cx),
                TabEvent::CloseOthers => {
                    this.ask_to_close(this.tabs.beside(tab, cx), window, cx);
                }
                TabEvent::Split(side) => this.tabs.split(tab, *side, window, cx),
            }),
        ];
        let after = self.current.clone();
        self.tabs
            .add(tab.clone(), events, after.as_ref(), window, cx);
        tab
    }

    /// The user is in this file now.
    fn enter(&mut self, tab: &Entity<Tab>, cx: &mut Context<Self>) {
        // What it says can come late, when the tab is closed already.
        let is_open = self.tabs.iter().any(|open| open == tab);
        if is_open && self.current.as_ref() != Some(tab) {
            self.leave(cx);
            self.number = next_stay();
            self.current = Some(tab.clone());
            self.reveal(cx);
        }
    }

    /// Show the file of the user in the tree as well.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.path(cx).cloned() {
            self.tree.update(cx, |tree, cx| {
                tree.reveal_item(&path, ScrollStrategy::Nearest, cx)
            });
        }
        self.mark(cx);
        cx.notify();
    }

    /// The tabs have moved, and another one can be where the user was.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let over = self.current.as_ref();
        if let Some(over) = over.and_then(|tab| self.tabs.over(tab, cx)) {
            self.enter(&over, cx);
        }

        let shown = self.tabs.shown(cx);
        self.comments.update(cx, |comments, cx| {
            // A comment that is being written is kept when it would go out of sight.
            let is_shown = |path: &str| shown.iter().any(|tab| tab.read(cx).path() == path);
            if comments.draft_path().is_some_and(|path| !is_shown(path)) {
                comments.keep_draft(window, cx);
            }
        });
        self.tabs.arrange(cx);
        cx.notify();
    }

    /// Move the file of the user out of its tabs, to this side of them.
    pub fn split(&mut self, side: Placement, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = &self.current {
            self.tabs.split(tab, side, window, cx);
        }
    }

    pub fn close_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.current.clone() {
            self.ask_to_close(vec![tab], window, cx);
        }
    }

    /// Close tabs, after a question about each that has text of the user. "Cancel" ends it.
    fn ask_to_close(
        &mut self,
        mut tabs: Vec<Entity<Tab>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tabs.retain(|tab| {
            let is_changed = tab.read(cx).file.read(cx).is_changed(cx);
            if !is_changed {
                self.close(tab, window, cx);
            }
            is_changed
        });
        if tabs.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            for tab in tabs {
                let answer = this.update_in(cx, |_, window, cx| {
                    let detail = format!("{}\n\nThey are lost if you do not.", tab.read(cx).path());
                    window.prompt(
                        PromptLevel::Warning,
                        "Save your changes before closing?",
                        Some(&detail),
                        &["Save", "Don't save", "Cancel"],
                        cx,
                    )
                });
                let Ok(answer) = answer else {
                    return;
                };
                let Ok(answer @ (0 | 1)) = answer.await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| {
                    if answer == 1 {
                        return this.close(&tab, window, cx);
                    }
                    let (file, path) = (tab.read(cx).file.clone(), tab.read(cx).path().clone());
                    this.closing.insert(path);
                    file.update(cx, |file, cx| file.save(window, cx));
                });
            }
        })
        .detach();
    }

    fn close(&mut self, tab: &Entity<Tab>, window: &mut Window, cx: &mut Context<Self>) {
        let is_current = self.current.as_ref() == Some(tab);
        if is_current {
            self.leave(cx);
        }
        let next = self.tabs.remove(tab, window, cx);
        if is_current {
            self.number = next_stay();
            self.current = next;
            if let Some(next) = &self.current {
                next.focus_handle(cx).focus(window, cx);
            }
            self.reveal(cx);
        }
    }

    fn tree(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.colors();
        let view = cx.entity().downgrade();
        let open = self.path(cx).cloned();
        let unsaved: HashSet<_> = self.unsaved_files(cx).cloned().collect();
        let comments = self.comments.clone();
        let is_search = !self.search.read(cx).value().trim().is_empty();
        tree(&self.tree, move |index, entry, _, _, cx| {
            let item = entry.item();
            let path = item.id.clone();
            let icon = if !entry.is_folder() {
                Icon::new(IconName::FileText)
            } else if entry.is_expanded() {
                Icon::new(IconName::ChevronDown)
            } else {
                Icon::new(IconName::ChevronRight)
            };
            let (around, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let around = (is_search && !around.is_empty()).then(|| around.to_owned());
            let count = comments.read(cx).count(&path);
            let is_open = open.as_ref() == Some(&path);
            let row = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .pl(px(INDENT) * entry.depth() as f32)
                .text_size(px(13.))
                .text_color(if is_open { colors.bright } else { colors.text })
                .child(icon.xsmall().flex_none().text_color(colors.dim))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(SharedString::from(name.to_owned())))
                        .children(around.map(|around| {
                            ui::mono(around, cx)
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(colors.dim)
                        })),
                )
                .when(unsaved.contains(&path), |row| {
                    row.child(ui::badge("edited", colors.accent, cx))
                })
                .when(count > 0, |row| {
                    row.child(ui::badge(count.to_string(), colors.amber, cx))
                });
            let item = ListItem::new(index)
                .py(px(3.))
                .px(px(6.))
                .rounded(px(6.))
                .selected(is_open)
                .child(row);
            if entry.is_folder() {
                return item;
            }

            let view = view.clone();
            item.on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.open(&path, window, cx));
            })
        })
        .size_full()
    }

    /// The files with comments, also those that are gone.
    fn commented(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = cx.colors();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for comment in self.comments.read(cx).all() {
            *counts.entry(comment.path.clone()).or_default() += 1;
        }
        if counts.is_empty() {
            return None;
        }

        let rows = counts
            .into_iter()
            .enumerate()
            .map(|(index, (path, count))| {
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                div()
                    .id(("commented", index))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|row| row.bg(colors.hover))
                    .text_size(px(13.))
                    .child(
                        Icon::new(IconName::MessageSquare)
                            .xsmall()
                            .text_color(colors.dim),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(ui::badge(count.to_string(), colors.amber, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(&path, window, cx)))
            });
        let rows: Vec<_> = rows.collect();
        Some(
            div()
                .flex_none()
                .max_h(px(160.))
                .id("commented-files")
                .overflow_y_scroll()
                .p(px(10.))
                .border_t_1()
                .border_color(colors.border)
                .child(ui::caption("With comments", cx))
                .children(rows),
        )
    }
}

/// Numbers that no page of files gives twice: the history outlives a page.
fn next_stay() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A folder with what is in it.
#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<&'a str, Folder<'a>>,
    /// Their whole paths, in order.
    files: Vec<&'a str>,
}

fn folder(paths: &[String]) -> Folder<'_> {
    let mut root = Folder::default();
    for path in paths {
        let mut names: Vec<_> = path.split('/').collect();
        names.pop();
        let place = names.into_iter().fold(&mut root, |folder, name| {
            folder.folders.entry(name).or_default()
        });
        place.files.push(path);
    }
    root
}

/// The folders first, as in other editors.
fn items(folder: &Folder, prefix: &str, expanded: &HashSet<SharedString>) -> Vec<TreeItem> {
    let folders = folder.folders.iter().map(|(name, folder)| {
        let path = format!("{prefix}{name}");
        let children = items(folder, &format!("{path}/"), expanded);
        let is_expanded = expanded.contains(path.as_str());
        TreeItem::new(path, (*name).to_owned())
            .folder(true)
            .expanded(is_expanded)
            .children(children)
    });
    let files = folder.files.iter().map(|path| {
        let name = path.rsplit('/').next().unwrap_or(path);
        TreeItem::new((*path).to_owned(), name.to_owned())
    });
    folders.chain(files).collect()
}

/// The paths that have these words, those with them in the name of the file first.
fn found<'a>(paths: &'a [String], wanted: &str) -> Vec<&'a str> {
    let words: Vec<_> = wanted.split_whitespace().map(str::to_lowercase).collect();
    let mut matches: Vec<_> = paths
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            let is_named = words.iter().all(|word| name.contains(word.as_str()));
            let is_there = words.iter().all(|word| lower.contains(word.as_str()));
            is_there.then_some((!is_named, path.len(), path.as_str()))
        })
        .collect();
    matches.sort_unstable();
    matches.truncate(MATCHES);
    matches.into_iter().map(|(.., path)| path).collect()
}

/// The language of a file by its name, as in the changes.
fn language(path: &str) -> SharedString {
    let patch = format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n");
    let file = DiffFile::parse(&patch).ok();
    let file = file.and_then(|files| files.into_iter().next());
    file.map_or_else(|| "text".into(), |file| file.language())
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let state = match (&self.problem, &self.paths) {
            (Some(problem), _) => Some(problem.clone()),
            (None, None) => Some("Reading the files...".into()),
            (None, Some(paths)) if paths.is_empty() => Some("No files yet.".into()),
            (None, Some(_)) if self.tree.read(cx).entry(0).is_none() => {
                Some("No file has this name.".into())
            }
            _ => None,
        };
        let commented = self.commented(cx);
        let side = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(TREE_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_none()
                    .p(px(10.))
                    .child(Input::new(&self.search).small().cleanable(true)),
            )
            .children(state.map(|text| div().px(px(12.)).child(ui::hint(text, cx))))
            .child(div().flex_1().min_h_0().px(px(6.)).child(self.tree(cx)))
            .when(self.cut, |side| {
                side.child(
                    div()
                        .p(px(10.))
                        .child(ui::hint("There are more files than this.", cx)),
                )
            })
            .children(commented);
        let content = div().flex_1().min_w_0().h_full().flex().flex_col();
        let content = match self.tabs.is_empty() {
            false => content
                .child(div().flex_1().min_h_0().child(self.tabs.area.clone()))
                .children(self.found.as_ref().map(|(list, _)| list.clone())),
            true => content.p_6().child(ui::hint(
                "Choose a file to read it, to change it, or to comment on its lines.",
                cx,
            )),
        };
        let how = match &self.current {
            Some(tab) if tab.read(cx).file.read(cx).is_outside() => {
                "Comments are for the files of the project. The arrow at the top goes back."
            }
            Some(_) => {
                "To comment, put the cursor on a line or choose several, and press the button above."
            }
            None => "Comments on files are kept here until you send them.",
        };
        let bar = |comments: &mut Comments, cx: &mut Context<Comments>| comments.bar(how, None, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(side).child(content))
            .child(self.comments.update(cx, bar))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{app::prepare, locate::Ferrus};
    use gpui::{TestAppContext, VisualTestContext};
    use gpui_component::Root;

    fn paths() -> Vec<String> {
        ["README.md", "src/a.rs", "src/ui/button.rs", "tests/a.rs"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn folders_come_before_files_and_stay_open() {
        let expanded = HashSet::from(["src".into()]);
        let paths = paths();
        let items = items(&folder(&paths), "", &expanded);
        let seen: Vec<_> = items
            .iter()
            .map(|item| (&*item.id, item.is_folder(), item.is_expanded()))
            .collect();
        assert_eq!(
            seen,
            [
                ("src", true, true),
                ("tests", true, false),
                ("README.md", false, false),
            ]
        );
        let inside: Vec<_> = items[0].children.iter().map(|item| &*item.id).collect();
        assert_eq!(inside, ["src/ui", "src/a.rs"]);
        assert_eq!(&*items[0].children[0].children[0].label, "button.rs");
    }

    #[test]
    fn files_are_found_by_words_of_their_path() {
        let paths = paths();
        assert_eq!(found(&paths, "A.RS"), ["src/a.rs", "tests/a.rs"]);
        assert_eq!(found(&paths, "ui but"), ["src/ui/button.rs"]);
        // The name counts more than the folder.
        assert_eq!(found(&paths, "t")[0], "src/ui/button.rs");
        assert!(found(&paths, "none").is_empty());
    }

    #[test]
    fn the_language_goes_by_the_name() {
        assert_eq!(&*language("src/a.rs"), "rust");
        assert_eq!(&*language("two words.py"), "python");
        assert_eq!(&*language("LICENSE"), "text");
    }

    /// The page of a project that has no bridge, so no file is read.
    fn page(cx: &mut TestAppContext) -> (Entity<Files>, &mut VisualTestContext) {
        cx.update(prepare);
        // On Linux the window draws its questions itself. A test can only answer those of the system.
        cx.update(|cx| cx.reset_prompt_builder());
        let mut page = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let info = ferrus::bridge::Project {
                id: "P-shop".into(),
                name: "shop".into(),
                workspace: "/work/shop".into(),
                last_opened_at: None,
                available: true,
            };
            let project = cx.new(|cx| Project::open(info, Ferrus::at("/no/ferrus".into()), cx));
            let view = page.insert(cx.new(|cx| Files::new(project, window, cx)));
            Root::new(view.clone(), window, cx)
        });
        (page.unwrap(), cx)
    }

    /// Open files as by clicks in the tree.
    fn open(page: &Entity<Files>, paths: &[&str], cx: &mut VisualTestContext) {
        for path in paths {
            page.update_in(cx, |page, window, cx| page.open(path, window, cx));
            cx.run_until_parked();
        }
    }

    fn split(page: &Entity<Files>, side: Placement, cx: &mut VisualTestContext) {
        page.update_in(cx, |page, window, cx| page.split(side, window, cx));
        cx.run_until_parked();
    }

    fn close(page: &Entity<Files>, cx: &mut VisualTestContext) {
        page.update_in(cx, |page, window, cx| page.close_current(window, cx));
        cx.run_until_parked();
    }

    fn write(page: &Entity<Files>, path: &str, text: &str, cx: &mut VisualTestContext) {
        page.update_in(cx, |page, window, cx| {
            let file = page.tabs.find(path, cx).unwrap().read(cx).file.clone();
            file.update(cx, |file, cx| file.write_unsaved(text, window, cx));
        });
        cx.run_until_parked();
    }

    /// The tabs of each group, with a star at the one in front, and the file that the user is in.
    fn layout(page: &Entity<Files>, cx: &VisualTestContext) -> (Vec<String>, String) {
        page.read_with(cx, |page, cx| {
            let current = page.path(cx).map(ToString::to_string);
            (page.tabs.layout(cx), current.unwrap_or_default())
        })
    }

    #[gpui::test]
    fn files_open_in_tabs_and_each_has_one(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        open(&page, &["a.rs", "b.rs", "c.rs"], cx);
        assert_eq!(
            layout(&page, cx),
            (vec!["a.rs b.rs c.rs*".into()], "c.rs".into())
        );
        open(&page, &["a.rs"], cx);
        assert_eq!(
            layout(&page, cx),
            (vec!["a.rs* b.rs c.rs".into()], "a.rs".into())
        );
        // A new one comes beside that of the user.
        open(&page, &["d.rs"], cx);
        assert_eq!(
            layout(&page, cx),
            (vec!["a.rs d.rs* b.rs c.rs".into()], "d.rs".into())
        );
    }

    #[gpui::test]
    fn a_tab_moves_beside_and_below_the_others(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        open(&page, &["a.rs"], cx);
        // Alone it has nothing to be beside of.
        split(&page, Placement::Right, cx);
        assert_eq!(layout(&page, cx).0, ["a.rs*"]);

        open(&page, &["b.rs", "c.rs"], cx);
        split(&page, Placement::Right, cx);
        assert_eq!(
            layout(&page, cx),
            (vec!["a.rs b.rs*".into(), "c.rs*".into()], "c.rs".into())
        );
        // In the group of the user, and the other one keeps what is in front.
        open(&page, &["d.rs"], cx);
        assert_eq!(layout(&page, cx).0, ["a.rs b.rs*", "c.rs d.rs*"]);
        split(&page, Placement::Bottom, cx);
        assert_eq!(layout(&page, cx).0, ["a.rs b.rs*", "c.rs*", "d.rs*"]);

        // A file that is open is shown where it is.
        open(&page, &["a.rs"], cx);
        assert_eq!(
            layout(&page, cx),
            (
                vec!["a.rs* b.rs".into(), "c.rs*".into(), "d.rs*".into()],
                "a.rs".into()
            )
        );
    }

    #[gpui::test]
    fn the_next_tab_takes_the_place_of_a_closed_one(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        open(&page, &["a.rs", "b.rs", "c.rs"], cx);
        split(&page, Placement::Right, cx);
        close(&page, cx);
        let (groups, current) = layout(&page, cx);
        assert_eq!((groups, &*current), (vec!["a.rs b.rs*".into()], "b.rs"));
        close(&page, cx);
        close(&page, cx);
        assert_eq!(layout(&page, cx), (Vec::new(), String::new()));
        // Nothing is left to close.
        close(&page, cx);
        open(&page, &["b.rs"], cx);
        assert_eq!(layout(&page, cx), (vec!["b.rs*".into()], "b.rs".into()));
    }

    #[gpui::test]
    fn the_way_back_opens_a_closed_file_again(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        open(&page, &["a.rs", "b.rs"], cx);
        let stay = page.read_with(cx, |page, cx| page.stay(cx)).unwrap();
        close(&page, cx);
        assert_eq!(layout(&page, cx).0, ["a.rs*"]);
        page.update_in(cx, |page, window, cx| page.return_to(&stay, window, cx));
        cx.run_until_parked();
        assert_eq!(
            layout(&page, cx),
            (vec!["a.rs b.rs*".into()], "b.rs".into())
        );
        let now = page.read_with(cx, |page, cx| page.stay(cx)).unwrap();
        assert!(now == stay);
    }

    #[gpui::test]
    fn text_that_is_not_saved_is_lost_only_when_the_user_says_so(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        open(&page, &["a.rs", "b.rs"], cx);
        write(&page, "b.rs", "text", cx);
        page.read_with(cx, |page, cx| {
            assert!(page.has_unsaved_text(cx));
            let unsaved: Vec<_> = page.unsaved_files(cx).collect();
            assert_eq!(unsaved, ["b.rs"]);
        });

        close(&page, cx);
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(layout(&page, cx).0, ["a.rs b.rs*"]);

        // Without a bridge nothing is saved, so the tab stays with its text.
        close(&page, cx);
        cx.simulate_prompt_answer("Save");
        cx.run_until_parked();
        assert_eq!(layout(&page, cx).0, ["a.rs b.rs*"]);
        page.read_with(cx, |page, cx| {
            assert!(page.has_unsaved_text(cx) && page.closing.is_empty());
        });

        close(&page, cx);
        cx.simulate_prompt_answer("Don't save");
        cx.run_until_parked();
        assert_eq!(layout(&page, cx).0, ["a.rs*"]);
        assert!(!page.read_with(cx, |page, cx| page.has_unsaved_text(cx)));
    }

    #[gpui::test]
    fn of_several_tabs_only_those_with_text_ask(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        open(&page, &["a.rs", "b.rs", "c.rs", "d.rs"], cx);
        write(&page, "a.rs", "text", cx);
        write(&page, "b.rs", "text", cx);
        page.update_in(cx, |page, window, cx| {
            let kept = page.current.clone().unwrap();
            page.ask_to_close(page.tabs.beside(&kept, cx), window, cx);
        });
        cx.run_until_parked();
        assert_eq!(layout(&page, cx).0, ["a.rs b.rs d.rs*"]);
        cx.simulate_prompt_answer("Don't save");
        cx.run_until_parked();
        assert_eq!(layout(&page, cx).0, ["b.rs d.rs*"]);
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(
            layout(&page, cx),
            (vec!["b.rs d.rs*".into()], "d.rs".into())
        );
    }

    #[gpui::test]
    fn the_folder_tells_files_of_one_name_apart(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        let folder = |path: &str, cx: &VisualTestContext| {
            page.read_with(cx, |page, cx| {
                let tab = page.tabs.find(path, cx).unwrap().read(cx);
                tab.folder().map(ToString::to_string)
            })
        };
        open(&page, &["src/ui/mod.rs", "src/app.rs"], cx);
        assert_eq!(folder("src/ui/mod.rs", cx), None);
        open(&page, &["src/app/mod.rs", "mod.rs"], cx);
        assert_eq!(folder("src/ui/mod.rs", cx).as_deref(), Some("ui"));
        assert_eq!(folder("src/app/mod.rs", cx).as_deref(), Some("app"));
        assert_eq!(folder("mod.rs", cx).as_deref(), Some("./"));
        assert_eq!(folder("src/app.rs", cx), None);
    }
}
