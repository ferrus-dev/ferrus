//! Build output that Git does not ignore. Left alone it would become part of a task: a build of a new
//! Rust project adds hundreds of megabytes to its changes.

use crate::git;
use anyhow::{Context, Result};
use std::{
    io::{ErrorKind, Write},
    path::Path,
};

/// How deep and how far to look in directories that Git does not know.
const DEPTH: usize = 8;
const DIRECTORIES: usize = 10_000;
/// The first line of a `CACHEDIR.TAG`, see <https://bford.info/cachedir/>. Cargo and others write one.
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Directories of build output in the repository at `root` that are neither tracked nor ignored,
/// relative to it and with `/` between their parts.
pub(crate) fn find(root: &Path) -> Result<Vec<String>> {
    let listed = git::run(
        root,
        &[
            "ls-files",
            "--others",
            "--directory",
            "--exclude-standard",
            "-z",
        ],
        &[],
    )?;
    anyhow::ensure!(listed.0, "Cannot list the untracked files");
    let mut pending: Vec<_> = names(&listed.1)
        .filter_map(|path| path.strip_suffix('/').map(|path| (path.to_owned(), 0)))
        .collect();
    let mut found = Vec::new();
    let mut seen = 0;
    while let Some((path, depth)) = pending.pop() {
        seen += 1;
        if seen > DIRECTORIES {
            break;
        }
        let name = path.rsplit('/').next().unwrap_or(&path);
        if matches!(name, ".git" | ".ferrus") {
            continue;
        }
        let directory = root.join(&path);
        if is_build_output(&directory, name) {
            found.push(path);
            continue;
        }
        if depth == DEPTH {
            continue;
        }

        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            // The type of a link is not that of its target, so no link is followed.
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && let Ok(name) = entry.file_name().into_string()
            {
                pending.push((format!("{path}/{name}"), depth + 1));
            }
        }
    }
    if found.is_empty() {
        return Ok(found);
    }

    // Git lists a new directory without looking at what is ignored in it.
    let mut paths = Vec::new();
    for path in &found {
        paths.extend_from_slice(path.as_bytes());
        paths.push(0);
    }
    let (_, ignored) = git::run(root, &["check-ignore", "-z", "--stdin"], &paths)?;
    let ignored: Vec<_> = names(&ignored).collect();
    found.retain(|path| !ignored.contains(&path.as_str()));
    found.sort();
    Ok(found)
}

/// Add what [`find`] finds to the `.gitignore` of the repository, and say what was added. The user
/// sees the line among the changes, and has it for the next build.
pub(crate) fn ignore(root: &Path) -> Result<Vec<String>> {
    let mut patterns: Vec<_> = find(root)?.iter().map(|path| pattern(path)).collect();
    patterns.dedup();
    if patterns.is_empty() {
        return Ok(patterns);
    }

    let path = root.join(".gitignore");
    let ends_a_line = match std::fs::symlink_metadata(&path) {
        Ok(kind) => {
            anyhow::ensure!(kind.is_file(), ".gitignore is not a file");
            let text = std::fs::read(&path).context("Cannot read .gitignore")?;
            text.is_empty() || text.ends_with(b"\n")
        }
        Err(error) if error.kind() == ErrorKind::NotFound => true,
        Err(error) => return Err(error).context("Cannot read .gitignore"),
    };
    let start = if ends_a_line { "" } else { "\n" };
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{start}{}", patterns.join("\n")))
        .context("Cannot write .gitignore")?;
    Ok(patterns)
}

fn is_build_output(directory: &Path, name: &str) -> bool {
    if matches!(name, "node_modules" | "__pycache__") {
        return true;
    }

    let mut start = [0; CACHE_TAG.len()];
    directory.join("pyvenv.cfg").is_file()
        || std::fs::File::open(directory.join("CACHEDIR.TAG"))
            .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut start))
            .is_ok_and(|()| start == CACHE_TAG)
}

/// These names mean the same everywhere. Any other directory is ignored only where it is.
fn pattern(path: &str) -> String {
    match path.rsplit('/').next() {
        Some(name @ ("node_modules" | "__pycache__")) => format!("{name}/"),
        _ => {
            let mut pattern = String::from("/");
            for character in path.chars() {
                if matches!(character, '\\' | '*' | '?' | '[') {
                    pattern.push('\\');
                }
                pattern.push(character);
            }
            pattern.push('/');
            pattern
        }
    }
}

fn names(output: &[u8]) -> impl Iterator<Item = &str> {
    output
        .split(|byte| *byte == 0)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        assert!(git::run(directory.path(), &["init", "-q"], &[]).unwrap().0);
        directory
    }

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn tag(root: &Path, directory: &str) {
        let text = format!("{}\n# by cargo\n", std::str::from_utf8(CACHE_TAG).unwrap());
        write(root, &format!("{directory}/CACHEDIR.TAG"), &text);
        write(root, &format!("{directory}/debug/app"), "binary");
    }

    fn untracked(root: &Path) -> Vec<String> {
        let listed = git::run(
            root,
            &["ls-files", "--others", "--exclude-standard", "-z"],
            &[],
        );
        names(&listed.unwrap().1).map(str::to_owned).collect()
    }

    #[test]
    fn build_output_is_ignored_once_and_nothing_else_is() {
        let directory = repository();
        let root = directory.path();
        write(root, ".gitignore", ".ferrus/");
        write(root, "src/main.rs", "fn main() {}");
        write(root, "build/notes.md", "written by hand");
        tag(root, "target");
        tag(root, "tools/a[1]/target");
        write(root, "web/node_modules/left/index.js", "");
        write(root, "web/admin/node_modules/left/index.js", "");
        write(root, "scripts/__pycache__/a.pyc", "");
        write(root, "env/pyvenv.cfg", "");

        let added = ignore(root).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(".gitignore")).unwrap(),
            format!(".ferrus/\n{}\n", added.join("\n"))
        );
        assert_eq!(
            added,
            [
                "/env/",
                "__pycache__/",
                "/target/",
                "/tools/a\\[1]/target/",
                "node_modules/",
            ]
        );
        assert_eq!(
            untracked(root),
            [".gitignore", "build/notes.md", "src/main.rs"]
        );
        assert!(ignore(root).unwrap().is_empty());
    }

    #[test]
    fn what_is_ignored_or_tracked_already_stays_as_it_is() {
        let directory = repository();
        let root = directory.path();
        write(root, ".gitignore", "target/\n");
        write(root, "crate/src/lib.rs", "");
        tag(root, "crate/target");
        assert!(ignore(root).unwrap().is_empty());

        write(root, ".gitignore", "");
        assert!(git::run(root, &["add", "-A"], &[]).unwrap().0);
        assert!(ignore(root).unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join(".gitignore")).unwrap(),
            ""
        );
    }
}
