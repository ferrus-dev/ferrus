//! The Git history of a project, and what the user does with its repository.

use serde::{Deserialize, Serialize};

/// Commits that lead to `head`, the newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GitHistory {
    /// The commit that the list begins with. `None` in a repository without commits.
    pub head: Option<String>,
    /// `None` when a commit is checked out and not a branch.
    pub branch: Option<String>,
    pub upstream: Option<Upstream>,
    /// The server to fetch from, such as `origin`. `None` when the repository has none.
    pub remote: Option<String>,
    /// How many files differ from the last commit. Only the first part of a list has it.
    pub uncommitted: usize,
    pub commits: Vec<Commit>,
    /// There are older ones.
    pub more: bool,
}

/// The branch of a server that a branch follows, as it was when Git asked last.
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

/// The files that differ from the last commit, those that Git does not know yet included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Uncommitted {
    /// The folder of the project in its repository, such as `project/`. The paths begin at the top
    /// of the repository.
    pub folder: String,
    pub files: Vec<ChangedFile>,
    /// There are more files.
    pub more: bool,
    pub patch: String,
    /// The patch was longer than [`PATCH_BYTES`](super::PATCH_BYTES).
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    /// The path in the last commit, when that was another one.
    pub from: Option<String>,
    pub kind: ChangeKind,
    /// Tells whether the file is still as it was when it was listed.
    pub state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Changed,
    Deleted,
    Renamed,
}

/// What Git is doing for the user. It does one thing at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWork {
    pub action: GitAction,
    /// The last line that Git said about it.
    pub progress: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitAction {
    Commit,
    Fetch,
    /// Fetch, and move the branch to where its server is. It never merges.
    Pull,
    /// Send the commits of the branch. A new branch gets its place on the server.
    Push,
    SwitchBranch,
    CreateBranch,
    CreateWorktree,
    RemoveWorktree,
}

/// The folders that have a branch of the repository checked out, the main one first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worktrees {
    pub list: Vec<Worktree>,
    /// Where the main one is, and its name. A new one is made there, unless the user says otherwise.
    pub beside: String,
    pub name: String,
    /// The branch of the server that others begin at, if Git knows it.
    pub base: Option<GitName>,
    /// The folder of the project in its worktree, such as `project/`.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: String,
    /// `None` when a commit is checked out and not a branch.
    pub branch: Option<String>,
    pub kind: WorktreeKind,
    /// The one that this project is in.
    pub is_here: bool,
    /// The ID of the Ferrus project in it.
    pub project: Option<String>,
    /// Why Git keeps it, which may be empty.
    pub locked: Option<String>,
    /// Somebody has deleted or moved the folder.
    pub gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorktreeKind {
    /// It has the repository in it.
    Main,
    /// Somebody has made it, here or in a terminal.
    Linked,
    /// Ferrus has made it for a task, and removes it as well.
    Task { project: String, id: String },
}

/// What a new worktree has checked out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorktreeStart {
    /// One of a server gets a branch here that follows it.
    Branch { of: GitName },
    /// Without `from` the branch begins at the commit that is checked out here.
    New { name: String, from: Option<GitName> },
}

/// The last changed first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Branches {
    /// `None` when a commit is checked out and not a branch.
    pub current: Option<String>,
    pub local: Vec<Branch>,
    /// The branches of servers that no local one follows, as they were when Git asked last.
    pub remote: Vec<Branch>,
    /// There are more of them.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Branch {
    /// With the name of its server, when it is there, such as `origin/main`.
    pub name: String,
    /// When its last commit was made, and the beginning of the message.
    pub written_at: String,
    pub subject: String,
    /// The branch of a server that it follows, unless that is gone.
    pub upstream: Option<Upstream>,
    /// Another worktree that has it checked out. Git lets nobody else do that.
    pub worktree: Option<String>,
}
