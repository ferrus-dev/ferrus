//! The Git history of a project.

use serde::{Deserialize, Serialize};

/// Commits that lead to `head`, the newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GitHistory {
    /// The commit that the list begins with. `None` in a repository without commits.
    pub head: Option<String>,
    /// `None` when a commit is checked out and not a branch.
    pub branch: Option<String>,
    pub upstream: Option<Upstream>,
    pub commits: Vec<Commit>,
    /// There are older ones.
    pub more: bool,
}

/// The branch of a server that the current branch follows, as it was when Git asked last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Upstream {
    /// Such as `origin/main`.
    pub name: String,
    /// How many commits the server does not have.
    pub ahead: usize,
    /// How many commits only the server has.
    pub behind: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Commit {
    pub id: String,
    /// Several for a merge, and none for the first commit.
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// When the author wrote it, with the time zone of the author.
    pub written_at: String,
    /// The first lines of the message, as one.
    pub subject: String,
    /// The branches and tags that are at this commit.
    pub names: Vec<GitName>,
    /// The upstream does not have it.
    pub unpushed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitName {
    pub kind: GitNameKind,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitNameKind {
    Branch,
    /// A branch of a server.
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitDetails {
    pub commit: Commit,
    /// The message after its subject.
    pub body: String,
    /// What it changed. A merge is compared with its first parent.
    pub patch: String,
    /// The patch was longer than [`PATCH_BYTES`](super::PATCH_BYTES).
    pub cut: bool,
}
