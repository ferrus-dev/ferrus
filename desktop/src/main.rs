//! Ferrus on the desktop: projects, conversations with Nano, and its queue of tasks.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod assist;
mod changes;
mod chat;
mod chats;
mod checks;
mod comments;
mod conversation;
mod edit;
mod files;
mod fold;
mod found;
mod git;
mod held;
mod history;
#[cfg(target_os = "macos")]
mod icon;
mod indent;
mod link;
mod locate;
mod milestones;
mod models;
mod patch;
mod project;
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
mod question;
mod review;
mod settings;
mod spec;
mod specs;
mod task;
mod tasks;
mod theme;
#[cfg(all(test, target_os = "macos"))]
mod tour;
mod ui;
mod update;
mod usage;
mod workspace;
mod write;

fn main() {
    #[cfg(target_os = "linux")]
    if !has_display() {
        eprintln!("Ferrus needs a desktop: neither WAYLAND_DISPLAY nor DISPLAY is set.");
        std::process::exit(1);
    }
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(app::start);
}

/// Without a display the platform would start all the same, and never show anything.
#[cfg(target_os = "linux")]
fn has_display() -> bool {
    let names = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"];
    let mut values = names.into_iter().filter_map(std::env::var_os);
    values.any(|value| !value.is_empty())
}
