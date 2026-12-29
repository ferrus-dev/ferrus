use super::*;
use crate::hq::bridge::git::tests::Repository;

fn write(repository: &Repository, path: &str, text: &str) {
    std::fs::write(repository.root().join(path), text).unwrap();
}

#[test]
fn a_message_has_a_short_first_line_and_an_empty_one_after_it() {
    for (answer, expected) in [
        ("Add a list\n", "Add a list"),
        ("Add a list\n- One\n- Two\n", "Add a list\n\n- One\n- Two"),
        ("Add a list\n\n\n- One", "Add a list\n\n- One"),
    ] {
        assert_eq!(message(answer).unwrap(), expected);
    }
    let long = "word ".repeat(40);
    let endless = format!("Add a list\n\n{}", "word ".repeat(MESSAGE_BYTES));
    for answer in ["", " \n", &long, &endless] {
        assert!(message(answer).is_err());
    }
}

#[test]
fn a_request_has_the_chosen_changes_and_the_last_messages() {
    let repository = Repository::new();
    write(&repository, "moved.rs", &"a line\n".repeat(30));
    write(&repository, "gone.rs", "gone\n");
    write(&repository, "[a].rs", "before\n");
    repository.commit("a.rs", "a\n", "feat: begin\n\n- With a body");
    repository.git(&["mv", "moved.rs", "new.rs"]);
    std::fs::remove_file(repository.root().join("gone.rs")).unwrap();
    write(&repository, "[a].rs", "after\n");
    write(&repository, "a.rs", "left out\n");
    write(&repository, "b.rs", "fn added() {}\n");
    write(&repository, ".env", "KEY=hidden\n");
    let mut files = uncommitted::read(repository.root()).unwrap().files;
    files.retain(|file| file.path != "a.rs");

    let text = describe(repository.root(), &files).unwrap();
    for part in [
        "Commit 1 before this one:\nfeat: begin\n\n- With a body\n",
        "new .env\nchanged [a].rs\nnew b.rs\ndeleted gone.rs\nrenamed new.rs from moved.rs\n",
        "-before\n+after\n",
        "+fn added() {}\n",
        "rename from moved.rs\n",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    for part in ["left out", "KEY", "hidden"] {
        assert!(!text.contains(part), "{part}: {text}");
    }
}

#[test]
fn the_first_commit_and_files_without_text_can_have_a_message() {
    let repository = Repository::new();
    write(&repository, ".env", "KEY=hidden\n");
    std::fs::write(repository.root().join("image.png"), [0, 159, 146, 150]).unwrap();
    let files = uncommitted::read(repository.root()).unwrap().files;
    let text = describe(repository.root(), &files).unwrap();
    assert!(text.starts_with("The files of this commit:\nnew .env\nnew image.png\n"));
    assert!(!text.contains("hidden"));
    // Nothing is compared when only such files are chosen.
    let text = describe(repository.root(), &files[..1]).unwrap();
    assert!(text.ends_with("The changes:\n"), "{text}");
}

#[test]
fn a_long_change_does_not_push_the_others_out() {
    let change = |name: &str, lines: usize| {
        let text = "+a line\n".repeat(lines);
        format!("diff --git a/{name} b/{name}\n@@ -0,0 +1,{lines} @@\n{text}")
    };
    let patch = [
        change("a.lock", 9_000),
        change("b.rs", 3),
        change("c.rs", 900),
    ]
    .concat();
    let text = shortened(&patch, 4_000);
    assert!(text.len() < 4_100, "{}", text.len());
    assert!(text.contains(&change("b.rs", 3)));
    for name in ["a.lock", "c.rs"] {
        assert!(text.contains(&format!("diff --git a/{name} ")));
    }
    assert_eq!(text.matches(" more lines of this file)\n").count(), 2);
    assert!(
        text.lines()
            .all(|line| !line.starts_with('+') || line == "+a line")
    );

    assert_eq!(shortened(&patch, patch.len()), patch);
    assert_eq!(shortened("", 4_000), "");
    // A line that is longer than its share, with letters of several bytes.
    let text = shortened(&"\u{e9}".repeat(100), 33);
    assert!(text.starts_with(&"\u{e9}".repeat(16)) && text.contains("(1 more lines"));
}
