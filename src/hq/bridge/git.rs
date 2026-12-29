//! The Git history of the project, read on request, and what Git does for the user.

mod branches;
mod message;
mod run;
mod synchronize;
mod uncommitted;
mod work;
mod worktrees;

pub(super) use branches::read as branches;
pub(super) use message::suggest as suggest_message;
pub(super) use uncommitted::read as uncommitted;
pub(super) use work::{Order, Work};
pub(super) use worktrees::{check_removal, read as worktrees};

use super::{changes::PATCH_OPTIONS, project::readable_patch};
use crate::git;
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{
    Commit, CommitDetails, GitHistory, GitName, GitNameKind, PATCH_BYTES, Upstream,
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// How many commits one answer has.
const COMMITS: usize = 100;
/// Commits beyond these are not marked as missing on the server.
const UNPUSHED: usize = 10_000;
/// Git ends each field with a NUL, which no part of a commit can have.
const FIELDS: &str = "--format=%H%x00%P%x00%aN%x00%aE%x00%aI%x00%s";
const FIELD_COUNT: usize = 6;

/// Commits after the first `skip` ones, from `head` or from what is checked out now.
pub(super) fn history(root: &Path, head: Option<String>, skip: usize) -> Result<GitHistory> {
    ensure!(
        git::run(root, &["rev-parse", "--git-dir"], &[])?.0,
        "The history can be shown once the project has a Git repository"
    );
    let (head, uncommitted) = match head {
        Some(head) => (Some(object_id(head)?), 0),
        None => {
            // The commits can be shown without it.
            let count = uncommitted::count(root).unwrap_or_else(|error| {
                tracing::warn!(?error, "cannot compare the files with the last commit");
                0
            });
            (self::head(root)?, count)
        }
    };
    let place = place(root)?;
    let history = GitHistory {
        branch: place.branch,
        upstream: place.upstream,
        remote: place.remote,
        uncommitted,
        ..GitHistory::default()
    };
    let Some(head) = head else {
        return Ok(history);
    };

    let mut commits = log(root, &head, skip, COMMITS + 1)?;
    let more = commits.len() > COMMITS;
    commits.truncate(COMMITS);
    Ok(GitHistory {
        head: Some(head),
        commits,
        more,
        ..history
    })
}

fn head(root: &Path) -> Result<Option<String>> {
    line(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
}

/// The branch of the user, and its server.
struct Place {
    /// Whether there is a commit.
    head: bool,
    branch: Option<String>,
    upstream: Option<Upstream>,
    /// The branch follows another one of this repository.
    follows_local: bool,
    /// The server of the branch, or else the usual or the only one.
    remote: Option<String>,
}

fn place(root: &Path) -> Result<Place> {
    let branch = line(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    let own = match &branch {
        Some(branch) => {
            let setting = format!("branch.{branch}.remote");
            line(root, &["config", "--get", &setting])?
        }
        None => None,
    };
    let follows_local = own.as_deref() == Some(".");
    let remotes = String::from_utf8_lossy(&git::output(root, &["remote"])?).into_owned();
    let remotes: Vec<_> = remotes.lines().collect();
    let remote = own.filter(|name| remotes.contains(&&**name)).or_else(|| {
        let usual = remotes.iter().find(|name| **name == "origin");
        let only = remotes.first().filter(|_| remotes.len() == 1);
        usual.or(only).map(|name| (*name).to_owned())
    });
    Ok(Place {
        head: head(root)?.is_some(),
        upstream: upstream(root)?,
        follows_local,
        remote,
        branch,
    })
}

/// One commit with its whole message and what it changed. `id` comes from the frontend.
pub(super) fn commit(root: &Path, id: String) -> Result<CommitDetails> {
    let id = object_id(id)?;
    let commit = log(root, &id, 0, 1)?.pop();
    let commit = commit.context("This commit does not exist")?;
    let message = ["log", "-1", "--no-show-signature", "--encoding=UTF-8"];
    let body = git::output(root, &[&message[..], &["--format=%b", &id, "--"]].concat())?;

    let mut arguments = vec!["-c", "core.quotepath=false", "diff-tree", "-p"];
    arguments.extend(PATCH_OPTIONS);
    match commit.parents.first() {
        Some(parent) => arguments.push(parent),
        None => arguments.extend(["--root", "--no-commit-id"]),
    }
    arguments.extend([&*id, "--"]);
    // With one byte more than fits, the end is cut at a whole line.
    let patch = git::beginning(git::command(root, &arguments), PATCH_BYTES + 1)?;
    let (patch, cut) = readable_patch(&String::from_utf8_lossy(&patch), PATCH_BYTES);
    Ok(CommitDetails {
        body: String::from_utf8_lossy(&body).trim().to_owned(),
        commit,
        patch,
        cut,
    })
}

/// Git would take another text for an option or for a name.
fn object_id(id: String) -> Result<String> {
    let is_id = matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    ensure!(is_id, "This is not the ID of a commit");
    Ok(id)
}

/// The one line that Git prints, or `None` when it says that there is none.
fn line(root: &Path, arguments: &[&str]) -> Result<Option<String>> {
    let (found, output) = git::run(root, arguments, &[])?;
    let output = String::from_utf8_lossy(&output).trim().to_owned();
    Ok(Some(output).filter(|output| found && !output.is_empty()))
}

fn log(root: &Path, head: &str, skip: usize, count: usize) -> Result<Vec<Commit>> {
    let (skip, count) = (format!("--skip={skip}"), format!("--max-count={count}"));
    let mut arguments = vec!["log", "-z", "--no-show-signature", "--encoding=UTF-8"];
    arguments.extend([FIELDS, &skip, &count, head, "--"]);
    let output = git::output(root, &arguments)?;
    let output = String::from_utf8_lossy(&output);
    let fields: Vec<_> = output.split_terminator('\0').collect();
    let mut names = names(root)?;
    let unpushed = unpushed(root, head)?;
    let (commits, _) = fields.as_chunks::<FIELD_COUNT>();
    let commits = commits.iter().map(|commit| {
        let [id, parents, author, email, written_at, subject] = commit.map(str::to_owned);
        Commit {
            parents: parents.split_whitespace().map(str::to_owned).collect(),
            names: names.remove(&id).unwrap_or_default(),
            unpushed: unpushed.contains(&id),
            id,
            author,
            email,
            written_at,
            subject,
        }
    });
    Ok(commits.collect())
}

/// The branches and tags by their commits.
fn names(root: &Path) -> Result<HashMap<String, Vec<GitName>>> {
    // A tag with a message is an object of its own, and leads to its commit.
    let format = "--format=%(objectname)%00%(*objectname)%00%(symref)%00%(refname)";
    let places = ["refs/heads/", "refs/remotes/", "refs/tags/"];
    let output = git::output(root, &[&["for-each-ref", format][..], &places].concat())?;
    let mut names = HashMap::<_, Vec<_>>::new();
    for line in String::from_utf8_lossy(&output).lines() {
        let mut fields = line.split('\0');
        let mut field = || fields.next().unwrap_or_default();
        let (object, commit, target, name) = (field(), field(), field(), field());
        let kinds = [GitNameKind::Branch, GitNameKind::Remote, GitNameKind::Tag];
        let name = places
            .into_iter()
            .zip(kinds)
            .find_map(|(place, kind)| Some((kind, name.strip_prefix(place)?.to_owned())));
        // Such as `origin/HEAD`, another name of a branch in this list.
        let Some((kind, name)) = name.filter(|_| target.is_empty()) else {
            continue;
        };
        let commit = if commit.is_empty() { object } else { commit };
        let names = names.entry(commit.to_owned()).or_default();
        names.push(GitName { kind, name });
    }
    Ok(names)
}

fn upstream(root: &Path) -> Result<Option<Upstream>> {
    let name = ["rev-parse", "--abbrev-ref", "--symbolic-full-name"];
    let Some(name) = line(root, &[&name[..], &["@{upstream}"]].concat())? else {
        return Ok(None);
    };
    let count = ["rev-list", "--left-right", "--count", "@{upstream}...HEAD"];
    let counts = line(root, &count)?;
    let counts = counts.as_deref().and_then(|line| line.split_once('\t'));
    let (behind, ahead) = counts.context("Git did not compare the branch with its server")?;
    Ok(Some(Upstream {
        name,
        ahead: ahead.parse()?,
        behind: behind.parse()?,
    }))
}

/// The commits that the server does not have. Without a server nothing is missing there.
fn unpushed(root: &Path, head: &str) -> Result<HashSet<String>> {
    let (count, missing) = (
        format!("--max-count={UNPUSHED}"),
        format!("@{{upstream}}..{head}"),
    );
    let (found, output) = git::run(root, &["rev-list", &count, &missing, "--"], &[])?;
    let output = String::from_utf8_lossy(&output);
    Ok(match found {
        true => output.lines().map(str::to_owned).collect(),
        false => HashSet::new(),
    })
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
