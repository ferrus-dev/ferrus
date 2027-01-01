//! The size of the window, which the next start begins with.

use super::Desktop;
use gpui::{App, Bounds, Context, Pixels, Size, Window, WindowBounds, px, size};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, time::Duration};

pub(super) const SMALLEST: Size<Pixels> = size(px(820.), px(560.));
/// How long a size has to last. While an edge is dragged, or the window goes to full screen, there are many.
const REST: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Shape {
    /// When the window fills the screen, the size that it goes back to.
    width: f32,
    height: f32,
    mode: Mode,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            width: 1240.,
            height: 820.,
            mode: Mode::Windowed,
        }
    }
}

#[derive(Default)]
pub(super) struct Kept {
    /// Without a file, as in the tests, the size is forgotten.
    file: Option<PathBuf>,
    shape: Shape,
}

impl Kept {
    pub fn find() -> Self {
        Self::read(dirs::home_dir().map(|home| home.join(".ferrus/window.json")))
    }

    /// A file that is missing or broken is as good as the first start.
    fn read(file: Option<PathBuf>) -> Self {
        let text = file.as_ref().and_then(|file| fs::read(file).ok());
        let shape = text.and_then(|text| serde_json::from_slice(&text).ok());
        Self {
            file,
            shape: shape.unwrap_or_default(),
        }
    }

    /// Where the window opens. The screen can be a smaller one than last time.
    pub fn bounds(&self, cx: &App) -> WindowBounds {
        let wanted = size(px(self.shape.width), px(self.shape.height)).max(&SMALLEST);
        let bounds = Bounds::centered(None, wanted, cx);
        match self.shape.mode {
            Mode::Windowed => WindowBounds::Windowed(bounds),
            Mode::Maximized => WindowBounds::Maximized(bounds),
            Mode::Fullscreen => WindowBounds::Fullscreen(bounds),
        }
    }

    pub fn keep(&mut self, window: &Window) {
        // A minimized window does not say that it was maximized. What changed is read when it is seen again.
        if !window.is_visible() {
            return;
        }

        let mut shape = self.shape;
        // The size from before stays while the window fills the screen: X11 gives that of the screen then. It also
        // does not say in the bounds that the window is in full screen.
        shape.mode = if window.is_fullscreen() {
            Mode::Fullscreen
        } else {
            // On Wayland the outer bounds include the shadow, and the window would grow with each start.
            match window.inner_window_bounds() {
                WindowBounds::Windowed(bounds) => {
                    shape.width = bounds.size.width.as_f32();
                    shape.height = bounds.size.height.as_f32();
                    Mode::Windowed
                }
                WindowBounds::Maximized(_) => Mode::Maximized,
                WindowBounds::Fullscreen(_) => Mode::Fullscreen,
            }
        };
        if shape == self.shape {
            return;
        }

        self.shape = shape;
        if let Err(error) = self.write() {
            // The user can do nothing about it in the window, and loses little.
            eprintln!("Ferrus cannot keep the size of its window: {error}");
        }
    }

    fn write(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(file, serde_json::to_vec(&self.shape)?)
    }
}

impl Desktop {
    /// The system can end the application without a word, so the size is not left for the end.
    pub(super) fn resized(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.resizing = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update_in(cx, |this, window, _| this.kept.keep(window));
        }));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::app::{Leaving, prepare};
    use gpui::{AppContext, Entity, TestAppContext, VisualTestContext, WindowVisibility};
    use gpui_component::Root;
    use std::path::Path;

    fn open<'a>(
        file: &Path,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Desktop>, &'a mut VisualTestContext) {
        cx.update(prepare);
        let mut desktop = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = desktop.insert(cx.new(|cx| Desktop::new(window, cx)));
            Root::new(view.clone(), window, cx)
        });
        let desktop = desktop.unwrap();
        desktop.update(cx, |desktop, _| {
            desktop.kept = Kept::read(Some(file.into()));
        });
        (desktop, cx)
    }

    fn resize(width: f32, height: f32, cx: &mut VisualTestContext) {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
    }

    fn rest(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(REST);
        cx.run_until_parked();
    }

    /// The way the next start opens the window.
    fn next(file: &Path, cx: &mut VisualTestContext) -> (Mode, f32, f32) {
        let kept = Kept::read(Some(file.into()));
        let bounds = cx.update(|_, cx| kept.bounds(cx));
        let size = bounds.get_bounds().size;
        let mode = match bounds {
            WindowBounds::Windowed(_) => Mode::Windowed,
            WindowBounds::Maximized(_) => Mode::Maximized,
            WindowBounds::Fullscreen(_) => Mode::Fullscreen,
        };
        (mode, size.width.as_f32(), size.height.as_f32())
    }

    #[gpui::test]
    fn the_next_start_has_the_size_of_this_one(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        // The first start can come before Ferrus has made its folder.
        let file = folder.path().join("home/window.json");
        let (_desktop, cx) = open(&file, cx);
        assert_eq!(next(&file, cx), (Mode::Windowed, 1240., 820.));

        resize(1100., 750., cx);
        assert!(!file.exists());
        resize(1000., 700., cx);
        rest(cx);
        assert_eq!(next(&file, cx), (Mode::Windowed, 1000., 700.));
    }

    #[gpui::test]
    fn a_size_from_just_before_the_end_is_kept(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("window.json");
        let (desktop, cx) = open(&file, cx);
        resize(1000., 700., cx);
        desktop.update_in(cx, |desktop, window, cx| {
            desktop.leave(Leaving::Quit, window, cx);
        });
        assert_eq!(next(&file, cx), (Mode::Windowed, 1000., 700.));
    }

    #[gpui::test]
    fn full_screen_goes_back_to_the_size_before_it(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("window.json");
        let (_desktop, cx) = open(&file, cx);
        resize(1000., 700., cx);
        rest(cx);

        cx.update(|window, _| window.toggle_fullscreen());
        resize(1920., 1080., cx);
        rest(cx);
        assert_eq!(next(&file, cx), (Mode::Fullscreen, 1000., 700.));

        cx.update(|window, _| window.toggle_fullscreen());
        resize(1000., 700., cx);
        rest(cx);
        assert_eq!(next(&file, cx), (Mode::Windowed, 1000., 700.));
    }

    /// On macOS a window is also hidden for a moment while it leaves full screen.
    #[gpui::test]
    fn a_hidden_window_is_read_when_it_is_seen_again(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("window.json");
        let (_desktop, cx) = open(&file, cx);
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        resize(1000., 700., cx);
        rest(cx);
        assert!(!file.exists());

        cx.simulate_visibility_change(WindowVisibility::Visible);
        rest(cx);
        assert_eq!(next(&file, cx), (Mode::Windowed, 1000., 700.));
    }

    #[gpui::test]
    fn a_size_that_does_not_fit_is_not_taken(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("window.json");
        let (_desktop, cx) = open(&file, cx);
        let screen = cx.update(|_, cx| cx.primary_display().unwrap().visible_bounds().size);
        let (width, height) = (screen.width.as_f32(), screen.height.as_f32());
        for (text, expected) in [
            (
                r#"{"width":9000,"height":9000,"mode":"maximized"}"#,
                (Mode::Maximized, width, height),
            ),
            (
                r#"{"width":-5,"height":0,"mode":"windowed"}"#,
                (Mode::Windowed, 820., 560.),
            ),
            (r#"{"width":1000,"#, (Mode::Windowed, 1240., 820.)),
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(next(&file, cx), expected);
        }
    }
}
