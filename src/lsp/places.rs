//! Where a name is defined and used, as a server answers it.

use super::wire::{Units, path_of, relative, shortened};
use ferrus::bridge::{CodePlace, Spot, is_outside};
use serde_json::Value;
use std::{collections::HashMap, fs::File, io::Read as _, path::Path};

/// Of one name. Nobody reads more of them.
const PLACES: usize = 1_000;
const LINE_CHARS: usize = 300;
/// Of a file that is read for its lines.
const FILE_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) struct Places {
    /// The name that was asked about.
    pub name: Option<(Spot, Spot)>,
    pub places: Vec<CodePlace>,
    /// There are more.
    pub cut: bool,
}

/// The address and the range of each place, however the server writes them.
pub(super) fn listed(answer: &Value) -> impl Iterator<Item = (&str, &Value)> {
    let items = match answer {
        Value::Array(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    items.iter().filter_map(|item| {
        let uri = item["uri"].as_str().or(item["targetUri"].as_str())?;
        let range = item.get("targetSelectionRange").or(item.get("range"))?;
        Some((uri, range))
    })
}

/// The places in `answer`, with their lines. `texts` has the files that are open in an editor, and
/// the others are read from the disk.
pub(super) fn found(
    answer: &Value,
    units: Units,
    root: &Path,
    address: &str,
    asked: &str,
    mut texts: HashMap<String, String>,
) -> Places {
    let name = &answer[0]["originSelectionRange"];
    let name = texts.get(asked).and_then(|text| {
        let lines: Vec<_> = text.lines().collect();
        units.range(&lines, name)
    });
    let mut by_file: Vec<(String, Vec<&Value>)> = Vec::new();
    let mut count = 0;
    for (uri, range) in listed(answer) {
        let Some(path) = relative(address, uri).or_else(|| path_of(uri)) else {
            continue;
        };
        count += 1;
        if count > PLACES {
            break;
        }
        match by_file.iter_mut().find(|(known, _)| *known == path) {
            Some((_, ranges)) => ranges.push(range),
            None => by_file.push((path, vec![range])),
        }
    }

    let mut places = Vec::new();
    for (path, ranges) in by_file {
        let text = texts.remove(&path);
        let text = text.or_else(|| read(&root.join(&path))).unwrap_or_default();
        let lines: Vec<_> = text.lines().collect();
        places.extend(ranges.into_iter().filter_map(|range| {
            let (start, end) = units.range(&lines, range)?;
            let line = lines.get(start.line as usize).copied().unwrap_or_default();
            Some(CodePlace {
                path: path.clone(),
                start,
                end,
                line: shortened(line, LINE_CHARS),
            })
        }));
    }
    Places {
        name,
        places,
        cut: count > PLACES,
    }
}

impl Places {
    /// In the order of the files and of their lines, those of the project first.
    pub(super) fn sorted(mut self) -> Self {
        let place = |place: &CodePlace| (is_outside(&place.path), place.path.clone(), place.start);
        self.places.sort_by_cached_key(place);
        self.places.dedup();
        self
    }
}

fn read(file: &Path) -> Option<String> {
    let mut text = String::new();
    let file = File::open(file).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.take(FILE_BYTES).read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::lsp::wire::uri;
    use serde_json::json;

    #[test]
    fn places_come_with_their_lines() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("a project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("b.rs"), "\nfn \u{1f600}b() {}\n").unwrap();
        std::fs::write(directory.path().join("lib.rs"), "fn lib() {}").unwrap();
        let place = |line, character| json!({"line":line, "character":character});
        let range = |line, from, to| json!({"start":place(line, from), "end":place(line, to)});
        let address = |path: &Path| uri(&path.to_string_lossy());
        let spot = |line, character| Spot { line, character };
        let places = |answer: Value| {
            // What is in the editor counts, and not what is on the disk.
            let texts = HashMap::from([("a.rs".to_owned(), "b(); // new".to_owned())]);
            let address = address(&root);
            found(&answer, Units::Utf16, &root, &address, "a.rs", texts)
        };

        let links = places(json!([{
            "originSelectionRange": range(0, 0, 1),
            "targetUri": address(&root.join("b.rs")),
            "targetRange": range(1, 0, 11),
            "targetSelectionRange": range(1, 5, 6),
        }]));
        assert_eq!(links.name, Some((spot(0, 0), spot(0, 1))));
        let b = CodePlace {
            path: "b.rs".into(),
            start: spot(1, 4),
            end: spot(1, 5),
            line: "fn \u{1f600}b() {}".into(),
        };
        assert_eq!(links.places, [b.clone()]);

        let outside = directory.path().join("lib.rs");
        let uses = places(json!([
            {"uri":address(&outside), "range":range(0, 3, 6)},
            {"uri":address(&root.join("b.rs")), "range":range(1, 5, 6)},
            {"uri":address(&root.join("a.rs")), "range":range(0, 0, 1)},
            {"uri":address(&root.join("a.rs")), "range":range(0, 0, 1)},
            {"uri":"untitled:a", "range":range(0, 0, 1)},
        ]))
        .sorted();
        assert!(uses.name.is_none() && !uses.cut);
        let seen: Vec<_> = uses
            .places
            .iter()
            .map(|place| (&*place.path, &*place.line))
            .collect();
        let outside = outside.to_string_lossy();
        assert_eq!(
            seen,
            [
                ("a.rs", "b(); // new"),
                ("b.rs", &*b.line),
                (&*outside, "fn lib() {}")
            ]
        );
        assert!(is_outside(&outside) && !is_outside("b.rs"));

        assert!(places(Value::Null).places.is_empty());
        let one = json!({"uri":address(&root.join("gone.rs")), "range":range(0, 0, 1)});
        let gone = places(one).places;
        assert_eq!((gone.len(), &*gone[0].line), (1, ""));
        let many = json!({"uri":address(&root.join("b.rs")), "range":range(1, 5, 6)});
        let many = places(Value::Array(vec![many; PLACES + 1]));
        assert!(many.cut && many.places.len() == PLACES);
    }
}
