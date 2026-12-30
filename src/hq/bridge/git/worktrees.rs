//! The worktrees of the repository: folders that have a branch of it checked out each.

use super::{branches, line, place, run::Stopped, uncommitted::top, work::Job};
use crate::{git, project::LocalProjectRef};
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{GitName, GitNameKind, Worktree, WorktreeKind, WorktreeStart, Worktrees};
use std::path::{Path, PathBuf};

/// Where the worktrees of tasks are, in the data directory of their project.
const TASKS: &str = "worktrees";

/// What Git says about one of them.
#[derive(Debug, Default, PartialEq)]
struct Entry {
    path: PathBuf,
    /// The commit, which is all zeros before the first one.
    head: String,
    /// `None` when a commit is checked out and not a branch.
    branch: Option<String>,
    /// The repository itself, without files.
    is_bare: bool,
    /// Why Git keeps it, which may be empty.
    locked: Option<String>,
}

fn entries(root: &Path) -> Result<Vec<Entry>> {
    let output = git::output(root, &["worktree", "list", "--porcelain"])?;
    Ok(parse(&String::from_utf8_lossy(&output)))
}

/// Each begins with its path. The first is the main one.
fn parse(list: &str) -> Vec<Entry> {
    let mut entries = Vec::<Entry>::new();
    for line in list.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        if word == "worktree" {
            entries.push(Entry {
                path: rest.into(),
                ..Entry::default()
            });
            continue;
        }
        let Some(entry) = entries.last_mut() else {
            continue;
        };
        match word {
            "branch" => {
                let name = rest.strip_prefix("refs/heads/").unwrap_or(rest);
                entry.branch = Some(name.to_owned());
            }
            "HEAD" => entry.head = rest.to_owned(),
            "bare" => entry.is_bare = true,
            "locked" => entry.locked = Some(rest.to_owned()),
            _ => {}
        }
    }
    entries
}

/// `data_dir` is that of the project. Those of the others are beside it.
pub(in crate::hq::bridge) fn read(root: &Path, data_dir: &Path) -> Result<Worktrees> {
    let here = real(&top(root)?);
    let folder = line(root, &["rev-parse", "--show-prefix"])?.unwrap_or_default();
    let entries = entries(root)?;
    let main = entries.first().context("Git named no worktree")?;
    let name = main.path.file_name().unwrap_or_default().to_string_lossy();
    let beside = main.path.parent().unwrap_or(&main.path);
    let projects = projects(data_dir);

    let list = entries.iter().enumerate();
    let list = list.filter(|(_, entry)| !entry.is_bare);
    let list = list.map(|(index, entry)| {
        let task = task(&real(&entry.path), &projects);
        Worktree {
            path: entry.path.to_string_lossy().into_owned(),
            branch: entry.branch.clone(),
            kind: match (index, task) {
                (0, _) => WorktreeKind::Main,
                (_, Some((project, id))) => WorktreeKind::Task { project, id },
                _ => WorktreeKind::Linked,
            },
            is_here: real(&entry.path) == here,
            project: project_in(&entry.path.join(&folder)),
            locked: entry.locked.clone(),
            gone: !entry.path.exists(),
        }
    });
    Ok(Worktrees {
        list: list.collect(),
        beside: beside.to_string_lossy().into_owned(),
        name: name.strip_suffix(".git").unwrap_or(&name).to_owned(),
        base: base(root)?,
        folder,
    })
}

/// The branch that others of the server begin at, if Git knows it.
fn base(root: &Path) -> Result<Option<GitName>> {
    let Some(remote) = place(root)?.remote else {
        return Ok(None);
    };
    let name = format!("refs/remotes/{remote}/HEAD");
    let name = line(root, &["symbolic-ref", "--quiet", &name])?;
    let name = name.as_deref();
    let name = name.and_then(|name| name.strip_prefix("refs/remotes/"));
    Ok(name.map(|name| GitName {
        kind: GitNameKind::Remote,
        name: name.to_owned(),
    }))
}

/// The data directories of all projects.
fn projects(data_dir: &Path) -> PathBuf {
    let data_dir = real(data_dir);
    data_dir.parent().unwrap_or(&data_dir).to_owned()
}

/// The project and the ID of the task that a worktree is for.
fn task(path: &Path, projects: &Path) -> Option<(String, String)> {
    let mut parts = path.strip_prefix(projects).ok()?.components();
    let mut part = || Some(parts.next()?.as_os_str().to_string_lossy().into_owned());
    let (project, kind, task) = (part()?, part()?, part()?);
    (kind == TASKS).then_some((project, task))
}

/// The ID of the Ferrus project in a folder.
fn project_in(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join(".ferrus/project.toml")).ok()?;
    let reference: LocalProjectRef = toml::from_str(&text).ok()?;
    Some(reference.project_id)
}

/// Without links, and in one form on Windows, where Git writes a path in another one. A folder that is gone keeps
/// its name in the folder that it was in.
fn real(path: &Path) -> PathBuf {
    let gone = || {
        let (parent, name) = path.parent().zip(path.file_name())?;
        Some(parent.canonicalize().ok()?.join(name))
    };
    path.canonicalize()
        .ok()
        .or_else(gone)
        .unwrap_or_else(|| path.to_owned())
}

/// Make a folder with a branch checked out in it.
pub(super) async fn create(job: &Job, path: &str, start: WorktreeStart) -> Result<String> {
    let path = path.trim().to_owned();
    let (folder, data_dir) = (PathBuf::from(&path), job.data_dir.clone());
    job.ask(move |root| {
        ensure!(
            super::head(root)?.is_some(),
            "The repository has no commit yet. Commit something first."
        );
        check_folder(&folder, &entries(root)?, &projects(&data_dir))
    })
    .await?;

    let mut arguments = vec!["worktree", "add"];
    let (own, full, begin);
    let (branch, is_new) = match start {
        WorktreeStart::Branch { of } => {
            full = branches::full_name(&of);
            let wanted = full.clone();
            let is_new = of.kind == GitNameKind::Remote;
            own = job
                .ask(move |root| {
                    ensure!(
                        branches::exists(root, &wanted)?,
                        "This branch does not exist any more"
                    );
                    match is_new {
                        // This refuses a name that a branch here has already, so that `undo` can
                        // only delete what is made here.
                        true => branches::own_name(root, &of.name),
                        false => Ok(of.name),
                    }
                })
                .await?;
            match is_new {
                true => arguments.extend(["--track", "-b", &own, &path, &full]),
                false => arguments.extend([&*path, &own]),
            }
            (&own, is_new)
        }
        WorktreeStart::New { name, from } => {
            own = name.trim().to_owned();
            begin = from.as_ref().map(branches::full_name);
            let (name, from) = (own.clone(), begin.clone());
            job.ask(move |root| branches::check_new(root, &name, from.as_deref()))
                .await?;
            // As for a new branch in this folder, it follows nothing until it is pushed.
            arguments.extend(["--no-track", "-b", &own, &path]);
            arguments.extend(begin.as_deref());
            (&own, true)
        }
    };

    let created = job.git(&job.root, &arguments, Vec::new()).await;
    if let Err(error) = created {
        let (folder, branch) = (PathBuf::from(&path), branch.clone());
        let is_there = job.ask(move |root| undo(root, &folder, &branch, is_new));
        match is_there.await? {
            false => return Err(error),
            // Only the hooks of the user were left.
            true if error.is::<Stopped>() => {}
            true => {
                bail!("{path} is there, but a hook of the repository failed. It said:\n{error}")
            }
        }
    }
    Ok(format!("Created {path} with {branch}."))
}

/// After a failure, whether the worktree is there all the same. Without it a branch that was made for
/// it goes as well: Git leaves it behind.
fn undo(root: &Path, folder: &Path, branch: &str, is_new: bool) -> Result<bool> {
    let known = entries(root)?;
    if known.iter().any(|entry| real(&entry.path) == real(folder)) {
        return Ok(true);
    }
    // It was not there before, and has nothing that its beginning does not have.
    if is_new && branches::exists(root, &format!("refs/heads/{branch}"))? {
        git::run(root, &["branch", "--quiet", "-D", "--", branch], &[])?;
    }
    Ok(false)
}

fn check_folder(folder: &Path, known: &[Entry], projects: &Path) -> Result<()> {
    ensure!(folder.is_absolute(), "The folder needs its whole path");
    let (parent, name) = folder
        .parent()
        .zip(folder.file_name())
        .context("The folder needs a name")?;
    let parent = parent
        .canonicalize()
        .with_context(|| format!("The folder {} does not exist", parent.display()))?;
    let real = parent.join(name);
    let is_empty = std::fs::read_dir(&real).is_ok_and(|mut files| files.next().is_none());
    ensure!(
        is_empty || real.symlink_metadata().is_err(),
        "There is something in {} already. Choose another place.",
        folder.display()
    );
    ensure!(
        !known.iter().any(|entry| self::real(&entry.path) == real),
        "Git still knows a worktree at {}, which was deleted or moved. Forget it first.",
        folder.display()
    );
    let around = known
        .iter()
        .find(|entry| real.starts_with(self::real(&entry.path)));
    if let Some(around) = around {
        // Git would take it for new files there.
        bail!(
            "The folder would be inside of {}, which is a worktree itself. Choose another place.",
            around.path.display()
        );
    }
    ensure!(
        !real.starts_with(projects),
        "Ferrus keeps its own files there. Choose another place."
    );
    Ok(())
}

/// Delete the folder. Its branch stays, and Git keeps the folder when something in it is not
/// committed.
pub(super) async fn remove(job: &Job, path: &str) -> Result<String> {
    let (wanted, data_dir) = (path.to_owned(), job.data_dir.clone());
    let branch = job.ask(move |root| check_removal(root, &data_dir, &wanted));
    let branch = branch.await?;
    let gone = path.to_owned();
    let is_gone = move |root: &Path| {
        let known = entries(root)?;
        Ok(known.iter().all(|entry| entry.path != Path::new(&gone)))
    };
    let arguments = ["worktree", "remove", path];
    job.git_whole(&arguments, is_gone).await?;
    Ok(match branch {
        Some(branch) => format!("Removed {path}. The branch {branch} is still there."),
        None => format!("Removed {path}."),
    })
}

/// The branch of a worktree that may go. An error says why it may not.
pub(in crate::hq::bridge) fn check_removal(
    root: &Path,
    data_dir: &Path,
    path: &str,
) -> Result<Option<String>> {
    let list = read(root, data_dir)?.list;
    let worktree = list.iter().find(|worktree| worktree.path == path);
    let worktree = worktree.context("This worktree does not exist any more")?;
    match &worktree.kind {
        WorktreeKind::Main => bail!("This folder has the repository itself, and stays"),
        WorktreeKind::Task { id, .. } => {
            bail!("Nano works on {id} in this folder. It goes when the task is done.")
        }
        WorktreeKind::Linked => {}
    }
    ensure!(
        !worktree.is_here,
        "This project is in the folder. Remove it from another worktree."
    );
    // Git often ignores such a folder, and would delete it with all that is not committed there.
    let folder = real(Path::new(path));
    let mut others = list
        .iter()
        .filter(|other| other.path != path && !other.gone);
    if let Some(inside) = others.find(|other| real(Path::new(&other.path)).starts_with(&folder)) {
        bail!(
            "Another worktree is in this folder: {}. Remove that one first.",
            inside.path
        );
    }
    // The project would be gone, and nothing would remove the folders of its tasks.
    let begun = list.iter().filter_map(|other| match &other.kind {
        WorktreeKind::Task { project, id } if worktree.project.as_ref() == Some(project) => {
            Some(&**id)
        }
        _ => None,
    });
    let begun = begun.collect::<Vec<_>>().join(", ");
    ensure!(
        begun.is_empty(),
        "Nano has begun {begun} in the project of this folder. Finish that first, or reset it."
    );
    if let Some(reason) = &worktree.locked {
        let reason = match reason.is_empty() {
            true => String::new(),
            false => format!(" ({reason})"),
        };
        bail!("The worktree is locked{reason}. Unlock it in a terminal first.");
    }
    // This holds for a folder that is gone as well: Git still knows its commit.
    let entries = entries(root)?;
    let entry = entries.iter().find(|entry| entry.path == Path::new(path));
    if let Some(entry) = entry
        && entry.branch.is_none()
        && entry.head.bytes().any(|digit| digit != b'0')
    {
        branches::keep(root, &entry.head)?;
    }
    if !worktree.gone {
        // Git asks the same before it deletes a folder.
        let changed = ["status", "--porcelain", "--ignore-submodules=none"];
        ensure!(
            git::output(Path::new(path), &changed)?.is_empty(),
            "Something in {path} is not committed. Commit it there, or delete it."
        );
    }
    Ok(worktree.branch.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_git_is_read() {
        let list = "worktree /a/shop.git\nbare\n\nworktree /a/with space\nHEAD 1\n\
            branch refs/heads/feat/x\n\nworktree /a/b\nHEAD 1\ndetached\nlocked on a disk\n\n\
            worktree /a/c\nHEAD 1\ndetached\nlocked\nprunable gitdir file points away\n";
        let entry = |path: &str| Entry {
            path: path.into(),
            head: "1".into(),
            ..Entry::default()
        };
        let expected = [
            Entry {
                is_bare: true,
                head: String::new(),
                ..entry("/a/shop.git")
            },
            Entry {
                branch: Some("feat/x".into()),
                ..entry("/a/with space")
            },
            Entry {
                locked: Some("on a disk".into()),
                ..entry("/a/b")
            },
            Entry {
                locked: Some(String::new()),
                ..entry("/a/c")
            },
        ];
        assert_eq!(parse(list), expected);
    }

    #[test]
    fn the_folders_of_tasks_are_known_in_every_project() {
        let task = |path: &str| task(Path::new(path), Path::new("/home/projects"));
        let found = task("/home/projects/shop-1/worktrees/t-003");
        assert_eq!(found, Some(("shop-1".into(), "t-003".into())));
        assert!(task("/home/projects/shop-1/logs/t-003").is_none());
        assert!(task("/home/work/shop-1/worktrees/t-003").is_none());
    }
}
