//! Read a skill package: a zip archive with one skill folder, or a lone `SKILL.md`.
//!
//! An archive is opened in memory. Its paths are checked before anything is unpacked, and only
//! text is kept: a skill is something to read, so `scripts/` and binaries are left out.

use crate::nano::skills::{Header, split};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};

pub(super) const SKILL_FILE: &str = "SKILL.md";
pub(super) const MAX_UNPACKED: usize = 2 * 1024 * 1024;
pub(super) const MAX_FILES: usize = 200;
const MAX_ENTRIES: usize = 1000;
const BINARY: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "icns", "tif", "tiff", "pdf", "zip", "gz",
    "tgz", "bz2", "xz", "7z", "rar", "jar", "woff", "woff2", "ttf", "otf", "eot", "mp3", "mp4",
    "mov", "wav", "ogg", "webm", "wasm", "so", "dylib", "dll", "exe", "bin", "class", "pyc", "o",
    "a", "docx", "xlsx", "pptx", "sqlite", "db",
];

#[derive(Debug)]
pub(super) struct Package {
    pub(super) header: Header,
    /// Contents by path, relative to the skill folder.
    pub(super) files: BTreeMap<String, String>,
    pub(super) skipped: Vec<(String, String)>,
    pub(super) digest: String,
}

impl Package {
    pub(super) fn read(bytes: &[u8]) -> Result<Self> {
        if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
            return unzip(bytes);
        }

        let text = std::str::from_utf8(bytes)
            .ok()
            .context("The URL serves neither a zip archive nor a SKILL.md")?;
        Self::new(
            BTreeMap::from([(SKILL_FILE.into(), text.into())]),
            Vec::new(),
        )
    }

    fn new(files: BTreeMap<String, String>, skipped: Vec<(String, String)>) -> Result<Self> {
        let text = files.get(SKILL_FILE).context("There is no SKILL.md")?;
        let header = Header::parse(text)?;
        ensure!(
            is_name(&header.name),
            "{:?} is not a skill name: use lowercase letters, digits, and single hyphens",
            header.name
        );
        Ok(Self {
            header,
            digest: digest(&files),
            files,
            skipped,
        })
    }

    pub(super) fn instructions(&self) -> &str {
        self.files
            .get(SKILL_FILE)
            .and_then(|text| split(text))
            .map_or("", |(_, body)| body.trim())
    }
}

struct Entry {
    index: usize,
    path: String,
    directory: bool,
    link: bool,
}

fn unzip(bytes: &[u8]) -> Result<Package> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).context("The archive cannot be read")?;
    ensure!(
        archive.len() <= MAX_ENTRIES,
        "The archive holds more than {MAX_ENTRIES} entries"
    );

    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        let Some(path) = clean_path(&entry.name()?)? else {
            continue;
        };
        entries.push(Entry {
            index,
            path,
            directory: entry.is_dir(),
            link: entry.is_symlink(),
        });
    }

    let root = root_of(&entries)?;
    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut left = MAX_UNPACKED;
    for entry in &entries {
        let Some(path) = entry.path.strip_prefix(root.as_str()) else {
            continue;
        };
        if entry.directory || path.is_empty() {
            continue;
        }

        let reason = if entry.link {
            Some("a link")
        } else if path.starts_with("scripts/") {
            Some("a script")
        } else if is_binary(path) {
            Some("not text")
        } else {
            None
        };
        if let Some(reason) = reason {
            skipped.push((path.to_owned(), reason.to_owned()));
            continue;
        }

        ensure!(
            files.len() < MAX_FILES,
            "The skill has more than {MAX_FILES} files"
        );
        // The size an entry claims proves nothing: a small archive can unpack to anything.
        let mut content = Vec::new();
        archive
            .by_index(entry.index)?
            .take(left as u64 + 1)
            .read_to_end(&mut content)
            .with_context(|| format!("{path} cannot be unpacked"))?;
        ensure!(
            content.len() <= left,
            "The skill unpacks to more than {} MB",
            MAX_UNPACKED / 1024 / 1024
        );
        match String::from_utf8(content) {
            Ok(text) if !text.contains('\0') => {
                left -= text.len();
                ensure!(
                    files.insert(path.to_owned(), text).is_none(),
                    "The archive holds {path} twice"
                );
            }
            _ => skipped.push((path.to_owned(), "not text".to_owned())),
        }
    }

    Package::new(files, skipped)
}

/// `None` is no part of any skill: hidden files and macOS resource forks.
fn clean_path(name: &str) -> Result<Option<String>> {
    let unsafe_path = name.starts_with('/')
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name.split('/').any(|part| part == "..");
    ensure!(!unsafe_path, "The archive holds an unsafe path: {name:?}");

    let parts: Vec<_> = name
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts
        .iter()
        .any(|part| part.starts_with('.') || *part == "__MACOSX")
    {
        return Ok(None);
    }

    Ok(Some(parts.join("/")))
}

/// The folder with the topmost `SKILL.md`, with its trailing slash.
fn root_of(entries: &[Entry]) -> Result<String> {
    let mut roots: Vec<_> = entries
        .iter()
        .filter(|entry| !entry.directory)
        .filter_map(|entry| entry.path.strip_suffix(SKILL_FILE))
        .filter(|root| root.is_empty() || root.ends_with('/'))
        .collect();
    let depth = |root: &str| root.matches('/').count();
    let top = roots
        .iter()
        .map(|root| depth(root))
        .min()
        .context("There is no SKILL.md in the archive")?;
    roots.retain(|root| depth(root) == top);
    match roots.as_slice() {
        [root] => Ok((*root).to_owned()),
        _ => bail!(
            "The archive holds {} skills ({}): give the URL of one",
            roots.len(),
            roots
                .iter()
                .map(|root| root.trim_end_matches('/'))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn is_binary(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| BINARY.contains(&extension.to_ascii_lowercase().as_str()))
}

pub(super) fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.split('-').all(|run| {
            !run.is_empty()
                && run
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

/// Two packages with the same digest are the same skill.
pub(super) fn digest(files: &BTreeMap<String, String>) -> String {
    let mut hash = Sha256::new();
    for (path, content) in files {
        for part in [path, content] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
    }

    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    pub(crate) fn skill(name: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: Tests things\n---\n\n{body}\n")
    }

    pub(crate) fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, content) in files {
            writer
                .start_file(*path, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn an_archive_keeps_the_text_of_one_skill() {
        let text = skill("demo", "Read reference.md");
        let bytes = archive(&[
            ("README.md", b"outside"),
            ("demo/SKILL.md", text.as_bytes()),
            ("demo/reference.md", b"More"),
            ("demo/logo.png", b"png"),
            ("demo/data.txt", b"\xff\xfe"),
            ("demo/scripts/run.sh", b"rm"),
            ("demo/.hidden", b"x"),
            ("__MACOSX/demo/SKILL.md", b"x"),
        ]);
        let package = Package::read(&bytes).unwrap();
        assert_eq!(package.header.name, "demo");
        assert_eq!(package.instructions(), "Read reference.md");
        let files: Vec<_> = package.files.keys().map(String::as_str).collect();
        assert_eq!(files, ["SKILL.md", "reference.md"]);
        assert_eq!(package.skipped.len(), 3);
    }

    #[test]
    fn hostile_and_ambiguous_archives_are_refused() {
        let text = skill("demo", "x");
        for path in ["../SKILL.md", "/SKILL.md", "a\\SKILL.md", "c:/SKILL.md"] {
            assert!(
                Package::read(&archive(&[(path, text.as_bytes())])).is_err(),
                "{path}"
            );
        }

        let two = archive(&[
            ("a/SKILL.md", text.as_bytes()),
            ("b/SKILL.md", text.as_bytes()),
        ]);
        let error = Package::read(&two).unwrap_err().to_string();
        assert!(error.contains("a, b"), "{error}");

        let bomb = vec![b' '; MAX_UNPACKED + 1];
        let bomb = archive(&[("SKILL.md", text.as_bytes()), ("big.md", &bomb)]);
        assert!(Package::read(&bomb).is_err());
        assert!(Package::read(b"<html></html>").is_err());
        assert!(Package::read(skill("../up", "x").as_bytes()).is_err());
    }

    #[test]
    fn a_digest_depends_on_where_text_is() {
        let one = BTreeMap::from([("a".to_owned(), "bc".to_owned())]);
        let other = BTreeMap::from([("ab".to_owned(), "c".to_owned())]);
        assert_ne!(digest(&one), digest(&other));
    }
}
