//! The conversations of a project in the sidebar, with the archived ones under them.

use crate::{app::entry, theme::Colors, ui, workspace::Workspace};
use ferrus::bridge::{Conversation, ConversationKind};
use gpui::{AnyElement, App, Entity, SharedString, div, prelude::*, px};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName;

/// Conversations in the list. The archived ones are all there.
const SHOWN: usize = 30;

/// `active` is the one on screen.
pub fn rows(workspace: &Entity<Workspace>, active: Option<&str>, cx: &App) -> Vec<AnyElement> {
    let colors = cx.colors();
    let view = workspace.read(cx);
    let state = view.project.read(cx).state.as_ref();
    let chats = state.into_iter().flat_map(|state| &state.conversations);
    let (archived, current): (Vec<_>, Vec<_>) = chats.partition(|chat| chat.archived);
    let line = |chat: &Conversation| {
        let active = active == Some(&chat.run_id);
        line(chat, active, workspace, cx)
    };
    let mut rows: Vec<_> = current.into_iter().take(SHOWN).map(line).collect();
    if archived.is_empty() {
        return rows;
    }

    let open = view.archived_open;
    let target = workspace.clone();
    let count = archived.len();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    rows.push(
        entry("archived-chats", false, cx)
            .text_color(colors.dim)
            .child(Icon::new(chevron).xsmall())
            .child(div().flex_1().text_size(px(13.)).child("Archived chats"))
            .child(ui::mono(count.to_string(), cx).text_color(colors.dim))
            .on_click(move |_, _, cx| {
                target.update(cx, |view, cx| {
                    view.archived_open = !view.archived_open;
                    cx.notify();
                });
            })
            .into_any_element(),
    );
    if open {
        rows.extend(archived.into_iter().map(line));
    }
    rows
}

/// What a conversation is called, also before it has a first message.
pub fn title(chat: &Conversation) -> String {
    let title = chat.title.as_deref().map(ui::plain);
    title.unwrap_or_else(|| {
        match chat.kind {
            ConversationKind::Work => "New chat",
            ConversationKind::Spec => "New specification",
            ConversationKind::Archive => "Archiving",
            ConversationKind::Tasks => "New tasks",
            ConversationKind::Review => "Reviewing",
        }
        .into()
    })
}

fn line(chat: &Conversation, active: bool, workspace: &Entity<Workspace>, cx: &App) -> AnyElement {
    let colors = cx.colors();
    let id = SharedString::from(format!("chat-{}", chat.run_id));
    let icon = match chat.kind {
        ConversationKind::Work => None,
        ConversationKind::Spec => Some(IconName::ScrollText),
        ConversationKind::Archive => Some(IconName::Archive),
        ConversationKind::Tasks => Some(IconName::ListTodo),
        ConversationKind::Review => Some(IconName::SearchCheck),
    };
    let title = title(chat);
    // Titles often begin alike, and the end does not fit.
    let whole = format!("{title}\n{}", ui::short_time(&chat.started_at));
    let (target, run_id) = (workspace.clone(), chat.run_id.clone());
    let menu_open = workspace.read(cx).chat_menu.as_ref() == Some(&chat.run_id);
    let background = if active {
        colors.elevated
    } else {
        colors.hover
    };
    entry(id.clone(), active, cx)
        .relative()
        .group(id.clone())
        .children(icon.map(|icon| Icon::new(icon).xsmall().text_color(colors.dim)))
        .child(
            div()
                .id("title")
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .when(chat.archived, |title| title.text_color(colors.dim))
                .child(title)
                .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx)),
        )
        .when(chat.live, |row| {
            row.child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(colors.green),
            )
        })
        .child(
            div()
                .id("menu")
                // Over the end of the title, which has little room as it is.
                .absolute()
                .right(px(6.))
                .pl_1()
                .bg(background)
                // The menu belongs to the button: hiding one hides the other.
                .when(!menu_open, |button| {
                    button
                        .invisible()
                        .group_hover(id, |button| button.visible())
                })
                // The row opens the conversation.
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(menu(chat, workspace)),
        )
        .on_click(move |_, _, cx| {
            target.update(cx, |view, cx| view.open_chat(run_id.clone(), cx));
        })
        .into_any_element()
}

fn menu(chat: &Conversation, workspace: &Entity<Workspace>) -> impl IntoElement + use<> {
    let (chat, workspace) = (chat.clone(), workspace.clone());
    let (run_id, opened) = (chat.run_id.clone(), workspace.clone());
    Button::new("chat-menu")
        .icon(Icon::new(IconName::Ellipsis))
        .ghost()
        .xsmall()
        .dropdown_menu(move |menu, _, _| {
            let item = |label: &'static str| {
                let (chat, workspace) = (chat.clone(), workspace.clone());
                let item = PopupMenuItem::new(label);
                (item, chat, workspace)
            };
            let (archive, archived_chat, target) = item(if chat.archived {
                "Move back to the list"
            } else {
                "Archive"
            });
            let (delete, deleted_chat, from) = item("Delete...");
            menu.item(archive.on_click(move |_, window, cx| {
                target.update(cx, |view, cx| view.archive_chat(&archived_chat, window, cx));
            }))
            .item(delete.danger().on_click(move |_, window, cx| {
                from.update(cx, |view, cx| view.delete_chat(&deleted_chat, window, cx));
            }))
        })
        .on_open_change(move |open, _, cx| {
            let run_id = open.then(|| run_id.clone());
            opened.update(cx, |view, cx| {
                view.chat_menu = run_id;
                cx.notify();
            });
        })
}
