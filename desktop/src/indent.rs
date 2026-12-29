//! How the lines of a file are indented, so that new ones fit among them.

use gpui_component::input::TabSize;

/// The beginning of a file says enough.
const LINES: usize = 2000;
/// With tabs.
const TABS: [&str; 3] = ["go", "Makefile", "mk"];
/// With two spaces. Most others have four.
const TWO: [&str; 17] = [
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "json", "yaml", "yml", "html", "css", "scss", "vue",
    "svelte", "rb", "xml", "md",
];

/// By the text, or by the name of the file when no line is indented.
pub fn of(path: &str, text: &str) -> TabSize {
    let spaces = |tab_size| TabSize {
        tab_size,
        hard_tabs: false,
    };
    let tabs = TabSize {
        tab_size: 4,
        hard_tabs: true,
    };
    let mut with_tabs = 0;
    // How often a line is deeper than the one before it, by two to eight spaces.
    let mut steps = [0; 9];
    let mut last = 0;
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    for line in lines.take(LINES) {
        if line.starts_with('\t') {
            with_tabs += 1;
            continue;
        }
        let depth = line.len() - line.trim_start_matches(' ').len();
        // One more space is the rest of a comment.
        if let Some(count @ 2..) = depth.checked_sub(last)
            && let Some(step) = steps.get_mut(count)
        {
            *step += 1;
        }
        last = depth;
    }
    let most = steps.iter().max().copied().unwrap_or_default();
    if with_tabs > most {
        return tabs;
    }
    if most > 0 {
        let step = steps.iter().position(|count| *count == most);
        return spaces(step.unwrap_or(4));
    }

    let name = path.rsplit('/').next().unwrap_or(path);
    let ending = name.rsplit('.').next().unwrap_or(name);
    match ending {
        ending if TABS.contains(&ending) => tabs,
        ending if TWO.contains(&ending) => spaces(2),
        _ => spaces(4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_line_is_indented_as_the_others() {
        let found = |path: &str, text: &str| {
            let tab = of(path, text);
            (tab.tab_size, tab.hard_tabs)
        };
        let rust = "/**\n * A\n */\nfn a() {\n    b(\n        c,\n    );\n}\n";
        assert_eq!(found("a.rs", rust), (4, false));
        assert_eq!(found("a.py", "if a:\n  if b:\n    c\n\n  d\n"), (2, false));
        assert_eq!(found("a.c", "a {\n\tb;\n\tc;\n}\n"), (4, true));
        // A list that is aligned once says less than the blocks.
        let aligned = "a(b,\n       c)\nif a:\n    b\nif c:\n    d\n";
        assert_eq!(found("a.py", aligned), (4, false));
        assert_eq!(found("src/a.go", "package a\n"), (4, true));
        assert_eq!(found("Makefile", ""), (4, true));
        assert_eq!(found("a.ts", ""), (2, false));
        assert_eq!(found("a.rs", ""), (4, false));
    }
}
