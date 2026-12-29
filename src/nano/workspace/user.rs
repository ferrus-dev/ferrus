//! Files the user edits in the window of the desktop application. They go through the same checks of
//! the path as those of the model: nothing outside the workspace, no links, and no files of Ferrus.

use super::{digest, fs, path};
use anyhow::{Context, Result, ensure};
use std::{fs::File, io::Read as _, path::Path};

/// A request of the desktop application has room for it.
const FILE_BYTES: usize = 1024 * 1024;

/// The text of a file, and its digest.
pub(crate) fn read(root: &Path, name: &str) -> Result<(String, String)> {
    let parent = parent(root, name)?;
    let file = parent.open().with_context(|| cannot_open(name))?;
    contents(file, name)
}

/// The text of a file that is not in the workspace, and its digest. The caller knows that it may be
/// read.
#[cfg(feature = "bridge")]
pub(crate) fn read_outside(file: &Path) -> Result<(String, String)> {
    let name = file.display().to_string();
    contents(File::open(file).with_context(|| cannot_open(&name))?, &name)
}

/// Replace the text of a file that still has `expected` as its digest. Returns the new digest.
pub(crate) fn save(root: &Path, name: &str, text: &str, expected: &str) -> Result<String> {
    let parent = parent(root, name)?;
    let file = parent.open().with_context(|| cannot_open(name))?;
    let mode = file.metadata()?.permissions();
    let (current, digest_now) = contents(file, name)?;
    ensure!(
        digest_now == expected,
        "{name} was changed by something else since you opened it. Copy your text, and open the file again."
    );

    // The editor adds only line feeds.
    let text = if current.contains("\r\n") && !current.replace("\r\n", "").contains('\n') {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    };
    ensure!(text.len() <= FILE_BYTES, "{name} would be larger than 1 MB");
    if text != current {
        let staged = parent.stage(text.as_bytes(), Some(&mode))?;
        parent
            .publish(staged, false)
            .map_err(|failure| failure.error)
            .with_context(|| format!("Cannot write {name}"))?;
    }
    Ok(digest(text.as_bytes()))
}

fn parent(root: &Path, name: &str) -> Result<fs::Parent> {
    let name = path(name).map_err(|_| anyhow::anyhow!("{name} cannot be edited here"))?;
    let root = fs::Root::new(root)?;
    root.parent(&name).with_context(|| cannot_open(&name))
}

fn cannot_open(name: &str) -> String {
    format!("Cannot open {name}. It may have been moved or deleted since")
}

fn contents(file: File, name: &str) -> Result<(String, String)> {
    fs::regular(&file).with_context(|| format!("{name} is not a regular file"))?;
    let mut bytes = Vec::new();
    file.take(FILE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= FILE_BYTES,
        "{name} is larger than 1 MB. Open it in your editor."
    );
    let digest = digest(&bytes);
    let text = String::from_utf8(bytes).ok();
    let text = text.filter(|text| !text.contains('\0'));
    Ok((
        text.with_context(|| format!("{name} is not a text file"))?,
        digest,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_saved_only_over_what_was_read() {
        let directory = tempfile::tempdir().unwrap();
        let root = &directory.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        let file = root.join("src/a.rs");
        std::fs::write(&file, "one\r\ntwo\r\n").unwrap();
        let (text, digest) = read(root, "src/a.rs").unwrap();
        assert_eq!(text, "one\r\ntwo\r\n");

        // The line endings of the file stay, whatever the editor adds.
        let next = save(root, "src/a.rs", "one\r\nnew\ntwo\r\n", &digest).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"one\r\nnew\r\ntwo\r\n");
        assert_eq!(read(root, "src/a.rs").unwrap().1, next);
        let refusal = save(root, "src/a.rs", "mine", &digest).unwrap_err();
        assert!(refusal.to_string().contains("something else"), "{refusal}");

        std::fs::write(&file, "mixed\r\nends\n").unwrap();
        let (_, digest) = read(root, "src/a.rs").unwrap();
        save(root, "src/a.rs", "mixed\r\nends\nmore\n", &digest).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"mixed\r\nends\nmore\n");
    }

    #[test]
    fn only_text_files_of_the_project_can_be_edited() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path().canonicalize().unwrap();
        let root = directory.join("project");
        std::fs::create_dir_all(root.join(".ferrus")).unwrap();
        std::fs::write(root.join(".ferrus/project.toml"), "").unwrap();
        std::fs::write(directory.join("outside"), "secret").unwrap();
        std::fs::write(root.join("image"), b"\0\x01").unwrap();
        std::fs::write(root.join("large"), vec![b'a'; FILE_BYTES as usize + 1]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("../outside", root.join("link")).unwrap();
        #[cfg(not(unix))]
        std::fs::create_dir(root.join("link")).unwrap();
        std::fs::write(root.join("text"), "").unwrap();
        assert_eq!(read(&root, "text").unwrap().0, "");
        for name in [
            "../outside",
            ".ferrus/project.toml",
            "/etc/hosts",
            "link",
            "missing",
            "image",
            "large",
        ] {
            assert!(read(&root, name).is_err(), "{name}");
        }
    }
}
