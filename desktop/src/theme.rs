//! The look of ferrus-chat: its colors, radii, and fonts, on top of the component theme.

use gpui::{App, Global, Hsla, SharedString, WindowAppearance, px, rgb};
use gpui_component::{Theme, ThemeMode, highlighter::SyntaxColors};
use serde_json::json;
use std::sync::Arc;

pub const SIDEBAR_WIDTH: f32 = 264.;
pub const TOP_BAR_HEIGHT: f32 = 52.;
pub const COLUMN_WIDTH: f32 = 880.;

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub panel: Hsla,
    pub elevated: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub border_soft: Hsla,
    pub border_strong: Hsla,
    pub bright: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub on_accent: Hsla,
    pub teal: Hsla,
    pub green: Hsla,
    pub amber: Hsla,
    pub danger: Hsla,
    pub code: Hsla,
    syntax: Syntax,
    /// How much of a color its tinted background shows.
    tint: f32,
}

/// The colors ferrus-chat gives to code, by what they mark.
#[derive(Clone, Copy)]
struct Syntax {
    keyword: Hsla,
    string: Hsla,
    number: Hsla,
    function: Hsla,
    attribute: Hsla,
    type_: Hsla,
}

impl Palette {
    fn light() -> Self {
        Self {
            background: color(0xfaf8f5),
            panel: color(0xfffefc),
            elevated: color(0xf3f0ea),
            hover: color(0xeeeae2),
            border: color(0xe3ded4),
            border_soft: color(0xece7de),
            border_strong: color(0xd5cec1),
            bright: color(0x1b1917),
            text: color(0x3e3a34),
            dim: color(0x7d766b),
            accent: color(0xc4691e),
            accent_hover: color(0xad5b19),
            on_accent: color(0xfffaf3),
            teal: color(0x0f8a72),
            green: color(0x3f9757),
            amber: color(0xa8711b),
            danger: color(0xbc4527),
            code: color(0xf5f2ec),
            syntax: Syntax {
                keyword: color(0xb0521c),
                string: color(0x3f7d3f),
                number: color(0x96631a),
                function: color(0x2f6ea8),
                attribute: color(0x7a52b8),
                type_: color(0x0f7d6b),
            },
            tint: 0.10,
        }
    }

    fn dark() -> Self {
        Self {
            background: color(0x141413),
            panel: color(0x191917),
            elevated: color(0x201f1d),
            hover: color(0x272522),
            border: color(0x2f2c28),
            border_soft: color(0x262421),
            border_strong: color(0x3b3733),
            bright: color(0xf1eee9),
            text: color(0xc9c4bb),
            dim: color(0x8a8479),
            accent: color(0xe8861f),
            accent_hover: color(0xf59a35),
            on_accent: color(0x1d1509),
            teal: color(0x3fc9ac),
            green: color(0x62c47f),
            amber: color(0xdda45c),
            danger: color(0xe5714f),
            code: color(0x100f0e),
            syntax: Syntax {
                keyword: color(0xe8975a),
                string: color(0xa8cc8a),
                number: color(0xe0b671),
                function: color(0x8fb8e8),
                attribute: color(0xc9a6ff),
                type_: color(0x7fd0c8),
            },
            tint: 0.14,
        }
    }

    /// The background behind text of `color`.
    pub fn soft(&self, color: Hsla) -> Hsla {
        color.opacity(self.tint)
    }

    /// Names left out, such as operators and plain variables, take the color of the text.
    /// The component types have private fields, so the styles go through their file format.
    fn syntax_colors(&self) -> SyntaxColors {
        let Syntax {
            keyword,
            string,
            number,
            function,
            attribute,
            type_,
        } = self.syntax;
        serde_json::from_value(json!({
            "comment": { "color": self.dim, "font_style": "italic" },
            "comment_doc": { "color": self.dim, "font_style": "italic" },
            "keyword": { "color": keyword },
            "preproc": { "color": keyword },
            "boolean": { "color": keyword },
            "constant": { "color": keyword },
            "string": { "color": string },
            "number": { "color": number },
            "function": { "color": function },
            "title": { "color": function },
            "attribute": { "color": attribute },
            "property": { "color": attribute },
            "variable.special": { "color": attribute },
            "type": { "color": type_ },
            "tag": { "color": self.dim },
            "emphasis": { "font_style": "italic" },
            "emphasis.strong": { "font_weight": 700 },
        }))
        .unwrap_or_default()
    }
}

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Global for Palette {}

pub trait Colors {
    fn colors(&self) -> Palette;
}

impl Colors for App {
    fn colors(&self) -> Palette {
        *self.global::<Palette>()
    }
}

/// Follow the system appearance. Called at the start and when it changes.
pub fn apply(appearance: WindowAppearance, cx: &mut App) {
    let dark = matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    let palette = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    cx.set_global(palette);
    // Loads that mode's own colors, so ours go on top in a second step.
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let fonts = cx.text_system().all_font_names();
    Theme::update(cx, |theme| restyle(theme, &palette, &fonts));
}

fn restyle(theme: &mut Theme, palette: &Palette, fonts: &[String]) {
    let installed = |name: &str| {
        fonts
            .iter()
            .any(|font| font == name)
            .then(|| SharedString::from(name.to_owned()))
    };
    if let Some(font) = installed("Inter") {
        theme.font_family = font;
    }
    if let Some(font) = installed("JetBrains Mono") {
        theme.mono_font_family = font;
    }
    theme.font_size = px(14.5);
    theme.mono_font_size = px(12.5);
    let mut code = theme.highlight_theme.as_ref().clone();
    code.style.syntax = palette.syntax_colors();
    theme.highlight_theme = Arc::new(code);
    theme.radius = px(7.);
    theme.radius_lg = px(10.);
    theme.shadow = false;

    let Palette {
        background,
        panel,
        elevated,
        hover,
        border,
        border_strong,
        bright,
        text,
        dim,
        accent,
        accent_hover,
        on_accent,
        green,
        amber,
        danger,
        ..
    } = *palette;
    theme.background = background;
    theme.foreground = text;
    theme.muted = elevated;
    theme.muted_foreground = dim;
    theme.border = border;
    theme.input = border;
    theme.ring = accent;
    theme.caret = accent;
    theme.selection = accent.opacity(0.25);
    theme.accent = elevated;
    theme.accent_foreground = bright;
    theme.popover = panel;
    theme.popover_foreground = text;
    theme.link = accent;
    theme.link_hover = accent_hover;
    theme.link_active = accent_hover;
    theme.table = panel;
    theme.table_head = elevated;
    theme.table_head_foreground = dim;
    theme.table_row_border = border;
    theme.colors.list = panel;
    theme.list_hover = hover;
    theme.list_active = elevated;
    theme.list_active_border = accent;
    theme.scrollbar = gpui::transparent_black();
    theme.scrollbar_thumb = border_strong;
    theme.scrollbar_thumb_hover = dim;
    theme.switch = border_strong;
    theme.switch_thumb = panel;
    theme.tab_bar = background;
    theme.tab = background;
    theme.tab_foreground = dim;
    theme.tab_active = panel;
    theme.tab_active_foreground = bright;
    theme.drop_target = accent.opacity(0.14);
    theme.drag_border = accent.opacity(0.65);
    theme.title_bar = background;
    theme.title_bar_border = border;
    theme.window_border = border;

    theme.primary = accent;
    theme.primary_hover = accent_hover;
    theme.primary_active = accent_hover;
    theme.primary_foreground = on_accent;
    theme.button_primary = accent;
    theme.button_primary_hover = accent_hover;
    theme.button_primary_active = accent_hover;
    theme.button_primary_foreground = on_accent;

    theme.button = panel;
    theme.button_hover = hover;
    // The chosen one of several buttons has to stand out in both themes.
    theme.button_active = elevated.blend(accent.opacity(0.22));
    theme.button_foreground = text;
    theme.secondary = elevated;
    theme.secondary_hover = hover;
    theme.secondary_active = hover;
    theme.secondary_foreground = text;
    theme.button_secondary = elevated;
    theme.button_secondary_hover = hover;
    theme.button_secondary_active = hover;
    theme.button_secondary_foreground = text;

    theme.success = green;
    theme.warning = amber;
    theme.danger = danger;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn code_takes_its_colors_from_the_palette() {
        for palette in [Palette::light(), Palette::dark()] {
            let colors = palette.syntax_colors();
            for (name, expected) in [
                ("keyword", palette.syntax.keyword),
                ("string", palette.syntax.string),
                ("number", palette.syntax.number),
                ("function", palette.syntax.function),
                ("variable.special", palette.syntax.attribute),
                ("type", palette.syntax.type_),
                ("comment.doc", palette.dim),
            ] {
                let found = gpui::Rgba::from(colors.style(name).unwrap().color.unwrap());
                let expected = gpui::Rgba::from(expected);
                assert_eq!(u32::from(found), u32::from(expected), "{name}");
            }
            assert!(colors.style("operator").is_none());
        }
    }
}
