//! Several replacements in one file.

use super::*;

const FILE: &str = "struct A {\n    a: bool,\n}\n\nstruct B {\n    b: bool,\n}\n";

fn text(old: &str, new: &str) -> Hunk {
    Hunk {
        start_line: None,
        old_text: old.into(),
        new_text: new.into(),
    }
}

fn lines(line: usize, old: &str, new: &str) -> Hunk {
    Hunk {
        start_line: Some(line),
        ..text(old, new)
    }
}

fn refused(hunks: &[Hunk]) -> Failure {
    let failure = apply("a.rs", FILE, hunks, 1024).unwrap_err();
    assert_eq!(failure.code, Code::InvalidPatch);
    failure
}

#[test]
fn replacements_refer_to_the_file_as_it_was_read_in_any_order() {
    let after = "struct First {\n    a: u8,\n}\n\nstruct A {\n    b: bool,\n    c: bool,\n}\n";
    let mut hunks = vec![
        text("    b: bool,\n", "    b: bool,\n    c: bool,\n"),
        // The new text of one is the old text of another, and neither sees the other.
        text("struct B", "struct A"),
        text("struct A", "struct First"),
        text("a: bool", "a: u8"),
    ];
    assert_eq!(apply("a.rs", FILE, &hunks, 1024).unwrap(), after);
    hunks.reverse();
    assert_eq!(apply("a.rs", FILE, &hunks, 1024).unwrap(), after);
}

#[test]
fn exact_replacement_rejects_missing_ambiguous_and_overlapping_anchors() {
    let replace =
        |before: &str, old: &str, new: &str, limit| apply("x", before, &[text(old, new)], limit);
    for (before, old) in [
        ("old old", "old"),
        ("aaa", "aa"),
        ("\u{e9}\u{e9}\u{e9}", "\u{e9}\u{e9}"),
        ("old", "missing"),
        ("old", ""),
    ] {
        let failure = replace(before, old, "new", 1024).unwrap_err();
        assert_eq!(failure.code, Code::InvalidPatch);
    }

    let after = replace("prefix old\r\nsuffix", "old", "new", 1024).unwrap();
    assert_eq!(after, "prefix new\r\nsuffix");
    let after = replace("\u{e9} old\n", "old", "", 1024).unwrap();
    assert_eq!(after, "\u{e9} \n");
    let failure = replace("old", "old", "longer", 3).unwrap_err();
    assert_eq!(failure.code, Code::FileTooLarge);
}

#[test]
fn whole_lines_and_text_go_together() {
    // The closing brace stands twice, so its line says which one is meant.
    let hunks = [
        lines(7, "}\n", "}\n// end\n"),
        lines(1, "", "// start\n"),
        text("b: bool", "b: u8"),
    ];
    assert_eq!(
        apply("a.rs", FILE, &hunks, 1024).unwrap(),
        "// start\nstruct A {\n    a: bool,\n}\n\nstruct B {\n    b: u8,\n}\n// end\n"
    );
}

#[test]
fn whole_lines_may_both_leave_out_the_last_line_break() {
    let after = apply("a.rs", FILE, &[lines(7, "}", "} // end")], 1024).unwrap();
    assert!(after.ends_with("    b: bool,\n} // end\n"));
    let after = apply("a", "a\r\nb\r\n", &[lines(1, "a", "c")], 1024).unwrap();
    assert_eq!(after, "c\r\nb\r\n");
    for hunk in [
        lines(1, "struct", "enum"),
        lines(1, "struct A {", "struct A {\n"),
        lines(1, "struct A {\n", "struct A {"),
        lines(1, "struct A {", ""),
    ] {
        let failure = refused(std::slice::from_ref(&hunk));
        assert!(failure.message.contains("whole lines"), "{hunk:?}");
    }
}

#[test]
fn all_hunks_that_do_not_fit_are_named_at_once() {
    let failure = refused(&[
        text("struct A", "struct First"),
        text("  a: bool,\n}\n\nstruct C", ""),
        text("bool", "u8"),
        lines(2, "    b: bool,\n", ""),
        text("enum Nothing", ""),
    ]);
    let places: Vec<_> = failure
        .mismatches
        .iter()
        .map(|place| {
            (
                place.hunk.unwrap(),
                place.line,
                place.old_text_at.as_slice(),
            )
        })
        .collect();
    let expected: [(usize, Option<usize>, &[usize]); 4] = [
        (2, Some(5), &[]),
        (3, None, &[2, 6]),
        (4, Some(2), &[6]),
        (5, None, &[]),
    ];
    assert_eq!(places, expected);
    assert_eq!(failure.mismatches[0].found.as_deref(), Some("struct B {\n"));
    assert!(failure.message.starts_with("These hunks do not fit"));
}

#[test]
fn one_that_does_not_fit_has_its_own_message_and_number() {
    let failure = refused(&[text("struct A", "struct First"), text("bool", "u8")]);
    assert!(failure.message.contains("occurs more than once"));
    assert_eq!(failure.mismatches[0].hunk, Some(2));
    // Without another there is nothing to count.
    assert_eq!(refused(&[text("bool", "u8")]).mismatches[0].hunk, None);
}

#[test]
fn hunks_must_not_touch_the_same_text() {
    for hunks in [
        [text("struct A {\n    a", "x"), text("a: bool", "y")],
        [text("a: bool", "y"), text("struct A {\n    a", "x")],
        [text("a: bool", "y"), text("a: bool", "y")],
        [lines(2, "    a: bool,\n", ""), text("a: bool", "y")],
        [lines(2, "", "x\n"), lines(2, "", "y\n")],
    ] {
        let failure = refused(&hunks);
        assert!(failure.message.contains("the same text"), "{hunks:?}");
        assert_eq!(failure.mismatches[0].line, Some(2), "{hunks:?}");
    }

    // Side by side is not the same text.
    let hunks = [text("struct A ", "struct C "), text("{\n    a", "{\n    c")];
    let after = apply("a.rs", FILE, &hunks, 1024).unwrap();
    assert!(after.starts_with("struct C {\n    c: bool"));
}

#[test]
fn the_size_and_the_number_of_hunks_are_bounded() {
    let long = "x".repeat(40);
    let hunks = [text("a: bool", &long), text("b: bool", &long)];
    let size = FILE.len() - 14 + 80;
    assert_eq!(apply("a.rs", FILE, &hunks, size).unwrap().len(), size);
    let failure = apply("a.rs", FILE, &hunks, size - 1).unwrap_err();
    assert_eq!(failure.code, Code::FileTooLarge);
    refused(&[]);
    refused(&vec![text("struct A", "x"); MAX + 1]);
    assert!(refused(&[text("", "x")]).message.contains("nonempty"));
    refused(&[lines(0, "", "x\n")]);
    refused(&[lines(99, "", "x\n")]);
}
