//! The open files as tabs, which the user moves within a group and into another one, beside it or below it.
//!
//! The layout is a `DockArea` with nothing but its center. It draws the groups, and moves the tabs while they are
//! dragged. A file has one tab, since an editor cannot be drawn twice.

use crate::{edit::EditFile, theme::Colors, ui};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription,
    WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, Placement, Sizable,
    button::{Button, ButtonVariants},
    dock::{
        BasePanel, DockArea, DockPlacement, DockSkin, InsertTarget, NodeId, PaneRef, Panel,
        PanelControl, PanelEvent, PanelId, PanelStyle, TabGroup, panel_handle,
    },
    menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName;

/// Of a name in a tab, which is cut off behind it.
const NAME_WIDTH: f32 = 180.;

pub struct Tab {
    path: SharedString,
    pub file: Entity<EditFile>,
    /// The folder of the file, when another tab has the same name.
    folder: Option<SharedString>,
    /// There is no other tab in the group.
    alone: bool,
    /// It was on the screen before.
    shown: bool,
    /// Around the file with its buttons and comments.
    focus: FocusHandle,
    _events: [Subscription; 2],
}

pub enum TabEvent {
    /// The user went into the file, or moved its tab to another group.
    Entered,
    Close,
    CloseOthers,
    Split(Placement),
}

impl EventEmitter<TabEvent> for Tab {}
impl EventEmitter<PanelEvent> for Tab {}

impl Tab {
    pub fn new(file: Entity<EditFile>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        Self {
            _events: [
                cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabEvent::Entered)),
                // The tab shows whether there is text that is not saved.
                cx.observe(&file, |_, _, cx| cx.notify()),
            ],
            path: file.read(cx).path().clone(),
            file,
            folder: None,
            alone: true,
            shown: false,
            focus,
        }
    }

    pub fn path(&self) -> &SharedString {
        &self.path
    }

    #[cfg(test)]
    pub fn folder(&self) -> Option<&SharedString> {
        self.folder.as_ref()
    }

    fn menu(&self, menu: PopupMenu, cx: &Context<Self>) -> PopupMenu {
        let item = |label: &'static str, event: fn() -> TabEvent| {
            let tab = cx.weak_entity();
            PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let _ = tab.update(cx, |_, cx| cx.emit(event()));
            })
        };
        let split = |label, event| item(label, event).disabled(self.alone);
        menu.item(split("Split Right", || TabEvent::Split(Placement::Right)))
            .item(split("Split Down", || TabEvent::Split(Placement::Bottom)))
            .separator()
            .item(item("Close", || TabEvent::Close))
            .item(item("Close Others", || TabEvent::CloseOthers).disabled(self.alone))
    }
}

impl Focusable for Tab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.file.read(cx).focus_handle(cx)
    }
}

impl BasePanel for Tab {
    fn panel_name(&self) -> &'static str {
        "file"
    }

    /// The area would close it without a question. So the tab has a button of its own.
    fn closable(&self, _: &App) -> bool {
        false
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    /// The file may have changed while another one was in front of it.
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if active && std::mem::replace(&mut self.shown, true) {
            self.file.update(cx, |file, cx| {
                file.follow(cx);
                file.refresh(window, cx);
            });
        }
    }

    fn on_added_to(&mut self, _: WeakEntity<TabGroup>, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TabEvent::Entered);
    }
}

impl Panel for Tab {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let name = name(&self.path).to_owned();
        let path = self.path.clone();
        let view = cx.entity();
        let changed = self.file.read(cx).is_changed(cx);
        div()
            .id("tab")
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .max_w(px(NAME_WIDTH))
                    .truncate()
                    .text_size(px(12.5))
                    .child(name),
            )
            .children(self.folder.clone().map(|folder| {
                div()
                    .max_w(px(NAME_WIDTH))
                    .truncate()
                    .child(ui::hint(folder, cx).text_size(px(11.)))
            }))
            .when(changed, |tab| {
                tab.child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(colors.accent),
                )
            })
            .child(
                Button::new("close-tab")
                    .icon(Icon::new(IconName::X))
                    .ghost()
                    .xsmall()
                    .tab_stop(false)
                    .on_click(cx.listener(|_, _, _, cx| {
                        // The tab itself is not chosen first.
                        cx.stop_propagation();
                        cx.emit(TabEvent::Close);
                    })),
            )
            .on_aux_click(cx.listener(|_, event: &gpui::ClickEvent, _, cx| {
                if event.is_middle_click() {
                    cx.stop_propagation();
                    cx.emit(TabEvent::Close);
                }
            }))
            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
            .context_menu(move |menu, _, cx| view.update(cx, |tab, cx| tab.menu(menu, cx)))
    }

    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> PopupMenu {
        self.menu(menu, cx)
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for Tab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(self.file.clone())
    }
}

/// All open files, and where their tabs are.
pub struct Tabs {
    pub area: Entity<DockArea>,
    open: Vec<(Entity<Tab>, Vec<Subscription>)>,
}

/// Tabs of which one is in front.
struct Group {
    node: NodeId,
    tabs: Vec<PanelId>,
    front: usize,
}

impl Tabs {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let (area, skin) = DockSkin::dock_area("files", None, window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);
        skin.set_toggle_button_visible(false, cx);
        area.update(cx, |area, cx| area.set_center_emptiable(true, window, cx));
        let open = Vec::new();
        Self { area, open }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entity<Tab>> {
        self.open.iter().map(|(tab, _)| tab)
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    pub fn find(&self, path: &str, cx: &App) -> Option<&Entity<Tab>> {
        self.iter().find(|tab| tab.read(cx).path == path)
    }

    fn by_id(&self, id: PanelId) -> Option<&Entity<Tab>> {
        self.iter().find(|tab| panel(tab) == id)
    }

    /// From left to right and from top to bottom.
    fn groups(&self, cx: &App) -> Vec<Group> {
        let mut groups = Vec::new();
        if let Some(tree) = self.area.read(cx).layout(DockPlacement::Center) {
            tree.root().walk(&mut |node| {
                if let PaneRef::Tabs { panels, active_ix } = node.kind() {
                    groups.push(Group {
                        node: node.id(),
                        tabs: panels.to_vec(),
                        front: active_ix,
                    });
                }
            });
        }
        groups
    }

    fn group(&self, tab: &Entity<Tab>, cx: &App) -> Option<Group> {
        let mut groups = self.groups(cx).into_iter();
        groups.find(|group| group.tabs.contains(&panel(tab)))
    }

    fn front(&self, group: &Group) -> Option<&Entity<Tab>> {
        self.by_id(*group.tabs.get(group.front)?)
    }

    /// Those in front of their groups, which are on the screen.
    pub fn shown(&self, cx: &App) -> Vec<Entity<Tab>> {
        let groups = self.groups(cx);
        let tabs = groups.iter().filter_map(|group| self.front(group));
        tabs.cloned().collect()
    }

    /// The one that is in front of this one, or itself.
    pub fn over(&self, tab: &Entity<Tab>, cx: &App) -> Option<Entity<Tab>> {
        self.front(&self.group(tab, cx)?).cloned()
    }

    /// The others in the group of this one.
    pub fn beside(&self, tab: &Entity<Tab>, cx: &App) -> Vec<Entity<Tab>> {
        let group = self.group(tab, cx);
        let ids = group.into_iter().flat_map(|group| group.tabs);
        let others = ids.filter(|id| *id != panel(tab));
        others.filter_map(|id| self.by_id(id).cloned()).collect()
    }

    /// Open a tab behind `after`, in front of its group.
    pub fn add(
        &mut self,
        tab: Entity<Tab>,
        events: Vec<Subscription>,
        after: Option<&Entity<Tab>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let id = panel(&tab);
        let after = after.and_then(|tab| Some((panel(tab), self.group(tab, cx)?)));
        // The area knows only how to add one to its first group, where it must not stay in front.
        let first = self.groups(cx).into_iter().next();
        self.open.push((tab.clone(), events));
        self.area.update(cx, |area, cx| {
            area.add_panel_view(panel_handle(tab), DockPlacement::Center, None, window, cx);
            let Some((after, group)) = after else {
                return;
            };
            let at = group.tabs.iter().position(|tab| *tab == after);
            let target = InsertTarget::Tabs {
                node: group.node,
                ix: at.map(|at| at + 1),
                activate: true,
            };
            area.move_panel(id, target, window, cx);
            if let Some(first) = first.filter(|first| first.node != group.node)
                && let Some(front) = first.tabs.get(first.front)
            {
                area.select_panel(*front, window, cx);
            }
        });
    }

    /// Have a tab in front of its group.
    pub fn select(&self, tab: &Entity<Tab>, window: &mut Window, cx: &mut App) {
        let id = panel(tab);
        self.area
            .update(cx, |area, cx| area.select_panel(id, window, cx));
    }

    /// Move a tab out of its group, into a new one on this side of it.
    pub fn split(&self, tab: &Entity<Tab>, side: Placement, window: &mut Window, cx: &mut App) {
        let group = self.group(tab, cx).filter(|group| group.tabs.len() > 1);
        if let Some(group) = group {
            let id = panel(tab);
            self.area.update(cx, |area, cx| {
                area.split_at(group.node, id, side, window, cx);
            });
        }
    }

    /// The tabs of each group, with a star at the one in front.
    #[cfg(test)]
    pub fn layout(&self, cx: &App) -> Vec<String> {
        let groups = self.groups(cx).into_iter();
        let groups = groups.filter(|group| !group.tabs.is_empty());
        let names = groups.map(|group| {
            let tabs = group.tabs.iter().enumerate().map(|(index, id)| {
                let path = self.by_id(*id).map(|tab| tab.read(cx).path.clone());
                let star = if index == group.front { "*" } else { "" };
                format!("{}{star}", path.unwrap_or_default())
            });
            tabs.collect::<Vec<_>>().join(" ")
        });
        names.collect()
    }

    /// Close a tab. The result is the one that is there instead, in the same group or else in another one.
    pub fn remove(
        &mut self,
        tab: &Entity<Tab>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Tab>> {
        let node = self.group(tab, cx).map(|group| group.node);
        self.area.update(cx, |area, cx| {
            area.remove_panel(tab.clone(), window, cx);
        });
        self.open.retain(|(open, _)| open != tab);
        let groups = self.groups(cx);
        let same = groups.iter().find(|group| Some(group.node) == node);
        let group = same.or_else(|| groups.first())?;
        self.front(group).cloned()
    }

    /// Tell the tabs what is beside them, after one has moved.
    pub fn arrange(&self, cx: &mut App) {
        for group in self.groups(cx) {
            for id in &group.tabs {
                let Some(tab) = self.by_id(*id).cloned() else {
                    continue;
                };
                let path = tab.read(cx).path.clone();
                let folder = self.folder(&path, cx);
                let alone = group.tabs.len() == 1;
                tab.update(cx, |tab, cx| {
                    if (tab.alone, &tab.folder) != (alone, &folder) {
                        (tab.alone, tab.folder) = (alone, folder);
                        cx.notify();
                    }
                });
            }
        }
    }

    /// The folder of a file, if the name alone does not tell which one it is.
    fn folder(&self, path: &str, cx: &App) -> Option<SharedString> {
        let mut paths = self.iter().map(|tab| tab.read(cx).path());
        let is_known = paths.any(|other| *other != path && name(other) == name(path));
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        is_known.then(|| match folder.rsplit_once('/') {
            _ if folder.is_empty() => "./".to_owned().into(),
            Some((_, last)) => last.to_owned().into(),
            None => folder.to_owned().into(),
        })
    }
}

fn panel(tab: &Entity<Tab>) -> PanelId {
    PanelId::from(tab.entity_id())
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
