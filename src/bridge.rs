//! Versioned JSON-lines contract between `ferrus bridge` and a graphical frontend.
//!
//! One bridge process serves one project, with its workspace as the current directory. The frontend
//! writes one [`Request`] per line; the bridge writes one [`Event`] per line. SQLite and the Nano
//! journals stay authoritative: every event is a projection of them.

use serde::{Deserialize, Serialize};

mod code;
mod comments;
mod extensions;
mod git;
mod models;
mod settings;
mod suggestions;

pub use code::*;
pub use comments::*;
pub use extensions::*;
pub use git::*;
pub use models::*;
pub use settings::*;
pub use suggestions::*;

/// Both sides refuse to talk to another version.
pub const VERSION: u32 = 3;
/// The longest request line, its newline included. A file that the user edits has up to 1 MiB, and
/// a byte of it can take six here.
pub const REQUEST_BYTES: usize = 8 * 1024 * 1024;
/// The longest event line, its newline included.
pub const EVENT_BYTES: usize = 32 * 1024 * 1024;
/// The longest patch one answer has, in UTF-8 bytes.
pub const PATCH_BYTES: usize = 4 * 1024 * 1024;
/// The longest message one conversation turn accepts, in UTF-8 bytes.
pub const MESSAGE_BYTES: usize = 24 * 1024;
/// The longest specification written by hand. Nano reads one whole up to this size.
pub const SPEC_BYTES: usize = 96 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Echoed by the matching [`Event::Reply`].
    pub id: u64,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Start a direct Nano conversation in the project workspace. Only one in each
    /// [`ConversationKind::slot`] can be live, so the previous one ends.
    StartConversation {
        #[serde(default)]
        kind: ConversationKind,
        /// The specification an [`ConversationKind::Archive`], [`ConversationKind::Tasks`], or
        /// [`ConversationKind::Review`] conversation is for.
        #[serde(default)]
        spec: Option<String>,
        /// The IDs of the milestones a [`ConversationKind::Tasks`] conversation is for.
        #[serde(default)]
        milestones: Vec<String>,
    },
    /// Show a conversation, live or ended, from its beginning.
    OpenConversation {
        run_id: String,
    },
    /// Stop following the shown conversation. It keeps running.
    CloseConversation,
    /// While a draft waits for a decision, a message asks to change it, and so declines it.
    SendMessage {
        run_id: String,
        input_id: String,
        text: String,
    },
    /// Use this model in a live conversation, from the next request to the server on. The settings
    /// stay as they are.
    ChooseModel {
        run_id: String,
        choice: ModelChoice,
    },
    CancelConversation {
        run_id: String,
    },
    /// Take a conversation out of the list, or put it back. A live one ends first.
    ArchiveConversation {
        run_id: String,
        archived: bool,
    },
    /// Remove what was said in a conversation for good. A live one ends first.
    DeleteConversation {
        run_id: String,
    },
    /// Save the draft that is on screen. The conversation ends with its last one.
    SaveDraft {
        run_id: String,
        /// The ID of its [`Entry::Draft`].
        draft_id: String,
    },
    /// The specifications of the project, the archived ones included.
    ListSpecs,
    ReadSpec {
        path: String,
    },
    /// The outline a new specification starts from.
    ReadSpecTemplate,
    /// Save a specification written by the user, and select it.
    CreateSpec {
        markdown: String,
    },
    /// Queue a task written by the user. It starts once the queue runs.
    EnqueueTask {
        description: String,
    },
    ReadTask {
        task_id: String,
    },
    /// Add up what Nano used, see [`UsageReport`].
    ReadUsage {
        of: UsageOf,
    },
    ReadReview {
        id: String,
    },
    /// The files of a finished task or of a review as they are now, compared with how they were
    /// before the work.
    ReadCurrentChanges {
        of: Subject,
    },
    /// Commits of the current branch, the newest first.
    ReadHistory {
        /// To go on with a list, the commit it began with and how many it has.
        #[serde(default)]
        head: Option<String>,
        #[serde(default)]
        skip: usize,
    },
    ReadCommit {
        id: String,
    },
    ReadUncommitted,
    /// Have the Supervisor's model propose a message for a commit of these files. Nothing is committed.
    SuggestMessage {
        files: Vec<ChangedFile>,
        /// What the user has already written.
        written: String,
    },
    /// Commit these files as they were listed, and no others. The answer comes when Git is done, as
    /// those to the next three do. [`ProjectState::git_work`] tells how far it is.
    CommitFiles {
        files: Vec<ChangedFile>,
        message: String,
    },
    Fetch,
    Pull,
    Push,
    ReadBranches,
    /// Check out a branch. One of a server gets a branch here that follows it. The answer comes when
    /// Git is done, as the next one does.
    SwitchBranch {
        to: GitName,
    },
    /// Make a branch and check it out. Without `from` it begins at the commit that is checked out.
    CreateBranch {
        name: String,
        from: Option<GitName>,
    },
    ReadWorktrees,
    /// Make a folder with a branch checked out in it. The answer comes when Git is done, as the next
    /// one does.
    CreateWorktree {
        path: String,
        start: WorktreeStart,
    },
    /// Whether the next one would do it. An error says why not.
    CheckRemoval {
        path: String,
    },
    /// Delete the folder. The branch stays.
    RemoveWorktree {
        path: String,
    },
    /// Have Git stop what it is doing.
    StopGit,
    ReadComments {
        on: Subject,
    },
    /// What Nano answered to them, see [`CommentReply`].
    ReadReplies {
        on: Subject,
    },
    /// Replace the comments.
    SaveComments {
        on: Subject,
        comments: Vec<Comment>,
    },
    /// Queue a task that does what the comments not sent yet ask, and turn the queue on.
    SendComments {
        on: Subject,
    },
    /// Start a [`ConversationKind::Tasks`] conversation about them. The Supervisor explains, or
    /// writes a task for the user to approve.
    DiscussComments {
        on: Subject,
    },
    /// The files of the project that Git does not ignore.
    ListFiles,
    /// Read a text file of the workspace, to edit it.
    ReadFile {
        path: String,
    },
    /// Write it back, unless it changed since it was read.
    SaveFile {
        path: String,
        text: String,
        /// The digest of what was read.
        digest: String,
    },
    /// Look for the language servers. This runs those that Ferrus knows, to ask their version.
    FindLanguageServers,
    /// Turn one on or off in this project, or change how it works. One that is on starts anew.
    SetLanguageServer {
        name: String,
        choice: ServerChoice,
    },
    /// Add a server that Ferrus does not know, which turns it on, or change it.
    SaveLanguageServer {
        server: AddedServer,
        /// The one that was added before and is changed.
        replaces: Option<String>,
    },
    RemoveLanguageServer {
        name: String,
    },
    /// An editor shows this text. Its language server gets it, if that is on, and what it says
    /// comes as [`Event::Diagnostics`].
    OpenDocument {
        path: String,
        /// Larger than that of any text sent before.
        version: i32,
        text: String,
    },
    /// The text in the editor is another one.
    ChangeDocument {
        path: String,
        version: i32,
        text: String,
        /// It is also what the file has now.
        saved: bool,
    },
    /// No editor shows the file any more. There is one text for each file, whatever the number of editors.
    CloseDocument {
        path: String,
    },
    /// What there is to know about a place in the last text sent.
    Hover {
        path: String,
        at: Spot,
    },
    /// Where the name at this place is defined.
    FindDefinitions {
        path: String,
        at: Spot,
    },
    /// Where it is used, and where it is defined.
    FindUses {
        path: String,
        at: Spot,
    },
    /// What the user may want to write at this place.
    Complete {
        path: String,
        at: Spot,
    },
    /// How a model would go on between two texts of this file, if suggestions are on. It ends the last
    /// question of this kind, which then gets an empty answer. So does a file that Git ignores.
    Suggest {
        path: String,
        /// Up to the cursor, from the start of a line. See [`BEFORE_BYTES`].
        before: String,
        after: String,
    },
    /// Nobody waits for the last suggestion.
    StopSuggesting,
    /// Read a file outside of the project that an answer to one of these has named.
    ReadSource {
        path: String,
    },
    AnswerQuestion {
        task_id: String,
        text: String,
    },
    /// Queue a failed task again, from the files its last run left.
    RestartTask {
        task_id: String,
    },
    /// Change a number in `ferrus.toml`, within [`Limit::range`].
    SetLimit {
        limit: Limit,
        value: u64,
    },
    /// Turn a part of the repository graph on or off in `ferrus.toml`.
    SetGraph {
        switch: GraphSwitch,
        on: bool,
    },
    /// Have specifications in this folder of the project. Files do not move.
    SetSpecDirectory {
        path: String,
    },
    /// Read the `[checks]` table of `ferrus.toml`.
    ReadChecks,
    /// Replace that table with this TOML. The rest of the file stays as it is.
    SaveChecks {
        toml: String,
    },
    /// Have the Supervisor's model propose the table, from the project or from the comments in
    /// this TOML. Nothing is saved.
    SuggestChecks {
        toml: String,
    },
    /// Run the checks in the files of the user, see [`ProjectState::check_run`].
    RunChecks,
    /// Stop that run.
    StopChecks,
    /// Queue a task that makes them pass, before all others, and turn the queue on.
    FixChecks {
        /// The specification whose work it belongs to, if any.
        spec: Option<String>,
    },
    /// Run `git init` in the workspace, unless it is in a repository already.
    InitGit,
    /// Dispatch queued work to Nano, or stop dispatching. Running agents finish either way.
    SetQueue {
        running: bool,
    },
    /// The providers of this project with the models that they listed last, and the chosen ones.
    ReadModels,
    /// Ask the providers for their models. The answer has them too.
    ListModels {
        /// One provider, or all.
        provider: Option<String>,
    },
    /// Add a provider, or change the one with this ID.
    SaveProvider {
        provider: Provider,
        #[serde(default)]
        key: KeyChange,
    },
    /// A model of it that is in use must be replaced first.
    RemoveProvider {
        id: String,
    },
    /// Begin to connect a GitHub account. The answer says what to do in a browser.
    StartSignIn,
    /// Wait until the user has done so, and save the account. A new sign-in ends an earlier one.
    FinishSignIn {
        /// An empty ID adds a provider, and any other one gets the new sign-in.
        provider: Provider,
    },
    StopSignIn,
    SaveRoles {
        roles: Roles,
    },
    SaveSuggestions {
        settings: SuggestionSettings,
    },
    /// Have the model go on with a short example. Nothing is saved.
    TrySuggestions {
        settings: SuggestionSettings,
    },
    ListServers,
    /// Connect to a server that is not saved yet and list its tools.
    ProbeServer {
        server: McpServer,
    },
    /// Save a project server, in place of `replaces` when it is given.
    SaveServer {
        server: McpServer,
        replaces: Option<String>,
    },
    RemoveServer {
        id: String,
    },
    ListSkills,
    /// Fetch what a skill URL serves, without installing it.
    PreviewSkill {
        url: String,
    },
    /// Install exactly the package that was shown: another digest is refused.
    InstallSkill {
        url: String,
        digest: String,
    },
    /// Ask the source of an installed skill for a newer package.
    CheckSkill {
        name: String,
    },
    RemoveSkill {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Always the first event.
    Hello {
        protocol: u32,
        version: String,
        project_id: String,
        workspace: String,
    },
    /// The whole project state, sent when any of it changes.
    Project {
        state: ProjectState,
    },
    Transcript {
        update: TranscriptUpdate,
    },
    /// Uncommitted text of the running turn, from its start.
    Preview {
        run_id: String,
        turn: u64,
        text: String,
    },
    Notice {
        level: Level,
        text: String,
    },
    /// All that a language server says about a text now.
    Diagnostics {
        path: String,
        /// The text it is about.
        version: i32,
        items: Vec<Diagnostic>,
    },
    Reply {
        id: u64,
        result: Result<Answer, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    Done,
    Conversation {
        run_id: String,
    },
    Specs {
        specs: Vec<SpecSummary>,
    },
    Spec {
        spec: SpecDetails,
    },
    SpecTemplate {
        text: String,
    },
    /// A `[checks]` table with its comments.
    Checks {
        toml: String,
    },
    /// Where a new specification was saved.
    SpecCreated {
        path: String,
    },
    Task {
        task: TaskDetails,
    },
    Usage {
        usage: UsageReport,
    },
    /// The patch, and whether it was longer than [`PATCH_BYTES`].
    Changes {
        patch: String,
        cut: bool,
    },
    Review {
        review: ReviewDetails,
    },
    History {
        history: GitHistory,
    },
    Commit {
        commit: CommitDetails,
    },
    Uncommitted {
        changes: Uncommitted,
    },
    Branches {
        branches: Branches,
    },
    Worktrees {
        worktrees: Worktrees,
    },
    /// What Git has done, in a sentence.
    GitDone {
        text: String,
        /// The user has stopped it before it was done.
        stopped: bool,
    },
    Comments {
        comments: Vec<Comment>,
    },
    Replies {
        replies: Vec<CommentReply>,
    },
    /// In order. `cut` says that there are more.
    Files {
        files: Vec<String>,
        cut: bool,
    },
    File {
        text: String,
        digest: String,
    },
    LanguageServers {
        servers: Vec<FoundServer>,
    },
    Hover {
        hover: Option<Hover>,
    },
    Places {
        /// The name that was asked about.
        name: Option<(Spot, Spot)>,
        places: Vec<CodePlace>,
        /// There are more.
        cut: bool,
    },
    Completions {
        items: Vec<Completion>,
    },
    /// What follows at the cursor, empty when there is nothing to say, or the message for a commit.
    Suggestion {
        text: String,
    },
    Models {
        settings: Box<ModelSettings>,
    },
    SignIn {
        sign_in: SignIn,
    },
    TriedSuggestion {
        tried: TriedSuggestion,
    },
    Servers {
        servers: Vec<McpServer>,
    },
    Tools {
        tools: Vec<McpTool>,
    },
    Skills {
        skills: Vec<Skill>,
    },
    SkillPackage {
        package: SkillPackage,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectState {
    /// Whether the workspace is in a Git repository. Tasks need one for their worktrees.
    pub git: bool,
    pub branch: Option<String>,
    /// The commit that is checked out.
    pub head: Option<String>,
    pub git_work: Option<GitWork>,
    pub queue_running: bool,
    pub graph: Graph,
    /// Whether `ferrus.toml` has checks. Nothing else tests the work of a task.
    pub has_checks: bool,
    pub limits: Limits,
    /// The folder of the specifications, as `ferrus.toml` has it.
    pub spec_directory: String,
    /// The run of the checks that the user started last.
    pub check_run: Option<CheckRun>,
    /// The specification HQ works on now.
    pub spec: Option<Spec>,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub questions: Vec<Question>,
    pub conversations: Vec<Conversation>,
    /// All that Ferrus knows and the user has added, on or off.
    pub language_servers: Vec<LanguageServer>,
    pub suggestions: Option<Suggesting>,
}

impl ProjectState {
    /// Whether the project has what the queue needs.
    pub fn can_run_tasks(&self) -> bool {
        self.git
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRun {
    pub started_at: String,
    /// `None` while it runs.
    pub result: Option<CheckResult>,
    /// The task that corrects what the checks found. The checks run again once it is complete.
    pub fix_task: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub passed: bool,
    /// Which commands failed, and the end of what they printed.
    pub report: String,
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spec {
    pub path: String,
    pub title: String,
    pub milestones: Vec<Milestone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpecSummary {
    /// Its file, relative to the workspace. It also names the specification.
    pub path: String,
    pub title: String,
    pub milestones: usize,
    pub completed: usize,
    /// When it was archived, if it was.
    pub archived_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpecDetails {
    pub path: String,
    pub title: String,
    /// The whole document. An archived one reads as it was archived.
    pub text: String,
    pub milestones: Vec<Milestone>,
    pub archived_at: Option<String>,
    /// Why it cannot be archived now, if it cannot.
    pub archive_blocker: Option<String>,
    /// Why there is nothing to review, if there is not. Unfinished work is no reason.
    pub review_blocker: Option<String>,
    /// The last one first.
    pub reviews: Vec<SpecReview>,
}

impl SpecDetails {
    /// The last review of the work that is here now.
    pub fn review(&self) -> Option<&SpecReview> {
        self.reviews
            .first()
            .filter(|review| !review.earlier || self.archived_at.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Milestone {
    pub id: String,
    pub title: String,
    pub completed: bool,
    /// Whether everything it depends on is done.
    pub ready: bool,
    /// The task that works on it now.
    pub task: Option<String>,
}

impl Milestone {
    pub fn can_start(&self) -> bool {
        self.ready && !self.completed && self.task.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    /// The specification and the milestone it came from.
    pub spec_path: Option<String>,
    pub milestone_id: Option<String>,
    pub check_retries: u32,
    pub review_cycles: u32,
    /// Why it failed, in words for the user.
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub task_id: String,
    pub role: String,
    pub agent: String,
    pub status: String,
    pub started_at: String,
    /// Whether a Nano journal exists to show as a conversation.
    pub has_transcript: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub task_id: String,
    pub text: String,
}

/// What a direct conversation is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    /// Any work in the project files.
    #[default]
    Work,
    /// Write one specification. Nano only reads the project, and saves the draft the user approves.
    Spec,
    /// Sum up a completed specification, and archive it with the summary the user approves.
    Archive,
    /// Write one task for each chosen milestone, and queue those the user approves.
    Tasks,
    /// Review everything the finished tasks of a specification changed, and save what the user
    /// approves, with a task that corrects what was found.
    Review,
}

impl ConversationKind {
    /// Whether the Supervisor leads it, and so with its own model.
    pub fn is_supervised(self) -> bool {
        self != Self::Work
    }

    /// Conversations with the same slot take turns.
    pub fn slot(self) -> usize {
        match self {
            Self::Work => 0,
            Self::Spec | Self::Archive | Self::Tasks | Self::Review => 1,
        }
    }
}

/// A direct workspace conversation, not bound to a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub run_id: String,
    pub kind: ConversationKind,
    /// The first message, when there is one.
    pub title: Option<String>,
    pub started_at: String,
    pub live: bool,
    /// The user took it out of the list.
    pub archived: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskDetails {
    pub task: String,
    pub submission: Option<String>,
    pub review: Option<String>,
    /// The saved patch without the contents of binary files. It is for reading, not for applying.
    pub patch: Option<String>,
    /// The patch was longer than `PATCH_BYTES` and ends early.
    #[serde(default)]
    pub patch_cut: bool,
    /// The comments of the user on the patch.
    #[serde(default)]
    pub comments: Vec<Comment>,
    pub integration_error: Option<String>,
}

/// What statistics are about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageOf {
    Task { id: String },
    Spec { path: String },
}

/// What Nano used for a task or a specification, and which part of it used how much.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    pub total: UsageTotals,
    /// The oldest first.
    pub parts: Vec<UsedPart>,
    /// Runs without a journal of Nano, such as those of another agent.
    pub uncounted_runs: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsedPart {
    pub by: UsedBy,
    pub usage: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsedBy {
    /// One run of the task.
    Run { id: String },
    /// All runs of a task of the specification.
    Task { id: String },
    /// All conversations of this kind about the specification.
    Conversations { kind: ConversationKind },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    /// Requests that got an answer.
    pub requests: u64,
    /// Requests that failed. What they used is not known, and is in no other number.
    pub failed_requests: u64,
    /// Answers without text and tool calls.
    pub empty_answers: u64,
    /// The input of the requests that got one.
    pub empty_answer_tokens: u64,
    pub tool_calls: u64,
    /// Every request sends the whole history again, and all of it counts here.
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// The part of the input the server took from its cache. None when it does not say.
    pub cached_tokens: Option<u64>,
    /// The part of the output that was reasoning. None when the server does not say.
    pub reasoning_tokens: Option<u64>,
    /// The server left out some of the numbers, and a high estimate of Nano stands for them.
    pub estimated: bool,
    pub model_seconds: u64,
    pub tool_seconds: u64,
    /// The input of the largest request: how full the context got.
    pub largest_request: u64,
    /// How much the model takes, when the settings say so.
    pub context_window: Option<u64>,
    /// What filled the requests, the most first. The tokens are divided by the length of the text.
    pub shares: Vec<UsageShare>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageShare {
    pub source: UsageSource,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    /// The descriptions of the tools Nano may call.
    Tools,
    SystemPrompt,
    /// The task, and what the user said.
    Messages,
    /// What the model said, and its tool calls with the code it wrote.
    Answers,
    Reasoning,
    /// What this tool returned.
    Results {
        tool: String,
    },
}

/// New entries of the shown conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptUpdate {
    pub run_id: String,
    /// The entries start the conversation over instead of continuing it.
    pub reset: bool,
    pub entries: Vec<Entry>,
    /// Message IDs the journal has committed since the previous update.
    pub accepted: Vec<String>,
    /// A message ID the running session refused.
    pub rejected: Option<String>,
    pub activity: Activity,
    /// The model in use, once the session has started.
    pub model: Option<ModelChoice>,
    pub tokens: u64,
    /// Whether the conversation takes messages.
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Activity {
    Starting,
    Generating {
        turn: u64,
    },
    Tool {
        name: String,
    },
    Working,
    Waiting,
    /// The last [`Entry::Draft`] waits for the user's decision.
    Deciding,
    Ended {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Entry {
    /// The task a managed run was given.
    Task {
        text: String,
    },
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: String,
    },
    ToolResult {
        id: String,
        failed: bool,
        text: String,
    },
    /// What Nano proposes to save: a specification, the Outcome to archive one with, a task, or a
    /// review.
    Draft {
        id: String,
        text: String,
        /// The milestone a task is for.
        origin: Option<Origin>,
        /// The task to queue with a review.
        fix_task: Option<String>,
    },
    DraftResult {
        id: String,
        outcome: DraftOutcome,
    },
    Failure {
        text: String,
    },
}

/// The milestone a task completes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub spec_path: String,
    pub milestone_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DraftOutcome {
    Saved {
        /// The specification that was written or archived.
        path: String,
    },
    /// The task is in the queue.
    Queued { task_id: String },
    /// The review of this specification is saved, and its task is in the queue.
    Reviewed {
        path: String,
        task_id: Option<String>,
        /// The review, if the changes it was about were kept.
        review_id: Option<String>,
    },
    /// The user asked to change it.
    Declined,
    /// The conversation ended before a decision.
    Undecided,
    /// Ferrus did not take it, and Nano was told why.
    Failed { text: String },
}

/// A release that the desktop application can be updated to, as `ferrus desktop-update` prints it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub version: String,
}

/// A project of the machine-local registry, as `ferrus projects list --json` prints it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub workspace: String,
    pub last_opened_at: Option<String>,
    /// Whether the workspace directory still exists.
    pub available: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_a_round_trip_and_keep_their_wire_names() {
        let request = Request {
            id: 7,
            command: Command::SendMessage {
                run_id: "run".into(),
                input_id: "input".into(),
                text: "Line\nbreak".into(),
            },
        };
        let line = serde_json::to_string(&request).unwrap();
        assert!(!line.contains('\n'));
        assert!(line.contains(r#""type":"send_message""#));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), request);

        for result in [Ok(Answer::Done), Err("Not now".to_owned())] {
            let event = Event::Reply { id: 7, result };
            let line = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), event);
        }
    }
}
