//! What a refused patch says about the file.

use super::*;

const FILE: &str = "struct A {\n    #[serde(default)]\n    a: bool,\n}\n\nstruct B {\n    #[serde(default)]\n    b: bool,\n}\n";

fn mismatch(failure: Failure) -> Mismatch {
    assert_eq!(failure.code, Code::InvalidPatch);
    assert_eq!(failure.mismatches.len(), 1);
    failure.mismatches.into_iter().next().unwrap()
}

#[test]
fn a_hunk_names_the_first_line_that_differs() {
    let found = mismatch(lines(
        "a.rs",
        FILE,
        2,
        "    #[serde(default)]\n    a: u8,\n",
    ));
    assert_eq!((found.hunk, found.line), (None, Some(3)));
    assert_eq!(found.found.as_deref(), Some("    a: bool,\n"));
    assert!(found.old_text_at.is_empty());
}

#[test]
fn a_hunk_with_a_wrong_line_number_names_the_right_one() {
    let failure = lines("a.rs", FILE, 2, "    b: bool,\n");
    assert!(failure.message.contains("old_text_at"));
    assert_eq!(mismatch(failure).old_text_at, [8]);
}

#[test]
fn a_hunk_past_the_end_says_how_long_the_file_is() {
    let found = mismatch(lines("a.rs", FILE, 9, "}\nmore\n"));
    assert_eq!((found.line, found.lines_in_file), (Some(10), Some(9)));
    assert_eq!(found.found, None);
}

#[test]
fn line_endings_and_indentation_are_visible() {
    let found = mismatch(lines("a", "one\r\ntwo\r\n", 1, "one\ntwo\n"));
    assert_eq!(
        (found.line, found.found.as_deref()),
        (Some(1), Some("one\r\n"))
    );

    let found = mismatch(missing("a.rs", FILE, "struct B {\n  #[serde(default)]\n"));
    assert_eq!(found.line, Some(7));
    assert_eq!(found.found.as_deref(), Some("    #[serde(default)]\n"));
}

#[test]
fn a_missing_text_is_compared_with_the_place_that_has_most_of_it() {
    // The attribute stands twice. Only the second place has the field that follows.
    let found = mismatch(missing(
        "a.rs",
        FILE,
        "    #[serde(default)]\n    b: bool,\n    c: bool,\n",
    ));
    assert_eq!((found.line, found.found.as_deref()), (Some(9), Some("}\n")));

    // A part of a line, and a first line that is wrong itself.
    let found = mismatch(missing("a.rs", FILE, "a: bool,\n}\nstruct B"));
    assert_eq!((found.line, found.found.as_deref()), (Some(5), Some("\n")));
    let found = mismatch(missing(
        "a.rs",
        FILE,
        "struct C {\n    #[serde(default)]\n    b: bool,\n",
    ));
    assert_eq!(
        (found.line, found.found.as_deref()),
        (Some(6), Some("struct B {\n"))
    );
}

#[test]
fn a_text_that_is_nowhere_near_names_no_line() {
    for old in ["enum Nothing", "}\n}\n", "\n\n\n"] {
        let failure = missing("a.rs", FILE, old);
        assert!(failure.mismatches.is_empty(), "{old:?}");
        assert!(failure.message.contains("Read the target again"));
    }
}

#[test]
fn an_ambiguous_text_names_its_lines() {
    let failure = ambiguous("a.rs", FILE, "#[serde(default)]");
    assert_eq!(mismatch(failure).old_text_at, [2, 7]);
    let many = "same\n".repeat(50);
    assert_eq!(
        mismatch(ambiguous("a", &many, "same")).old_text_at.len(),
        PLACES
    );
}

#[test]
fn a_long_line_is_cut_and_the_call_is_not_quoted() {
    let text = format!("{}\n", "\u{e9}".repeat(5000));
    let failure = lines("a", &text, 1, "do-not-echo\n");
    let encoded = serde_json::to_string(&failure).unwrap();
    assert!(
        encoded.len() < 1024 && !encoded.contains("do-not-echo"),
        "{encoded}"
    );
}
