//! What Git is doing for the user, and why it did not do something.

use crate::{project::Project, theme::Colors, ui};
use ferrus::bridge::{Command, GitAction};
use gpui::{App, ClickEvent, Div, Entity, SharedString, Window, div, prelude::*, px};
use gpui_component::{Icon, Sizable, button::ButtonVariants};
use gpui_kit_assets::IconName;

/// Where an error of Git begins, below what Ferrus says about it.
const SAID: &str = "It said:\n";

/// What Git is doing now, also when it was asked for on another page.
pub fn action(project: &Entity<Project>, cx: &App) -> Option<GitAction> {
    let state = project.read(cx).state.as_ref()?;
    Some(state.git_work.as_ref()?.action)
}

/// How far it is, and the way to stop it.
pub fn progress(project: &Entity<Project>, cx: &App) -> Option<Div> {
    let state = project.read(cx).state.as_ref()?;
    let work = state.git_work.clone()?;
    let name = match work.action {
        GitAction::Commit => "Committing",
        GitAction::Fetch => "Fetching",
        GitAction::Pull => "Pulling",
        GitAction::Push => "Pushing",
        GitAction::SwitchBranch => "Switching the branch",
        GitAction::CreateBranch => "Creating the branch",
        GitAction::CreateWorktree => "Creating the worktree",
        GitAction::RemoveWorktree => "Removing the worktree",
    };
    let project = project.clone();
    let stop = ui::small_button("stop-git", "Stop").on_click(move |_, _, cx| {
        project.update(cx, |project, cx| project.order(Command::StopGit, cx));
    });
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(ui::pulse("git-pulse", cx))
            .child(name)
            .child(
                ui::hint(work.progress.unwrap_or_default(), cx)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(stop),
    )
}

/// What Git has done, where its progress was.
pub fn done(text: SharedString, cx: &App) -> Div {
    let icon = Icon::new(IconName::Check).xsmall();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(icon.flex_none().text_color(cx.colors().green))
        .child(div().flex_1().min_w_0().child(text))
}

/// Why Git did not do it, until the user closes it.
pub fn problem(
    text: &str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let (reason, said) = match text.split_once(SAID) {
        Some((reason, said)) => (reason, Some(said)),
        None => (text, None),
    };
    let head = div()
        .flex()
        .items_start()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(reason.trim().to_owned())),
        )
        .child(
            ui::small_button("close-git-problem", "Close")
                .ghost()
                .on_click(close),
        );
    ui::callout(cx.colors().danger, cx)
        .flex_none()
        .child(head)
        .children(said.map(|said| {
            let said = SharedString::from(said.to_owned());
            ui::code_box("git-said", 160., cx).child(said)
        }))
        .max_h(px(300.))
}
