//! The files that differ from the last commit, and a commit of those that the user chooses.

use super::{line, work::Job};
use crate::{
    git,
    hq::bridge::{changes::PATCH_OPTIONS, project::readable_patch},
    server::tools::approve::TemporaryIntegrationIndex,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{ChangeKind, ChangedFile, PATCH_BYTES, Uncommitted};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Command,
    time::UNIX_EPOCH,
};

/// The rest is neither listed nor committed.
const FILES: usize = 5_000;
pub(super) const MESSAGE_BYTES: usize = 16 * 1024;
/// The runtime files of Ferrus, which a project ignores unless somebody has changed that.
const OWN: &str = ".ferrus";
/// Paths come from the input, and mean only themselves.
const PATHS: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

/// The files of the user beside a copy of the index, which knows the new ones as well. The index of
/// the user stays as it is.
struct Listing {
    top: PathBuf,
    index: TemporaryIntegrationIndex,
    /// The last commit, or an empty tree.
    base: String,
}

impl Listing {
    fn of(root: &Path) -> Result<Self> {
        let top = top(root)?;
        let index = TemporaryIntegrationIndex::new();
        let path = line(&top, &["rev-parse", "--git-path", "index"])?;
        let path = top.join(path.context("Git has no index")?);
        // Without one nothing was ever added. A copy also keeps what Git knows about the present
        // files, so that it does not read all of them.
        if path.is_file() {
            copy(&path, index.path()).context("Cannot read the index of Git")?;
        }
        let head = ["rev-parse", "--verify", "--quiet", "HEAD^{tree}"];
        let empty = ["hash-object", "-t", "tree", "--stdin"];
        let base = match line(&top, &head)? {
            Some(tree) => Some(tree),
            None => line(&top, &empty)?,
        };
        let base = base.context("Git does not know its last commit")?;
        let listing = Self { top, index, base };
        let new = untracked(&listing.top)?;
        if !new.is_empty() {
            let add = ["--literal-pathspecs", "add", "--intent-to-add"];
            let command = listing.git(&[&add[..], &PATHS].concat());
            let (added, _) = git::finish(command, &joined(&new))?;
            ensure!(added, "Git cannot read the new files");
        }
        Ok(listing)
    }

    fn git(&self, arguments: &[&str]) -> Command {
        let mut command = git::command(&self.top, arguments);
        command.env("GIT_INDEX_FILE", self.index.path());
        command
    }

    fn diff(&self, form: &[&str]) -> Command {
        let mut arguments = vec!["-c", "core.quotepath=false", "diff"];
        arguments.extend(form);
        arguments.extend(PATCH_OPTIONS);
        arguments.extend(["--submodule=short", "--ignore-submodules=dirty"]);
        arguments.extend([&*self.base, "--"]);
        self.git(&arguments)
    }

    fn files(&self) -> Result<Vec<ChangedFile>> {
        let (listed, output) = git::finish(self.diff(&["--raw", "-z"]), &[])?;
        ensure!(listed, "Git cannot compare the files with the last commit");
        let output = String::from_utf8_lossy(&output);
        let mut fields = output.split_terminator('\0');
        let mut files = Vec::<ChangedFile>::new();
        // Such as `:100644 100644 96cc558 0000000 M`, and then one path or two.
        while let Some(change) = fields.next() {
            let letter = change
                .rsplit(' ')
                .next()
                .and_then(|kind| kind.chars().next());
            let mut path = || Some(fields.next()?.to_owned());
            let first = path().context("Git named no file")?;
            let (kind, from, path) = match letter {
                Some('A') => (ChangeKind::Added, None, first),
                Some('D') => (ChangeKind::Deleted, None, first),
                Some('R') => {
                    let to = path().context("Git named no file")?;
                    (ChangeKind::Renamed, Some(first), to)
                }
                _ => (ChangeKind::Changed, None, first),
            };
            // Git names a file twice while it is in a conflict.
            if files.last().is_none_or(|last| last.path != path) {
                files.push(ChangedFile {
                    state: state(&self.top, &path),
                    kind,
                    from,
                    path,
                });
            }
        }
        Ok(files)
    }
}

pub(in crate::hq::bridge) fn read(root: &Path) -> Result<Uncommitted> {
    let listing = Listing::of(root)?;
    let mut files = listing.files()?;
    let more = files.len() > FILES;
    files.truncate(FILES);
    let patch = git::beginning(listing.diff(&["--patch"]), PATCH_BYTES + 1)?;
    let (patch, cut) = readable_patch(&String::from_utf8_lossy(&patch), PATCH_BYTES);
    let folder = line(root, &["rev-parse", "--show-prefix"])?.unwrap_or_default();
    Ok(Uncommitted {
        folder,
        files,
        more,
        patch,
        cut,
    })
}

/// What changed in some of the files, up to `limit` bytes.
pub(super) fn patch_of(root: &Path, files: &[&ChangedFile], limit: usize) -> Result<String> {
    if files.is_empty() {
        return Ok(String::new());
    }

    let listing = Listing::of(root)?;
    let mut command = listing.diff(&["--patch"]);
    command.env("GIT_LITERAL_PATHSPECS", "1");
    for file in files {
        command.args(&file.from).arg(&file.path);
    }
    let patch = git::beginning(command, limit)?;
    Ok(String::from_utf8_lossy(&patch).into_owned())
}

pub(super) fn count(root: &Path) -> Result<usize> {
    Ok(Listing::of(root)?.files()?.len())
}

/// Commit the files as they are, whatever is in the index. The rest of the index stays.
pub(super) async fn commit(job: &Job, files: Vec<ChangedFile>, message: &str) -> Result<String> {
    let message = message.trim();
    ensure!(!message.is_empty(), "A commit needs a message");
    ensure!(
        message.len() <= MESSAGE_BYTES,
        "The message is longer than {} KB",
        MESSAGE_BYTES / 1024
    );
    ensure!(!files.is_empty(), "Choose the files to commit");

    let _files = job.files().await?;
    let count = files.len();
    let (top, paths, new) = job.ask(move |root| prepare(root, files)).await?;
    let paths_of = |command: &[&'static str]| [&["--literal-pathspecs"], command, &PATHS].concat();
    if !new.is_empty() {
        let add = paths_of(&["add", "--intent-to-add"]);
        job.git(&top, &add, joined(&new)).await?;
    }
    let message = format!("--message={message}");
    // Git would take a line that begins with `#` out of a message that somebody has edited.
    let commit = ["--literal-pathspecs", "commit", "--quiet", "--only"];
    let commit = [&commit[..], &["--cleanup=whitespace", &message], &PATHS].concat();
    let committed = job.git(&top, &commit, joined(&paths)).await;
    if committed.is_err() && !new.is_empty() {
        // The index is again as the user left it. This does not depend on what went wrong.
        let forget = paths_of(&["reset", "--quiet"]);
        let top = top.clone();
        let forgotten = job.ask(move |_| git::run(&top, &forget, &joined(&new)));
        if !forgotten.await?.0 {
            tracing::warn!("new files stay in the index of Git after a failed commit");
        }
    }
    committed?;

    let id = job.ask(|root| line(root, &["rev-parse", "--short=8", "HEAD"]));
    let id = id.await?.unwrap_or_default();
    Ok(match count {
        1 => format!("Committed 1 file as {id}."),
        count => format!("Committed {count} files as {id}."),
    })
}

type Prepared = (PathBuf, Vec<String>, Vec<String>);

/// The paths to commit, and those of them that Git does not know yet.
fn prepare(root: &Path, files: Vec<ChangedFile>) -> Result<Prepared> {
    let top = top(root)?;
    let changed = files.iter().find(|file| {
        let is_back = |from: &String| top.join(from).symlink_metadata().is_ok();
        state(&top, &file.path) != file.state || file.from.as_ref().is_some_and(is_back)
    });
    if let Some(ChangedFile { path, .. }) = changed {
        anyhow::bail!(
            "{path} has changed since you saw it here. Look at it again, and commit then."
        );
    }

    let paths: Vec<_> = files
        .into_iter()
        .flat_map(|file| file.from.into_iter().chain([file.path]))
        .collect();
    let unknown: HashSet<_> = untracked(&top)?.into_iter().collect();
    let new = paths.iter().filter(|path| unknown.contains(*path));
    let new = new.cloned().collect();
    Ok((top, paths, new))
}

/// The copy is as old as the index. Git reads a file again when it is not older than the index, since a change
/// within the same second may leave its time and size as they were. A copy with a later time would hide the change.
fn copy(index: &Path, copy: &Path) -> std::io::Result<()> {
    let written = index.metadata()?.modified()?;
    std::fs::copy(index, copy)?;
    let copy = std::fs::File::options().write(true).open(copy)?;
    copy.set_modified(written)
}

/// The project can be a folder of a repository.
pub(super) fn top(root: &Path) -> Result<PathBuf> {
    let top = line(root, &["rev-parse", "--show-toplevel"])?;
    let top = top.context("The files can be compared once the project has a Git repository")?;
    Ok(top.into())
}

/// The files that Git neither knows nor ignores.
fn untracked(top: &Path) -> Result<Vec<String>> {
    let arguments = ["ls-files", "-z", "--others", "--exclude-standard"];
    let output = git::output(top, &arguments)?;
    let output = String::from_utf8_lossy(&output);
    // A repository inside of this one ends with a slash, and is not a file of it.
    let files = output.split_terminator('\0').filter(|path| {
        let is_own = path.split('/').any(|part| part == OWN);
        !path.ends_with('/') && !is_own
    });
    Ok(files.map(str::to_owned).collect())
}

fn joined(paths: &[String]) -> Vec<u8> {
    paths.join("\0").into_bytes()
}

/// Another content has another time or size, as Git itself assumes.
fn state(top: &Path, path: &str) -> String {
    let Ok(file) = top.join(path).symlink_metadata() else {
        return "gone".into();
    };
    let time = file.modified().ok();
    let time = time.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let time = time.unwrap_or_default().as_nanos();
    format!("{} {time}", file.len())
}
