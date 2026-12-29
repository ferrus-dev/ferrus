//! A patch on the screen: its files, their lines, and the ways through them.

use crate::{theme::Colors, ui};
use gpui::{
    AnyElement, App, Div, Entity, Global, Hsla, SharedString, Stateful, div, prelude::*, px,
    uniform_list,
};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    diff::{Diff, DiffFile, DiffFileStatus, DiffMode, DiffParseError, DiffParseOptions, DiffState},
};
use gpui_kit_assets::IconName;

const FILES_WIDTH: f32 = 250.;
const FILE_HEIGHT: f32 = 44.;
/// Lines of an unreadable patch drawn as plain text.
const RAW_LINES: usize = 2000;

/// The layout chosen last, for the next patch that is opened.
struct Layout(DiffMode);

impl Global for Layout {}

pub fn layout(cx: &App) -> DiffMode {
    cx.try_global::<Layout>()
        .map_or(DiffMode::Unified, |layout| layout.0)
}

pub enum Content {
    Reading,
    /// There is no patch, or an empty one.
    Missing,
    Files(Entity<DiffState>),
    /// Shown as it is, with the reason.
    Raw(SharedString),
    /// Why there is nothing to show.
    Unknown(SharedString),
}

pub struct Patch {
    pub text: String,
    pub cut: bool,
    pub content: Content,
}

impl Patch {
    pub fn reading() -> Self {
        Self {
            text: String::new(),
            cut: false,
            content: Content::Reading,
        }
    }

    pub fn unknown(reason: impl Into<SharedString>) -> Self {
        Self {
            content: Content::Unknown(reason.into()),
            ..Self::reading()
        }
    }

    pub fn new(text: String, cut: bool, cx: &mut App) -> Self {
        let content = if text.is_empty() {
            Content::Missing
        } else {
            match parse(&text, cut) {
                Ok(files) => {
                    let mode = layout(cx);
                    Content::Files(cx.new(|cx| DiffState::new(files, cx).with_mode(mode)))
                }
                Err(error) => Content::Raw(error.to_string().into()),
            }
        };
        Self { text, cut, content }
    }

    pub fn files<'a>(&self, cx: &'a App) -> &'a [DiffFile] {
        match &self.content {
            Content::Files(state) => state.read(cx).files(),
            _ => &[],
        }
    }

    /// As plain text, with the reason.
    pub fn raw(&self, error: SharedString, cx: &App) -> AnyElement {
        let colors = cx.colors();
        let patch = &self.text;
        let total = patch.lines().count();
        let lines = patch.lines().take(RAW_LINES).map(|line| {
            // An empty line still takes its height.
            let line = if line.is_empty() { " " } else { line };
            div().child(SharedString::from(line.to_owned()))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .child(
                ui::callout(colors.amber, cx)
                    .child(format!("These changes are shown as plain text: {error}")),
            )
            .child(
                ui::code_box("raw-patch", 10_000., cx)
                    .flex_1()
                    .min_h_0()
                    .children(lines),
            )
            .when(total > RAW_LINES, |page| {
                page.child(ui::hint(format!("{} more lines", total - RAW_LINES), cx))
            })
            .into_any_element()
    }
}

/// The frame of what stands above a patch.
pub fn bar(cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px(px(18.))
        .h(px(44.))
        .border_b_1()
        .border_color(cx.colors().border)
}

/// How much changed, and whether this is all of it.
pub fn size(patch: &Patch, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(summary(patch.files(cx), cx))
        .when(patch.cut, |row| {
            row.child(ui::badge("too long, cut", cx.colors().amber, cx))
        })
}

/// The way from change to change, and the choice of the layout.
pub fn tools(state: &Entity<DiffState>, cx: &App) -> [Button; 4] {
    let current = state.read(cx).mode();
    let mode = |id: &'static str, label: &'static str, mode: DiffMode| {
        let state = state.clone();
        ui::choice(id, label, current == mode).on_click(move |_, _, cx| {
            cx.set_global(Layout(mode));
            state.update(cx, |state, cx| state.set_mode(mode, cx));
        })
    };
    let step = |id: &'static str, icon: IconName, tip: &'static str, forward: bool| {
        let state = state.clone();
        Button::new(id)
            .icon(Icon::new(icon))
            .ghost()
            .small()
            .tooltip(tip)
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    if forward {
                        state.next_change(cx);
                    } else {
                        state.previous_change(cx);
                    }
                });
            })
    };
    [
        step(
            "previous-change",
            IconName::ChevronUp,
            "Previous change",
            false,
        ),
        step("next-change", IconName::ChevronDown, "Next change", true),
        mode("unified", "Unified", DiffMode::Unified),
        mode("split", "Split", DiffMode::Split),
    ]
}

/// The lines, without a frame of their own.
pub fn diff(state: &Entity<DiffState>) -> Diff {
    Diff::new(state).size_full().border_0().rounded_none()
}

/// The lines below their bar, beside the list of their files when there are several. `marks` counts
/// what the user should see in a file.
pub fn page(
    bar: Div,
    state: &Entity<DiffState>,
    marks: impl Fn(&str, &App) -> usize + 'static,
    diff: Diff,
    cx: &App,
) -> Div {
    let several = state.read(cx).files().len() > 1;
    let list = several.then(|| list(state, marks, cx));
    columns(bar, list, diff.into_any_element())
}

/// What is chosen in a list, beside the list and below the bar.
pub fn columns(bar: Div, list: Option<Div>, content: AnyElement) -> Div {
    let content = div().flex_1().min_w_0().h_full().child(content);
    div().size_full().flex().flex_col().child(bar).child(
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .children(list)
            .child(content),
    )
}

/// Show the beginning of a file, also when the user has folded it.
pub fn go_to(state: &Entity<DiffState>, path: &str, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.set_file_collapsed(path, false, cx);
        state.scroll_to_file(path, cx);
    });
}

fn list(state: &Entity<DiffState>, marks: impl Fn(&str, &App) -> usize + 'static, cx: &App) -> Div {
    let shown = state.clone();
    let colors = cx.colors();
    div()
        .flex_none()
        .w(px(FILES_WIDTH))
        .h_full()
        .border_r_1()
        .border_color(colors.border)
        .child(
            uniform_list(
                "changed-files",
                state.read(cx).files().len(),
                move |range, _, cx| {
                    let files = shown.read(cx).files()[range.clone()].to_vec();
                    range
                        .zip(files)
                        .map(|(index, file)| {
                            let state = shown.clone();
                            let count = marks(file.path(), cx);
                            let count =
                                (count > 0).then(|| ui::badge(count.to_string(), colors.amber, cx));
                            let row = file_row(index, &file, cx).children(count);
                            row.on_click(move |_, _, cx| go_to(&state, file.path(), cx))
                        })
                        .collect()
                },
            )
            .size_full()
            .px(px(10.))
            .py(px(6.)),
        )
}

/// The files of a patch. One that was cut may end anywhere, a file header included.
fn parse(patch: &str, cut: bool) -> Result<Vec<DiffFile>, DiffParseError> {
    let options = DiffParseOptions::new().truncated_hunks(cut);
    DiffFile::parse_with(patch, options).or_else(|error| {
        let whole = patch.rfind("\ndiff --git ").filter(|_| cut);
        match whole {
            Some(end) => DiffFile::parse_with(&patch[..=end], options),
            None => Err(error),
        }
    })
}

/// How many files and lines changed.
pub fn summary(files: &[DiffFile], cx: &App) -> Div {
    let additions = files.iter().map(DiffFile::additions).sum();
    let deletions = files.iter().map(DiffFile::deletions).sum();
    let count = match files.len() {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(ui::mono(count, cx).text_color(cx.colors().text))
        .child(lines(additions, deletions, cx))
}

fn lines(additions: usize, deletions: usize, cx: &App) -> Div {
    let colors = cx.colors();
    div()
        .flex()
        .flex_none()
        .gap(px(6.))
        .when(additions > 0, |row| {
            row.child(ui::mono(format!("+{additions}"), cx).text_color(colors.green))
        })
        .when(deletions > 0, |row| {
            row.child(ui::mono(format!("-{deletions}"), cx).text_color(colors.danger))
        })
}

/// One changed file, to be clicked.
pub fn file_row(index: usize, file: &DiffFile, cx: &App) -> Stateful<Div> {
    let colors = cx.colors();
    let note = match file.status() {
        DiffFileStatus::Added => Some(("new", colors.green)),
        DiffFileStatus::Deleted => Some(("deleted", colors.danger)),
        DiffFileStatus::Renamed => Some(("renamed", colors.teal)),
        DiffFileStatus::Copied => Some(("copy", colors.teal)),
        _ if file.is_binary() => Some(("binary", colors.dim)),
        _ => None,
    };
    path_row(index, file.path(), note, Some(file), cx)
}

/// A file that may not be in the patch, with a word about it.
pub fn path_row(
    index: usize,
    path: &str,
    note: Option<(&'static str, Hsla)>,
    file: Option<&DiffFile>,
    cx: &App,
) -> Stateful<Div> {
    let colors = cx.colors();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    div()
        .id(("changed-file", index))
        .w_full()
        .h(px(FILE_HEIGHT))
        .flex()
        .items_center()
        .gap_2()
        .px(px(8.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|row| row.bg(colors.hover))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .text_color(colors.bright)
                        .child(SharedString::from(name.to_owned())),
                )
                .when(!folder.is_empty(), |names| {
                    names.child(
                        ui::mono(folder.to_owned(), cx)
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(colors.dim),
                    )
                }),
        )
        .children(note.map(|(text, color)| ui::badge(text, color, cx)))
        .children(
            file.filter(|file| file.additions() + file.deletions() > 0)
                .map(|file| lines(file.additions(), file.deletions(), cx)),
        )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ONE: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n\
        +++ b/src/a.rs\n@@ -1,2 +1,2 @@\n fn a() {}\n-old\n+new\n";
    const TWO: &str = "diff --git a/i.png b/i.png\nnew file mode 100644\nindex 0..2\n\
        GIT binary patch\n";

    #[test]
    fn a_patch_without_binary_contents_is_read_by_file() {
        let files = parse(&format!("{TWO}{ONE}"), false).unwrap();
        let seen: Vec<_> = files
            .iter()
            .map(|file| (file.path().as_ref(), file.is_binary(), file.additions()))
            .collect();
        assert_eq!(seen, [("i.png", true, 0), ("src/a.rs", false, 1)]);
        assert_eq!(files[0].status(), DiffFileStatus::Added);
    }

    #[test]
    fn a_cut_patch_is_read_as_far_as_it_goes() {
        let patch = format!("{ONE}{ONE}").replacen("a.rs", "b.rs", 4);
        // Every line it may end at after the first file.
        let ends = patch.match_indices('\n').map(|(at, _)| at + 1);
        for end in ends.filter(|end| *end >= ONE.len()) {
            let files = parse(&patch[..end], true).unwrap();
            assert!(files[0].path().as_ref() == "src/b.rs", "{end}");
        }
        assert!(parse("not a patch", true).is_err());
    }
}
