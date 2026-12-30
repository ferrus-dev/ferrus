//! The way between the branch of the user and its server, on the command of the user only.

use super::{Place, place, upstream, work::Job};
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::Upstream;
use std::path::Path;

const NO_SERVER: &str = "The repository has no server. Add one in a terminal, with \"git remote add origin\" and its address.";

pub(super) async fn fetch(job: &Job) -> Result<String> {
    let Place { remote, .. } = job.ask(place).await?;
    let remote = remote.context(NO_SERVER)?;
    fetch_from(job, &remote).await?;
    Ok(match job.ask(place).await?.upstream {
        Some(upstream) if upstream.behind > 0 => {
            let (name, new) = (upstream.name, commits(upstream.behind));
            format!("{name} has {new} that you do not have.")
        }
        Some(upstream) => format!("You have all commits of {}.", upstream.name),
        None => format!("Git knows all branches of {remote} now."),
    })
}

async fn fetch_from(job: &Job, remote: &str) -> Result<()> {
    let arguments = ["fetch", "--progress", remote];
    job.git(&job.root, &arguments, Vec::new()).await
}

/// The files change only at the end, and only when the branch can move on without a merge.
pub(super) async fn pull(job: &Job) -> Result<String> {
    let before = job.ask(place).await?;
    let branch = before.branch.context(NO_BRANCH)?;
    ensure!(
        before.upstream.is_some(),
        "{branch} follows no branch of a server, so there is nothing to pull."
    );
    if !before.follows_local {
        fetch_from(job, &before.remote.context(NO_SERVER)?).await?;
    }

    let _files = job.files().await?;
    let now = job.ask(place).await?.upstream;
    let Upstream {
        name,
        ahead,
        behind,
    } = now.context("The server no longer has the branch")?;
    if behind == 0 {
        return Ok(format!("You have all commits of {name}."));
    }
    ensure!(
        ahead == 0,
        "{branch} has {} that {name} does not have, and {name} has {behind} that you do not have. Ferrus does not merge them. Merge or rebase in a terminal, and push then.",
        commits(ahead)
    );

    // A stash that does not fit afterwards would leave conflicts in the files.
    let merge = ["-c", "merge.autostash=false", "merge", "--ff-only"];
    // Ignored files, such as `.env`, are of the user as well. Git would write over them.
    let options = ["--no-overwrite-ignore", "--quiet", "@{upstream}"];
    let arguments = [&merge[..], &options].concat();
    let is_there = |root: &Path| Ok(upstream(root)?.is_some_and(|there| there.behind == 0));
    job.git_whole(&arguments, is_there).await?;
    Ok(format!("Pulled {} from {name}.", commits(behind)))
}

pub(super) async fn push(job: &Job) -> Result<String> {
    let before = job.ask(place).await?;
    let branch = before.branch.context(NO_BRANCH)?;
    let remote = before.remote.context(NO_SERVER)?;
    ensure!(
        before.head,
        "{branch} has no commits yet, so there is nothing to push."
    );
    let Some(upstream) = before.upstream else {
        let arguments = ["push", "--progress", "--set-upstream", &remote, "HEAD"];
        job.git(&job.root, &arguments, Vec::new()).await?;
        return Ok(format!(
            "Pushed {branch} to {remote}, and it follows that branch now."
        ));
    };
    if before.follows_local {
        bail!(
            "{branch} follows {}, which is a branch of this repository and not of a server. Push it in a terminal.",
            upstream.name
        );
    }

    // This setting would send other branches as well.
    let setting = job.ask(|root| super::line(root, &["config", "--get", "push.default"]));
    let simple = ["-c", "push.default=simple"];
    let simple = match setting.await?.as_deref() {
        Some("matching") => &simple[..],
        _ => &[],
    };
    let arguments = [simple, &["push", "--progress"]].concat();
    job.git(&job.root, &arguments, Vec::new()).await?;
    let left = job.ask(place).await?.upstream;
    let left = left.map_or(0, |upstream| upstream.ahead);
    Ok(match (upstream.ahead, left) {
        (0, _) => "There was nothing new to push.".into(),
        (ahead, 0) => format!("Pushed {} to {}.", commits(ahead), upstream.name),
        // The user has configured another place to push to.
        _ => format!("Pushed {branch}."),
    })
}

const NO_BRANCH: &str = "A single commit is checked out, and no branch. Go to a branch first.";

pub(super) fn commits(count: usize) -> String {
    match count {
        1 => "1 commit".into(),
        count => format!("{count} commits"),
    }
}
