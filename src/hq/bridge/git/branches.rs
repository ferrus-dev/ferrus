//! The branches of the repository, and the way to another one or to a new one.

use super::{head, line, place, work::Job};
use crate::git;
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{Branch, Branches, GitName, GitNameKind, Upstream};
use std::{collections::HashSet, path::Path};

/// Of each kind. The rest is not listed.
const BRANCHES: usize = 500;
const LOCAL: &str = "refs/heads/";
const REMOTE: &str = "refs/remotes/";
const TAG: &str = "refs/tags/";
const FIELDS: &str = "--format=%(refname)%00%(symref)%00%(committerdate:iso-strict)%00%(upstream)%00%(upstream:track,nobracket)%00%(worktreepath)%00%(contents:subject)";

pub(in crate::hq::bridge) fn read(root: &Path) -> Result<Branches> {
    ensure!(
        git::run(root, &["rev-parse", "--git-dir"], &[])?.0,
        "The branches can be shown once the project has a Git repository"
    );
    let current = place(root)?.branch;
    let (mut local, more) = list(root, LOCAL)?;
    for branch in &mut local {
        // This worktree is the one that everybody sees.
        branch
            .worktree
            .take_if(|_| current.as_ref() == Some(&branch.name));
    }
    let followed = local.iter().filter_map(|branch| branch.upstream.as_ref());
    let followed: HashSet<_> = followed.map(|there| &there.name).collect();
    let (mut remote, more_remote) = list(root, REMOTE)?;
    remote.retain(|branch| !followed.contains(&branch.name));
    Ok(Branches {
        current,
        local,
        remote,
        more: more || more_remote,
    })
}

/// The branches in one place, the last changed first, and whether there are more.
fn list(root: &Path, place: &str) -> Result<(Vec<Branch>, bool)> {
    let count = format!("--count={}", BRANCHES + 1);
    let arguments = ["for-each-ref", "--sort=-committerdate", &count, FIELDS];
    let output = git::output(root, &[&arguments[..], &[place]].concat())?;
    let output = String::from_utf8_lossy(&output);
    let more = output.lines().count() > BRANCHES;
    let branches = output.lines().take(BRANCHES).filter_map(|line| {
        let mut fields = line.splitn(7, '\0');
        let mut field = || fields.next().unwrap_or_default();
        let (name, target, written_at, upstream) = (field(), field(), field(), field());
        let (distance, worktree, subject) = (field(), field(), field());
        let name = name.strip_prefix(place)?;
        // Such as `origin/HEAD`, another name of a branch in this list.
        target.is_empty().then(|| Branch {
            name: name.to_owned(),
            written_at: written_at.to_owned(),
            subject: subject.to_owned(),
            upstream: follows(upstream, distance),
            worktree: Some(worktree.to_owned()).filter(|path| !path.is_empty()),
        })
    });
    Ok((branches.collect(), more))
}

/// `distance` is such as `ahead 1, behind 2`, or `gone` when the server has removed the branch.
fn follows(upstream: &str, distance: &str) -> Option<Upstream> {
    let name = [REMOTE, LOCAL].into_iter();
    let name = name.filter_map(|place| upstream.strip_prefix(place)).next();
    let count = |word: &str| {
        let mut parts = distance.split(", ");
        let count = parts.find_map(|part| part.strip_prefix(word)?.trim().parse().ok());
        count.unwrap_or(0)
    };
    name.filter(|_| distance != "gone").map(|name| Upstream {
        name: name.to_owned(),
        ahead: count("ahead"),
        behind: count("behind"),
    })
}

/// Check out a branch. One of a server gets a branch here that follows it.
pub(super) async fn switch(job: &Job, to: GitName) -> Result<String> {
    let full = full_name(&to);
    let GitName { kind, name } = to;
    let _files = job.files().await?;
    let wanted = full.clone();
    let (own, is_current) = job
        .ask(move |root| {
            ensure!(
                exists(root, &wanted)?,
                "This branch does not exist any more"
            );
            let own = match kind {
                GitNameKind::Branch => name,
                GitNameKind::Remote => own_name(root, &name)?,
                GitNameKind::Tag => bail!("A tag is not a branch. Create a branch from it."),
            };
            let is_current = is_at(root, &own)?;
            if !is_current {
                keep_commit(root)?;
            }
            Ok((own, is_current))
        })
        .await?;
    if is_current {
        return Ok(format!("{own} is checked out already."));
    }

    let mut arguments = SWITCH.to_vec();
    match kind == GitNameKind::Remote {
        true => arguments.extend(["--create", &own, "--track", &full]),
        false => arguments.extend(["--no-guess", &own]),
    }
    let said = match full.strip_prefix(REMOTE) {
        Some(there) => format!("Switched to {own}, a new branch that follows {there}."),
        None => format!("Switched to {own}."),
    };
    go(job, &arguments, &own, said).await
}

/// Make a branch where another one is, or at the commit that is checked out, and check it out.
pub(super) async fn create(job: &Job, name: &str, from: Option<GitName>) -> Result<String> {
    let name = name.trim().to_owned();
    let start = from.as_ref().map(full_name);
    let _files = job.files().await?;
    let (own, begin) = (name.clone(), start.clone());
    job.ask(move |root| {
        check_new(root, &own, begin.as_deref())?;
        match begin {
            Some(_) => keep_commit(root),
            None => Ok(()),
        }
    })
    .await?;

    let mut arguments = SWITCH.to_vec();
    // A branch that follows the one it began from would be pushed there.
    arguments.extend(["--no-track", "--create", &name]);
    arguments.extend(start.as_deref());
    let said = match from {
        Some(from) => format!("Created {name} from {}, and switched to it.", from.name),
        None => format!("Created {name}, and switched to it."),
    };
    go(job, &arguments, &name, said).await
}

/// Whether a branch with this name can be made, at this place if there is one.
pub(super) fn check_new(root: &Path, name: &str, from: Option<&str>) -> Result<()> {
    ensure!(!name.is_empty(), "A branch needs a name");
    // Git would also take the name of a place, such as `@{-1}`, and answer with another one. A
    // single `@` it takes, and reads as the commit that is checked out ever after.
    let known = line(root, &["check-ref-format", "--branch", name])?;
    ensure!(
        known.as_deref() == Some(name) && name != "@",
        "\"{name}\" cannot be the name of a branch. Spaces, two dots in a row, and the signs ~ ^ : ? * [ \\ are not allowed in it."
    );
    ensure!(
        !exists(root, &format!("{LOCAL}{name}"))?,
        "There is a branch {name} already"
    );
    if let Some(from) = from {
        ensure!(
            exists(root, from)?,
            "The branch to begin from does not exist any more"
        );
    }
    Ok(())
}

/// Ignored files, such as `.env`, are of the user as well. Git would write over them.
const SWITCH: [&str; 3] = ["switch", "--quiet", "--no-overwrite-ignore"];

/// The result is `said`, and what else the user has to know.
async fn go(job: &Job, arguments: &[&str], to: &str, said: String) -> Result<String> {
    let settings = job.root.join("ferrus.toml");
    let had_settings = settings.is_file();
    let to = to.to_owned();
    let is_there = move |root: &Path| is_at(root, &to);
    job.git_whole(arguments, is_there).await?;
    Ok(match had_settings && !settings.is_file() {
        true => format!(
            "{said} It has no ferrus.toml, and without that file Nano cannot work on tasks."
        ),
        false => said,
    })
}

fn is_at(root: &Path, branch: &str) -> Result<bool> {
    let current = line(root, &["symbolic-ref", "--quiet", "HEAD"])?;
    let current = current.as_deref().and_then(|name| name.strip_prefix(LOCAL));
    Ok(current == Some(branch))
}

/// A name that nothing else can have.
pub(super) fn full_name(name: &GitName) -> String {
    let place = match name.kind {
        GitNameKind::Branch => LOCAL,
        GitNameKind::Remote => REMOTE,
        GitNameKind::Tag => TAG,
    };
    format!("{place}{}", name.name)
}

pub(super) fn exists(root: &Path, full_name: &str) -> Result<bool> {
    let show = ["show-ref", "--verify", "--quiet", full_name];
    Ok(git::run(root, &show, &[])?.0)
}

/// The name that a branch of a server gets here.
pub(super) fn own_name(root: &Path, name: &str) -> Result<String> {
    let remotes = git::output(root, &["remote"])?;
    let remotes = String::from_utf8_lossy(&remotes);
    let own = remotes
        .lines()
        .filter_map(|remote| name.strip_prefix(remote)?.strip_prefix('/'))
        // The name of a server can have a slash as well.
        .min_by_key(|own| own.len());
    let own = own.context("The server of this branch is not known any more")?;
    ensure!(
        !exists(root, &format!("{LOCAL}{own}"))?,
        "You have a branch {own} already, which does not follow {name}"
    );
    Ok(own.to_owned())
}

/// Without a branch, a tag, or a server that has it, nobody would find the present commit again.
fn keep_commit(root: &Path) -> Result<()> {
    if place(root)?.branch.is_some() {
        return Ok(());
    }
    match head(root)? {
        Some(id) => keep(root, &id),
        None => Ok(()),
    }
}

/// The same for any commit.
pub(super) fn keep(root: &Path, id: &str) -> Result<()> {
    let contains = format!("--contains={id}");
    let arguments = [
        "for-each-ref",
        "--count=1",
        "--format=%(refname)",
        &contains,
    ];
    let holders = [LOCAL, REMOTE, TAG];
    let holder = line(root, &[&arguments[..], &holders].concat())?;
    ensure!(
        holder.is_some(),
        "The commit that is checked out is on no branch, and would be lost. Create a branch for it first."
    );
    Ok(())
}
