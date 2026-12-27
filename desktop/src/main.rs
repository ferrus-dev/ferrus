//! Ferrus on the desktop: projects, conversations with Nano, and its queue of tasks.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod changes;
mod chat;
mod chats;
mod checks;
mod conversation;
mod fold;
mod history;
#[cfg(target_os = "macos")]
mod icon;
mod link;
mod locate;
mod milestones;
mod models;
mod project;
mod settings;
mod spec;
mod specs;
mod task;
mod tasks;
mod theme;
#[cfg(all(test, target_os = "macos"))]
mod tour;
mod ui;
mod usage;
mod workspace;
mod write;

fn main() {
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(app::start);
}
