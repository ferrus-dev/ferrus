//! The skills of a project: installed from a URL into `.agents/skills`, updated, and removed.
//!
//! The files belong to the repository. Where a skill came from is machine-local state, next to the
//! project database. A copy that is replaced or removed is moved to the trash there, not deleted.

use crate::nano::skills::Header;
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Installed, Skill, SkillPackage};
use package::{MAX_FILES, MAX_UNPACKED, Package, SKILL_FILE, is_name};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

mod fetch;
mod package;

/// Installed and updated by `ferrus init`.
const BUILTIN: [&str; 3] = ["ferrus", "ferrus-executor", "ferrus-supervisor"];
/// What `load_instructions` reads of one file.
const MAX_INSTRUCTIONS: usize = 32 * 1024;
const MAX_SKILLS: usize = 200;

pub(crate) struct Store {
    skills: PathBuf,
    data_dir: PathBuf,
}

#[derive(Default, Deserialize, Serialize)]
struct Sources {
    #[serde(default)]
    skills: BTreeMap<String, Source>,
}

#[derive(Deserialize, Serialize)]
struct Source {
    url: String,
    digest: String,
}

impl Store {
    pub(crate) fn new(root: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            skills: root.join(".agents").join("skills"),
            data_dir,
        }
    }

    pub(crate) fn list(&self) -> Result<Vec<Skill>> {
        let entries = match fs::read_dir(&self.skills) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("Cannot read .agents/skills"),
        };
        let sources = self.sources()?;
        let mut names = Vec::new();
        for entry in entries.take(MAX_SKILLS) {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir() && !name.starts_with('.') {
                names.push(name);
            }
        }

        names.sort_unstable();
        Ok(names
            .into_iter()
            .map(|name| self.describe(name, &sources))
            .collect())
    }

    fn describe(&self, name: String, sources: &Sources) -> Skill {
        let directory = self.skills.join(&name);
        let source = sources.skills.get(&name);
        let header = instructions(&directory).and_then(|text| {
            let header = Header::parse(&text)?;
            ensure!(
                header.name == name,
                "SKILL.md names it {}, not {name}",
                header.name
            );
            Ok((header, text.len()))
        });
        let (description, version, problem) = match header {
            Ok((header, bytes)) => (
                header.description,
                header.version,
                (bytes > MAX_INSTRUCTIONS).then(|| {
                    format!(
                        "SKILL.md is over the {} KB Nano reads",
                        MAX_INSTRUCTIONS / 1024
                    )
                }),
            ),
            Err(error) => (String::new(), None, Some(error.to_string())),
        };
        Skill {
            builtin: BUILTIN.contains(&name.as_str()),
            modified: source.is_some_and(|source| {
                files(&directory).map_or(true, |files| package::digest(&files) != source.digest)
            }),
            source: source.map(|source| source.url.clone()),
            name,
            description,
            version,
            problem,
        }
    }

    /// What `url` serves now, next to the copy in the project.
    pub(crate) async fn preview(&self, url: &str) -> Result<SkillPackage> {
        let package = Package::read(&fetch::get(url).await?)?;
        self.shown(url, package)
    }

    pub(crate) async fn check(&self, name: &str) -> Result<SkillPackage> {
        let url = self
            .sources()?
            .skills
            .remove(name)
            .with_context(|| format!("{name} was not installed from a URL"))?
            .url;
        let package = self.preview(&url).await?;
        ensure!(
            package.name == name,
            "Its URL now serves another skill, {}",
            package.name
        );
        Ok(package)
    }

    /// Install what was previewed: the URL may serve something else by now.
    pub(crate) async fn install(&self, url: &str, digest: &str) -> Result<()> {
        let package = Package::read(&fetch::get(url).await?)?;
        ensure!(
            package.digest == digest,
            "The URL serves another version than the one shown. Look at it again."
        );
        self.write(url, &package)
    }

    pub(crate) fn remove(&self, name: &str) -> Result<()> {
        let directory = self.directory(name)?;
        ensure!(is_directory(&directory), "{name} is not installed");
        self.discard(name, &directory)?;
        let mut sources = self.sources()?;
        if sources.skills.remove(name).is_some() {
            self.save(&sources)?;
        }

        Ok(())
    }

    fn shown(&self, url: &str, package: Package) -> Result<SkillPackage> {
        let directory = self.directory(&package.header.name)?;
        let installed = if directory.symlink_metadata().is_err() {
            Installed::No
        } else if files(&directory).is_ok_and(|files| files == package.files) {
            Installed::Same
        } else {
            Installed::Different
        };
        Ok(SkillPackage {
            url: fetch::parse(url)?.into(),
            instructions: package.instructions().into(),
            files: package.files.into_keys().collect(),
            name: package.header.name,
            description: package.header.description,
            version: package.header.version,
            skipped: package.skipped,
            digest: package.digest,
            installed,
        })
    }

    fn write(&self, url: &str, package: &Package) -> Result<()> {
        let name = &package.header.name;
        let directory = self.directory(name)?;
        fs::create_dir_all(&self.skills).context("Cannot create .agents/skills")?;
        let staged = staged_in(&self.skills)?;
        for (path, content) in &package.files {
            let path = staged.0.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, content)?;
        }

        // The source is recorded first: a copy without one could not be updated.
        let mut sources = self.sources()?;
        sources.skills.insert(
            name.clone(),
            Source {
                url: fetch::parse(url)?.into(),
                digest: package.digest.clone(),
            },
        );
        self.save(&sources)?;
        if directory.symlink_metadata().is_ok() {
            self.discard(name, &directory)?;
        }

        fs::rename(&staged.0, &directory).with_context(|| format!("Cannot install {name}"))
    }

    /// Where a skill lives, for the names Ferrus may change. Never through a link.
    fn directory(&self, name: &str) -> Result<PathBuf> {
        ensure!(is_name(name), "{name:?} is not a skill name");
        ensure!(
            !BUILTIN.contains(&name),
            "{name} is part of Ferrus: ferrus init updates it"
        );
        let agents = self.skills.parent().context("No .agents directory")?;
        let directory = self.skills.join(name);
        for path in [agents, &self.skills, &directory] {
            ensure!(
                !path
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_symlink()),
                "{} is a link. Manage this skill where it points.",
                path.display()
            );
        }

        Ok(directory)
    }

    fn discard(&self, name: &str, directory: &Path) -> Result<()> {
        let trash = self.data_dir.join("skills-trash");
        fs::create_dir_all(&trash)?;
        let target = trash.join(crate::project::allocate_run_id("removed", name));
        match fs::rename(directory, &target) {
            // The project and the Ferrus home may be on different volumes.
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                copy(directory, &target)?;
                fs::remove_dir_all(directory)
            }
            result => result,
        }
        .with_context(|| format!("Cannot move the previous copy of {name}"))
    }

    fn sources(&self) -> Result<Sources> {
        match fs::read(self.sources_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("Cannot read {}", self.sources_path().display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Sources::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, sources: &Sources) -> Result<()> {
        let path = self.sources_path();
        let temporary = path.with_extension(crate::project::allocate_run_id("write", "skills"));
        fs::write(&temporary, serde_json::to_vec_pretty(sources)?)?;
        fs::rename(&temporary, &path)
            .inspect_err(|_| {
                let _ = fs::remove_file(&temporary);
            })
            .context("Cannot record where the skill comes from")
    }

    fn sources_path(&self) -> PathBuf {
        self.data_dir.join("skills.json")
    }
}

/// A directory that is removed unless it is renamed into place.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn staged_in(directory: &Path) -> Result<Staged> {
    let path = directory.join(format!(
        ".{}",
        crate::project::allocate_run_id("install", "skill")
    ));
    fs::create_dir(&path)?;
    Ok(Staged(path))
}

fn is_directory(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
}

fn instructions(directory: &Path) -> Result<String> {
    read(&directory.join(SKILL_FILE), MAX_UNPACKED).context("Cannot read SKILL.md")
}

fn read(path: &Path, limit: usize) -> Result<String> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "{} is not a file",
        path.display()
    );
    let mut text = String::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() <= limit, "{} is too long", path.display());
    Ok(text)
}

/// The text files of an installed skill, as a package would hold them.
fn files(directory: &Path) -> Result<BTreeMap<String, String>> {
    let mut found = BTreeMap::new();
    let mut left = MAX_UNPACKED;
    let mut pending = vec![(directory.to_owned(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }

            let path = format!("{prefix}{name}");
            if entry.file_type()?.is_dir() {
                pending.push((entry.path(), format!("{path}/")));
                continue;
            }

            ensure!(found.len() < MAX_FILES, "The skill has too many files");
            let text = read(&entry.path(), left)?;
            left -= text.len();
            found.insert(path, text);
        }
    }

    Ok(found)
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use package::tests::{archive, skill};

    const URL: &str = "https://example.com/demo.zip";

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let data = dir.path().join("data");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&data).unwrap();
        (dir, Store::new(root, data))
    }

    fn demo(body: &str) -> Package {
        let text = skill("demo", body);
        Package::read(&archive(&[
            ("demo/SKILL.md", text.as_bytes()),
            ("demo/docs/more.md", b"More"),
        ]))
        .unwrap()
    }

    #[test]
    fn a_skill_is_installed_updated_and_removed_without_losing_a_copy() {
        let (_dir, store) = store();
        assert!(store.list().unwrap().is_empty());
        assert_eq!(
            store.shown(URL, demo("One")).unwrap().installed,
            Installed::No
        );

        store.write(URL, &demo("One")).unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].source.as_deref(), Some(URL));
        assert!(!listed[0].modified && !listed[0].builtin && listed[0].problem.is_none());
        assert_eq!(
            store.shown(URL, demo("One")).unwrap().installed,
            Installed::Same
        );
        assert_eq!(
            store.shown(URL, demo("Two")).unwrap().installed,
            Installed::Different
        );

        fs::write(store.skills.join("demo/docs/more.md"), "Mine").unwrap();
        assert!(store.list().unwrap()[0].modified);

        store.write(URL, &demo("Two")).unwrap();
        assert!(!store.list().unwrap()[0].modified);
        store.remove("demo").unwrap();
        assert!(store.list().unwrap().is_empty());
        assert!(store.sources().unwrap().skills.is_empty());
        assert!(store.remove("demo").is_err());

        let trash: Vec<_> = fs::read_dir(store.data_dir.join("skills-trash"))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path().join("docs/more.md")).unwrap())
            .collect();
        assert_eq!(trash.len(), 2);
        assert!(trash.contains(&"Mine".to_owned()));
        assert_eq!(fs::read_dir(&store.skills).unwrap().count(), 0);
    }

    #[test]
    fn builtin_and_hand_written_skills_are_told_apart() {
        let (_dir, store) = store();
        for (name, text) in [
            ("ferrus", skill("ferrus", "x")),
            ("mine", skill("mine", "x")),
            ("odd", skill("other", "x")),
            ("long", skill("long", &"x".repeat(MAX_INSTRUCTIONS))),
        ] {
            fs::create_dir_all(store.skills.join(name)).unwrap();
            fs::write(store.skills.join(name).join(SKILL_FILE), text).unwrap();
        }

        let listed = store.list().unwrap();
        let of = |name: &str| listed.iter().find(|skill| skill.name == name).unwrap();
        assert!(of("ferrus").builtin);
        assert!(of("mine").source.is_none() && of("mine").problem.is_none());
        assert!(of("odd").problem.is_some());
        assert!(of("long").problem.is_some());
        assert!(store.remove("ferrus").is_err());
        assert!(store.remove("../mine").is_err());
        store.remove("mine").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_written_through_a_link() {
        let (dir, store) = store();
        let outside = dir.path().join("outside");
        fs::create_dir_all(outside.join("demo")).unwrap();
        fs::create_dir_all(store.skills.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &store.skills).unwrap();
        assert!(store.write(URL, &demo("One")).is_err());
        assert!(store.remove("demo").is_err());
        assert!(outside.join("demo").is_dir());
    }
}
