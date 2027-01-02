//! The offer of a newer release, and the way from this application to that one.

use super::{Desktop, Leaving};
use crate::{locate::Ferrus, theme::Colors, ui, update::Installed};
use ferrus::bridge::Update;
use gpui::{AnyElement, AppContext, Context, FontWeight, Window, div, prelude::*, px};
use gpui_component::{Disableable, button::Button};
use std::time::Duration;

/// How often to look for a release, and how soon again when nobody has answered.
const PAUSE: Duration = Duration::from_secs(4 * 60 * 60);
const RETRY: Duration = Duration::from_secs(10 * 60);

/// A release that is newer than this application.
pub(super) struct Release {
    pub(super) version: String,
    step: Step,
}

impl Release {
    /// How far it is.
    pub(super) fn words(&self) -> &'static str {
        match self.step {
            Step::Offered => "A new version is available",
            Step::Downloading => "Downloading...",
            Step::Ready => "The new version is ready",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Offered,
    Downloading,
    /// It is next to the application, and takes its place when that ends.
    Ready,
}

impl Desktop {
    /// An application that can be updated looks for releases as soon as it has found its `ferrus`.
    pub(super) fn update_in_place(&mut self, installed: Option<Installed>, cx: &Context<Self>) {
        self.installed = installed;
        if let Some(installed) = self.installed.clone() {
            cx.background_spawn(async move { installed.clean() })
                .detach();
        }
    }

    pub(super) fn follow_releases(&mut self, ferrus: Ferrus, cx: &Context<Self>) {
        if self.installed.is_none() || self.following.is_some() {
            return;
        }

        self.following = Some(cx.spawn(async move |this, cx| {
            loop {
                let ferrus = ferrus.clone();
                let found = cx.background_spawn(async move { ferrus.newer_release(false) });
                // Without the network there is nothing to offer, and nothing to complain about.
                let found = found.await;
                let pause = if found.is_ok() { PAUSE } else { RETRY };
                let shown = this.update(cx, |this, cx| {
                    if let Ok(Some(update)) = found {
                        this.offer(update, cx);
                    }
                });
                if shown.is_err() {
                    return;
                }
                cx.background_executor().timer(pause).await;
            }
        }));
    }

    /// Show a release, unless the user has chosen an earlier one already.
    pub(crate) fn offer(&mut self, update: Update, cx: &mut Context<Self>) {
        let chosen = |release: &Release| release.step != Step::Offered;
        if !self.release.as_ref().is_some_and(chosen) {
            self.release = Some(Release {
                version: update.version,
                step: Step::Offered,
            });
            cx.notify();
        }
    }

    fn update_or_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(release), Some(installed), Some(ferrus)) =
            (&mut self.release, self.installed.clone(), &self.ferrus)
        else {
            return;
        };
        if release.step == Step::Ready {
            self.leave(Leaving::Restart, window, cx);
            return;
        }

        release.step = Step::Downloading;
        let (version, ferrus) = (release.version.clone(), ferrus.clone());
        let download = cx.background_spawn(async move { installed.download(&ferrus, &version) });
        cx.spawn_in(window, async move |this, cx| {
            let result = download.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_step(if result.is_ok() {
                    Step::Ready
                } else {
                    Step::Offered
                });
                match result {
                    Ok(()) => {
                        this.leave(Leaving::Restart, window, cx);
                    }
                    Err(error) => {
                        ui::complain(format!("Ferrus was not updated. {error:#}"), window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_step(&mut self, step: Step) {
        if let Some(release) = &mut self.release {
            release.step = step;
        }
    }

    /// Open the new application in the place of this one, which ends.
    pub(super) fn restart_updated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installed) = &self.installed else {
            return;
        };
        match installed.replace() {
            Ok(()) => {
                cx.set_restart_path(installed.entry());
                cx.restart();
            }
            Err(error) => {
                ui::complain(format!("Ferrus was not updated. {error:#}"), window, cx);
            }
        }
    }

    /// Brings the release, and then opens it.
    pub(super) fn update_button(
        &self,
        id: &'static str,
        release: &Release,
        cx: &mut Context<Self>,
    ) -> Button {
        let downloading = release.step == Step::Downloading;
        let label = match release.step {
            Step::Ready => "Restart",
            _ => "Update",
        };
        ui::main_button(id, label)
            .loading(downloading)
            .disabled(downloading)
            .on_click(cx.listener(|this, _, window, cx| this.update_or_restart(window, cx)))
    }

    /// At the end of the sidebar, where it is seen from every page.
    pub(super) fn release_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let release = self.release.as_ref()?;
        let colors = cx.colors();
        let words = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.bright)
                    .child(format!("Ferrus {}", release.version)),
            )
            .child(ui::hint(release.words(), cx).text_size(px(11.)).truncate());
        let card = ui::callout(colors.accent, cx)
            .flex_row()
            .items_center()
            .child(words)
            .child(self.update_button("update", release, cx));
        Some(div().flex_none().p(px(8.)).child(card).into_any_element())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        app::prepare,
        update::tests::{downloaded, version},
    };
    use ferrus::bridge::Project;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use gpui_component::Root;

    fn release(version: &str) -> Update {
        let version = version.into();
        Update { version }
    }

    fn open<'a>(
        installed: &Installed,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Desktop>, &'a mut VisualTestContext) {
        cx.update(prepare);
        // On Linux the window draws its questions itself. A test can only answer those of the system.
        cx.update(|cx| cx.reset_prompt_builder());
        let mut desktop = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = desktop.insert(cx.new(|cx| Desktop::new(window, cx)));
            Root::new(view.clone(), window, cx)
        });
        let desktop = desktop.unwrap();
        desktop.update(cx, |desktop, _| {
            desktop.installed = Some(installed.clone());
            desktop.ferrus = Some(Ferrus::at("/no/ferrus".into()));
        });
        (desktop, cx)
    }

    #[gpui::test]
    async fn the_new_version_opens_when_it_is_in_its_place(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let installed = downloaded(folder.path());
        let restarted = cx.expect_restart();
        let (desktop, cx) = open(&installed, cx);
        desktop.update(cx, |desktop, cx| {
            desktop.offer(release("1.5.0"), cx);
            desktop.offer(release("2.0.0"), cx);
            desktop.set_step(Step::Ready);
            // It was downloaded, so a later one has to wait for the next start.
            desktop.offer(release("3.0.0"), cx);
            assert_eq!(desktop.release.as_ref().unwrap().version, "2.0.0");
        });
        desktop.update_in(cx, |desktop, window, cx| {
            desktop.update_or_restart(window, cx);
        });
        assert_eq!(restarted.await.unwrap().0, Some(installed.entry()));
        assert_eq!(version(&installed), "2.0.0");
    }

    /// The download ends while the user is writing.
    #[gpui::test]
    async fn a_message_that_was_not_sent_is_not_lost(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let installed = downloaded(folder.path());
        let restarted = cx.expect_restart();
        let (desktop, cx) = open(&installed, cx);
        let restart = |cx: &mut VisualTestContext| {
            desktop.update_in(cx, |desktop, window, cx| {
                desktop.update_or_restart(window, cx);
            });
        };
        desktop.update_in(cx, |desktop, window, cx| {
            let project = Project {
                id: "shop".into(),
                name: "shop".into(),
                workspace: folder.path().display().to_string(),
                last_opened_at: None,
                available: true,
            };
            desktop.open(project, window, cx);
            let workspace = desktop.workspace().unwrap().clone();
            workspace.update(cx, |workspace, cx| {
                workspace.write_draft("Where is", window, cx);
            });
            desktop.offer(release("2.0.0"), cx);
            desktop.set_step(Step::Ready);
        });

        restart(cx);
        cx.simulate_prompt_answer("Later");
        cx.run_until_parked();
        assert_eq!(version(&installed), "1.0.0");

        restart(cx);
        cx.simulate_prompt_answer("Restart");
        assert!(restarted.await.is_ok());
        assert_eq!(version(&installed), "2.0.0");
    }
}
