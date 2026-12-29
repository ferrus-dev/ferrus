//! What a language server says about a text of the project.

use serde::{Deserialize, Serialize};
use std::{ops::Range, path::Path};

/// A place in a text, both counted from zero. `character` counts Unicode characters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Spot {
    pub line: u32,
    pub character: u32,
}

/// What is wrong at a place, or worth knowing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub start: Spot,
    pub end: Spot,
    pub severity: Severity,
    pub message: String,
    /// Who says so and what about, such as `rustc E0308`.
    pub source: Option<String>,
    /// The text there does nothing.
    #[serde(default)]
    pub unnecessary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hover {
    /// Markdown.
    pub text: String,
    /// What it is about.
    pub range: Option<(Spot, Spot)>,
}

/// Where a name is defined or used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodePlace {
    /// Of a file of the project, or the whole path of another one, see [`is_outside`].
    pub path: String,
    pub start: Spot,
    pub end: Spot,
    /// The line it starts in.
    pub line: String,
}

/// Whether a path leads out of the project, such as to the source of a library.
pub fn is_outside(path: &str) -> bool {
    Path::new(path).is_absolute()
}

/// Something that the user may want to write at a place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completion {
    /// For the list, such as `println!(...)`.
    pub label: String,
    /// What the user types to get it, see [`fit`].
    pub name: String,
    /// Its type, or the `use` that comes with it.
    pub detail: Option<String>,
    /// Markdown: the type, and the beginning of its documentation.
    pub documentation: Option<String>,
    #[serde(default)]
    pub deprecated: bool,
    /// The name in the place of what the user has typed of it.
    pub change: TextChange,
    /// What changes elsewhere in the same file, such as its imports.
    #[serde(default)]
    pub others: Vec<TextChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextChange {
    pub start: Spot,
    pub end: Spot,
    pub text: String,
}

/// How a name fits what was typed of it, the best way first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Whole,
    Start,
    /// Its start, in capital or small letters.
    AnyCaseStart,
    /// The starts of its words: `hm` and `hasm` for `HashMap`.
    Words,
    Inside,
}

/// Where `name` has what was typed, in bytes. `None` when it does not fit.
pub fn fit(typed: &str, name: &str) -> Option<(Fit, Vec<Range<usize>>)> {
    if name.starts_with(typed) {
        let fit = if name == typed {
            Fit::Whole
        } else {
            Fit::Start
        };
        return Some((fit, one(0..typed.len())));
    }

    let letters: Vec<_> = name.char_indices().collect();
    let typed: Vec<_> = typed.chars().collect();
    let is_same = |typed: char, letter: char| typed.to_lowercase().eq(letter.to_lowercase());
    let range = |from: usize, to: usize| {
        let (last, letter) = letters[to];
        letters[from].0..last + letter.len_utf8()
    };
    let inside = letters.windows(typed.len()).position(|letters| {
        let mut both = typed.iter().zip(letters);
        both.all(|(typed, (_, letter))| is_same(*typed, *letter))
    });
    if inside == Some(0) {
        return Some((Fit::AnyCaseStart, one(range(0, typed.len() - 1))));
    }

    let is_start = |at: usize| {
        let before = at.checked_sub(1).map(|before| letters[before].1);
        let letter = letters[at].1;
        before.is_none_or(|before| {
            letter.is_alphanumeric() && !before.is_alphanumeric()
                || letter.is_uppercase() && !before.is_uppercase()
        })
    };
    // From the last typed letter to the first: where it can be, so that the others still fit.
    let mut rest: Vec<Vec<bool>> = vec![vec![true; letters.len() + 1]];
    for typed in typed.iter().rev() {
        let after = &rest[rest.len() - 1];
        let is_last = rest.len() == 1;
        let mut can_jump = is_last;
        let mut here = vec![false; letters.len() + 1];
        for at in (0..letters.len()).rev() {
            here[at] = is_same(*typed, letters[at].1) && (after[at + 1] || can_jump);
            can_jump |= is_start(at) && after[at];
        }
        rest.push(here);
    }
    rest.reverse();
    let mut places: Vec<(usize, usize)> = Vec::new();
    for fits in &rest[..typed.len()] {
        let next = places.last().map_or(0, |(_, last)| last + 1);
        match places.last_mut() {
            Some((_, last)) if fits[next] => *last = next,
            _ => {
                let start = (next..letters.len()).find(|at| is_start(*at) && fits[*at]);
                let Some(start) = start else {
                    // Not by its words, but maybe in the middle of one.
                    let at = inside?;
                    return Some((Fit::Inside, one(range(at, at + typed.len() - 1))));
                };
                places.push((start, start));
            }
        }
    }
    let places = places.into_iter().map(|(from, to)| range(from, to));
    Some((Fit::Words, places.collect()))
}

fn one(range: Range<usize>) -> Vec<Range<usize>> {
    if range.is_empty() {
        Vec::new()
    } else {
        vec![range]
    }
}

/// What is there of a name before a place in its line. `character` counts Unicode characters.
pub fn word_before(line: &str, character: u32) -> &str {
    let end = line.char_indices().nth(character as usize);
    let before = &line[..end.map_or(line.len(), |(end, _)| end)];
    let word = before.trim_end_matches(is_in_name);
    &before[word.len()..]
}

pub fn is_in_name(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// A language server that Ferrus knows or that the user has added, and how it is in this project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageServer {
    /// Such as `rust-analyzer`.
    pub name: String,
    /// What it takes, see [`takes`].
    pub files: Vec<String>,
    /// What runs, if the user has added it.
    pub command: Option<String>,
    pub choice: ServerChoice,
    pub state: ServerState,
}

impl LanguageServer {
    /// The server for a file. One that is on comes before one that is off, and then one that the
    /// user has added before one that Ferrus knows.
    pub fn of<'a>(path: &str, servers: &'a [Self]) -> Option<&'a Self> {
        let servers = servers.iter().filter(|server| takes(&server.files, path));
        servers.min_by_key(|server| (!server.choice.enabled, server.command.is_none()))
    }
}

/// Whether a file is one of these: its ending, such as `rs`, or its name, such as `Dockerfile`.
pub fn takes(files: &[String], path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    files.iter().any(|file| {
        let before = name.strip_suffix(file.as_str());
        before.is_some_and(|before| before.is_empty() || before.len() > 1 && before.ends_with('.'))
    })
}

/// A language server that Ferrus does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedServer {
    /// The name of its program, if this is empty.
    pub name: String,
    /// The program and its arguments, in one line.
    pub command: String,
    pub files: Vec<String>,
}

/// What the user chose for a language server in this project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerChoice {
    pub enabled: bool,
    /// For Rust: look at the code behind all features of the crates, and not only the default ones.
    pub all_features: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerState {
    /// It starts with the first file, and stops when nobody asks for long.
    #[default]
    Idle,
    Starting,
    /// It may not know everything yet.
    Busy {
        with: String,
    },
    Ready {
        /// What keeps it from knowing the whole project.
        problem: Option<String>,
    },
    /// It stays off until the user turns it on again.
    Failed {
        reason: String,
    },
}

/// A language server as it was looked for on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundServer {
    pub name: String,
    /// The language for people, such as `Rust`. For one that the user has added, its name.
    pub title: String,
    /// Whether the project has files for it.
    pub fits: bool,
    /// Its version, or the program that the user has added. Otherwise why it cannot run.
    pub version: Result<String, String>,
    /// The command that usually installs it.
    pub install: Option<String>,
    /// What it does with the project, for the user to decide.
    pub about: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_by_its_start_by_its_words_and_by_its_middle() {
        let found = |typed: &str, name: &str| {
            let (fit, places) = fit(typed, name)?;
            let places = places.into_iter().map(|place| &name[place]);
            Some((fit, places.collect::<Vec<_>>().join("+")))
        };
        let cases = [
            ("", "Vec", Fit::Start, ""),
            ("Vec", "Vec", Fit::Whole, "Vec"),
            ("Ve", "Vec", Fit::Start, "Ve"),
            ("ve", "Vec", Fit::AnyCaseStart, "Ve"),
            ("hm", "HashMap", Fit::Words, "H+M"),
            ("hasm", "HashMap", Fit::Words, "Has+M"),
            ("rl", "read_line", Fit::Words, "r+l"),
            ("read_li", "read_until_line", Fit::Words, "read_+li"),
            // The first `s` leads nowhere, and the search goes on to the other word.
            ("sta", "set_state", Fit::Words, "sta"),
            ("map", "HashMap", Fit::Words, "Map"),
            ("ash", "HashMap", Fit::Inside, "ash"),
            ("\u{e9}t", "\u{c9}t\u{e9}", Fit::AnyCaseStart, "\u{c9}t"),
        ];
        for (typed, name, fit, places) in cases {
            assert_eq!(found(typed, name), Some((fit, places.into())), "{typed}");
        }
        for (typed, name) in [("hp", "HashMap"), ("Vecs", "Vec"), ("a", "")] {
            assert_eq!(found(typed, name), None, "{typed}");
        }
        assert!(Fit::Whole < Fit::Start && Fit::Words < Fit::Inside);
    }

    #[test]
    fn a_word_ends_where_the_cursor_is() {
        let word = |character| word_before("\u{1f600} a.gu\u{e9}st_1()", character);
        assert_eq!(word(6), "gu");
        assert_eq!(word(11), "gu\u{e9}st_1");
        assert_eq!([word(4), word(0), word(12)], [""; 3]);
        assert_eq!(word(90), "");
    }

    #[test]
    fn a_file_belongs_to_a_server_by_its_ending_or_its_name() {
        let files = ["ts", "d.ts", "Dockerfile"].map(str::to_owned);
        for path in ["a.ts", "src/a.b.ts", "a.d.ts", "docker/Dockerfile"] {
            assert!(takes(&files, path), "{path}");
        }
        for path in ["a.tsx", "ats", ".ts", "ts/a", "a.Dockerfile.md", "a.TS"] {
            assert!(!takes(&files, path), "{path}");
        }

        let server = |name: &str, is_added: bool, enabled: bool| LanguageServer {
            name: name.into(),
            files: vec!["ts".into()],
            command: is_added.then(|| name.into()),
            choice: ServerChoice {
                enabled,
                ..ServerChoice::default()
            },
            state: ServerState::Idle,
        };
        let of = |known: bool, added: bool| {
            let servers = [server("known", false, known), server("added", true, added)];
            LanguageServer::of("a.ts", &servers).unwrap().name.clone()
        };
        assert_eq!([of(true, true), of(false, false)], ["added", "added"]);
        assert_eq!([of(true, false), of(false, true)], ["known", "added"]);
        assert_eq!(LanguageServer::of("a.js", &[server("a", true, true)]), None);
    }
}
