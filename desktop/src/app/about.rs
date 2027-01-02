//! What Ferrus is and which version, and a look for a newer one when the user asks.

use super::Desktop;
use crate::{assets::LOGO, theme::Colors, ui};
use gpui::{
    AppContext, Context, Div, Entity, FontWeight, SharedString, Subscription, Window, div, img,
    prelude::*, px,
};
use gpui_component::{Disableable, WindowExt, link::Link};

const WIDTH: f32 = 340.;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SITE: &str = "https://ferrus.dev";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// What the last look for a release has found. The one that can be installed is the release of the window.
#[derive(Debug, PartialEq)]
pub(super) enum Look {
    Running,
    Latest,
    /// There is one, but this application is not in a place where it can be updated.
    Elsewhere(String),
    Failed(SharedString),
}

/// The content of the window. It follows the download, which goes on when the window is closed.
struct About {
    desktop: Entity<Desktop>,
    _changes: Subscription,
}

impl Desktop {
    pub(super) fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Its menu can be used while it is open.
        if window.has_active_dialog(cx) {
            return;
        }

        if self.look != Some(Look::Running) {
            self.look = None;
        }
        let desktop = cx.entity();
        let about = cx.new(|cx| About {
            _changes: cx.observe(&desktop, |_, _, cx| cx.notify()),
            desktop,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.w(px(WIDTH)).centered().child(about.clone())
        });
    }

    /// Ask for a release now. One that is there is offered as if it had been found in the background.
    fn look_for_release(&mut self, cx: &mut Context<Self>) {
        if self.look == Some(Look::Running) {
            return;
        }
        let Some(ferrus) = self.ferrus.clone() else {
            let reason = self.problem.clone();
            self.look = Some(Look::Failed(reason.unwrap_or_else(|| "Try again".into())));
            return cx.notify();
        };

        self.look = Some(Look::Running);
        let found = cx.background_spawn(async move { ferrus.newer_release(true) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.look = match found {
                    Ok(None) => Some(Look::Latest),
                    Ok(Some(update)) if this.installed.is_none() => {
                        Some(Look::Elsewhere(update.version))
                    }
                    Ok(Some(update)) => {
                        this.offer(update, cx);
                        None
                    }
                    Err(error) => Some(Look::Failed(format!("{error:#}").into())),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The version that can be had, or the button that asks for it.
    fn about_release(&self, cx: &mut Context<Self>) -> Div {
        let part = div().flex().flex_col().items_center().gap_2();
        if let Some(release) = &self.release {
            let text = format!("Ferrus {}: {}", release.version, release.words());
            return part.child(ui::hint(text, cx)).child(self.update_button(
                "about-update",
                release,
                cx,
            ));
        }

        let running = self.look == Some(Look::Running);
        let button = ui::small_button("look-for-update", "Check for updates")
            .loading(running)
            .disabled(running)
            .on_click(cx.listener(|this, _, _, cx| this.look_for_release(cx)));
        let found = match &self.look {
            None | Some(Look::Running) => None,
            Some(Look::Latest) => Some(ui::hint("This is the newest version.", cx)),
            Some(Look::Elsewhere(version)) => {
                let text = format!(
                    "Ferrus {version} is available. This copy was not put here by the install script, so it is not updated from here."
                );
                let releases = Link::new("releases")
                    .href(format!("{REPOSITORY}/releases"))
                    .child("Releases");
                let text = ui::hint(text, cx).text_center();
                Some(text.child(div().pt_1().child(releases)))
            }
            Some(Look::Failed(reason)) => {
                let text = format!("Ferrus cannot look for updates. {reason}");
                let color = cx.colors().danger;
                Some(ui::hint(text, cx).text_center().text_color(color))
            }
        };
        part.children(found).child(button)
    }
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let release = self
            .desktop
            .update(cx, |desktop, cx| desktop.about_release(cx));
        let links = [("site", "ferrus.dev", SITE), ("git", "GitHub", REPOSITORY)];
        let links = links.map(|(id, label, address)| {
            Link::new(id).href(address).text_size(px(13.)).child(label)
        });
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .pt_2()
            .child(img(LOGO).size(px(72.)))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.bright)
                    .child("Ferrus"),
            )
            .child(ui::mono(format!("Version {VERSION}"), cx).text_color(colors.dim))
            .child(div().flex().gap_4().children(links))
            .child(release.pt_2())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{app::prepare, locate::Ferrus};
    use gpui::{TestAppContext, VisualTestContext};
    use gpui_component::Root;

    fn open(cx: &mut TestAppContext) -> (Entity<Desktop>, &mut VisualTestContext) {
        cx.update(prepare);
        let mut desktop = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = desktop.insert(cx.new(|cx| Desktop::new(window, cx)));
            Root::new(view.clone(), window, cx)
        });
        (desktop.unwrap(), cx)
    }

    #[gpui::test]
    fn the_menu_opens_one_window_and_escape_closes_it(cx: &mut TestAppContext) {
        let (desktop, cx) = open(cx);
        for _ in 0..2 {
            desktop.update_in(cx, |desktop, window, cx| desktop.show_about(window, cx));
            cx.run_until_parked();
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));
    }

    #[gpui::test]
    fn a_look_that_fails_says_why_and_can_be_repeated(cx: &mut TestAppContext) {
        let (desktop, cx) = open(cx);
        for ferrus in [None, Some(Ferrus::at("/no/ferrus".into()))] {
            desktop.update(cx, |desktop, cx| {
                desktop.ferrus = ferrus;
                desktop.look_for_release(cx);
            });
            cx.run_until_parked();
            desktop.read_with(cx, |desktop, _| {
                assert!(matches!(desktop.look, Some(Look::Failed(_))));
            });
        }
    }

    /// A program that answers as `ferrus desktop-update --fresh` does.
    #[cfg(unix)]
    #[gpui::test]
    fn a_release_is_offered_only_where_it_can_be_installed(cx: &mut TestAppContext) {
        use crate::update::tests::downloaded;
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("answers");
        let answer =
            "#!/bin/sh\n[ \"$*\" = 'desktop-update --fresh' ] && echo '{\"version\":\"9.0.0\"}'\n";
        std::fs::write(&program, answer).unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
        let installed = downloaded(folder.path());

        let (desktop, cx) = open(cx);
        let mut look = |installed| {
            desktop.update(cx, |desktop, cx| {
                desktop.ferrus = Some(Ferrus::at(program.clone()));
                desktop.installed = installed;
                desktop.look_for_release(cx);
            });
            cx.run_until_parked();
            desktop.update(cx, |desktop, _| {
                (desktop.look.take(), desktop.release.is_some())
            })
        };
        let elsewhere = Some(Look::Elsewhere("9.0.0".into()));
        assert_eq!(look(None), (elsewhere, false));
        assert_eq!(look(Some(installed)), (None, true));
    }
}
