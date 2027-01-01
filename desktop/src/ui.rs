//! Small elements that several screens share.

use crate::theme::Colors;
use anyhow::Result;
use ferrus::bridge::Level;
use gpui::{
    Animation, AnimationExt, App, Div, ElementId, FontWeight, Hsla, IntoElement, ParentElement,
    PathPromptOptions, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};
use gpui_component::{
    ActiveTheme, Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    notification::Notification,
};
use std::{path::PathBuf, time::Duration};

/// A small upper-case caption in the code font.
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Div {
    let text: SharedString = text.into();
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(10.5))
        .text_color(cx.colors().dim)
        .child(text.to_uppercase())
}

pub fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(12.))
        .child(text.into())
}

pub fn heading(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.colors().bright)
        .child(text.into())
}

pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(12.5))
        .text_color(cx.colors().dim)
        .child(text.into())
}

pub fn card(cx: &App) -> Div {
    let colors = cx.colors();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded(px(10.))
        .border_1()
        .border_color(colors.border)
        .bg(colors.panel)
}

/// A card that asks for attention.
pub fn callout(color: Hsla, cx: &App) -> Div {
    card(cx)
        .border_color(color.opacity(0.4))
        .bg(cx.colors().soft(color))
}

pub fn badge(text: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    mono(text, cx)
        .flex_none()
        .text_size(px(10.5))
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .text_color(color)
        .bg(cx.colors().soft(color))
}

pub fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).label(label).outline().small()
}

/// One of several buttons of which one is chosen.
pub fn choice(id: impl Into<ElementId>, label: impl Into<SharedString>, chosen: bool) -> Button {
    if chosen {
        // An outlined button hardly shows that it is chosen in the dark theme.
        Button::new(id).label(label).small().selected(true)
    } else {
        small_button(id, label)
    }
}

pub fn main_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).label(label).primary().small()
}

/// Something is running.
pub fn pulse(id: impl Into<ElementId>, cx: &App) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .bg(cx.colors().accent)
        .with_animation(
            id,
            // Each step draws the whole window again. In step with the other dots, one drawing does for all.
            Animation::new(Duration::from_millis(1200))
                .repeat_synced()
                .with_steps(12),
            |dot, progress| {
                let wave = (progress * std::f32::consts::TAU).cos();
                dot.opacity(0.65 - 0.35 * wave)
            },
        )
}

/// Preformatted text that scrolls inside its own box.
pub fn code_box(id: impl Into<ElementId>, max_height: f32, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.))
        .py(px(8.))
        .max_h(px(max_height))
        .overflow_y_scroll()
        .rounded(px(7.))
        .bg(cx.colors().code)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(11.5))
        .line_height(px(17.))
}

/// The color a task or run status is shown in.
pub fn status_color(status: &str, cx: &App) -> Hsla {
    let colors = cx.colors();
    match status {
        "complete" | "completed" | "approved" => colors.green,
        "failed" | "interrupted" => colors.danger,
        "awaiting_human" | "consultation" | "paused" => colors.amber,
        "pending" => colors.dim,
        _ => colors.accent,
    }
}

/// The present time as Ferrus stores it.
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// A stored UTC time as the user's clock shows it.
pub fn short_time(timestamp: &str) -> String {
    local_time(timestamp, "%d %b, %H:%M")
}

/// For what may be years old.
pub fn long_time(timestamp: &str) -> String {
    local_time(timestamp, "%d %b %Y, %H:%M")
}

pub fn short_date(timestamp: &str) -> String {
    local_time(timestamp, "%d %b %Y")
}

fn local_time(timestamp: &str, format: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(timestamp).map_or_else(
        |_| timestamp.into(),
        |time| {
            time.with_timezone(&chrono::Local)
                .format(format)
                .to_string()
        },
    )
}

/// A number of tokens.
pub fn tokens(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..1_000_000 => format!("{}k", count / 1000),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

/// A title without the marks of Markdown that a line of text shows as they are.
pub fn plain(title: &str) -> String {
    title.replace(['`', '*'], "")
}

pub fn role_name(role: &str) -> &'static str {
    match role {
        "supervisor" => "Reviewer",
        _ => "Executor",
    }
}

pub fn status_name(status: &str) -> String {
    status.replace('_', " ")
}

/// Nobody reviews a submitted task here: it goes into the project.
pub fn task_status_name(status: &str) -> String {
    match status {
        "reviewing" => "integrating".into(),
        status => status_name(status),
    }
}

pub fn complain(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    notify(Level::Error, text, window, cx);
}

pub fn notify(level: Level, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let text = text.into();
    let note = match level {
        // An error waits to be read.
        Level::Error => Notification::error(text).autohide(false),
        Level::Success => Notification::success(text),
        Level::Info => Notification::info(text),
    };
    window.push_notification(note, cx);
}

/// The folder that the user chooses in the dialog of the system. A Linux desktop may have no such dialog.
pub fn choose_folder(
    button: &'static str,
    cx: &App,
) -> impl Future<Output = Result<Option<PathBuf>>> + use<> {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(button.into()),
    });
    async move {
        let paths = chosen.await.unwrap_or(Ok(None))?;
        Ok(paths.and_then(|paths| paths.into_iter().next()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_titles_are_short() {
        assert_eq!([999, 36_194, 1_250_000].map(tokens), ["999", "36k", "1.2M"]);
        let durations = [0, 59, 125, 7_260].map(duration);
        assert_eq!(durations, ["0 s", "59 s", "2 min 5 s", "2 h 1 min"]);
        assert_eq!(
            plain("`store` - **Keep** the todos"),
            "store - Keep the todos"
        );
    }

    #[test]
    fn a_time_is_short_and_an_unreadable_one_is_kept() {
        assert!(short_time("2026-12-26T08:36:38Z").contains("Dec, "));
        assert_eq!(short_time("soon"), "soon");
        assert!(short_date("2026-10-24T15:43:30Z").ends_with(" Oct 2026"));
    }
}
