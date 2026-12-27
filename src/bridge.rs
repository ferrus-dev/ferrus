//! Versioned JSON-lines contract between `ferrus bridge` and a graphical frontend.
//!
//! One bridge process serves one project, with its workspace as the current directory. The frontend
//! writes one [`Request`] per line; the bridge writes one [`Event`] per line. SQLite and the Nano
//! journals stay authoritative: every event is a projection of them.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Both sides refuse to talk to another version.
pub const VERSION: u32 = 1;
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
    /// The files a finished task changed, as they are now, compared with how they were before it.
    ReadCurrentChanges {
        task_id: String,
    },
    /// Replace the comments of the user on the changes of a task.
    SaveComments {
        task_id: String,
        comments: Vec<Comment>,
    },
    /// Queue a task that does what the comments not sent yet ask, and turn the queue on.
    SendComments {
        task_id: String,
    },
    /// Start a [`ConversationKind::Tasks`] conversation that writes that task, for the user to
    /// approve.
    DiscussComments {
        task_id: String,
    },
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
    AnswerQuestion {
        task_id: String,
        text: String,
    },
    /// Queue a failed task again, from the files its last run left.
    RestartTask {
        task_id: String,
    },
    /// Turn the repository graph on in `ferrus.toml`.
    EnableGraph,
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
    ReadProvider,
    SaveProvider {
        provider: Provider,
        #[serde(default)]
        key: KeyChange,
    },
    /// The chat models of the configured provider, or of the one being configured.
    ListModels {
        base_url: Option<String>,
        /// A key that is not saved yet. Without one, the configured server gets the saved key.
        #[serde(default)]
        key: Option<Secret>,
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
    Comments {
        comments: Vec<Comment>,
    },
    File {
        text: String,
        digest: String,
    },
    Provider {
        provider: Provider,
    },
    Models {
        models: Vec<String>,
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
    pub queue_running: bool,
    /// The repository graph helps Nano to find code. Nothing depends on it.
    pub graph_enabled: bool,
    /// Whether `ferrus.toml` has checks. Nothing else tests the work of a task.
    pub has_checks: bool,
    /// The run of the checks that the user started last.
    pub check_run: Option<CheckRun>,
    /// The specification HQ works on now.
    pub spec: Option<Spec>,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub questions: Vec<Question>,
    pub conversations: Vec<Conversation>,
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
    /// The last review of the work that is here now.
    pub review: Option<SpecReview>,
}

/// What a review of a whole specification found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpecReview {
    /// Markdown.
    pub report: String,
    /// The task that corrects it, if something had to be corrected.
    pub task_id: Option<String>,
    pub reviewed_at: String,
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

/// What the user wrote about lines that a task changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub path: String,
    pub start: Line,
    pub end: Line,
    pub text: String,
    /// `None` until it is sent.
    pub sent: Option<Sent>,
}

/// A line of a patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// The number is that of the file before the change, which is where deleted lines are.
    pub before: bool,
    pub number: usize,
}

/// Where a comment went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sent {
    Task { id: String },
    Conversation { run_id: String },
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
    },
    /// The user asked to change it.
    Declined,
    /// The conversation ended before a decision.
    Undecided,
    /// Ferrus did not take it, and Nano was told why.
    Failed { text: String },
}

/// A model, and how much it reasons.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    pub model: String,
    /// One of [`REASONING_LEVELS`], or the server's default.
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub base_url: String,
    /// For tasks and ordinary chats.
    pub executor: ModelChoice,
    /// For specifications, task drafts, and reviews. None is the same as the Executor.
    #[serde(default)]
    pub supervisor: Option<ModelChoice>,
    /// How many minutes a session may take, its waits for the user included. None is no limit.
    #[serde(default)]
    pub session_minutes: Option<u64>,
    /// How many tokens a session may use, input and output of all requests. None is no limit.
    #[serde(default)]
    pub session_tokens: Option<u64>,
    /// How many requests a session may make. None is no limit.
    #[serde(default)]
    pub session_requests: Option<u64>,
    /// Whether the settings file exists. Ignored when saving.
    #[serde(default)]
    pub configured: bool,
    /// Whether there is an API key for this server. The key itself never comes back. Ignored when
    /// saving.
    #[serde(default)]
    pub has_key: bool,
}

impl Provider {
    /// What a new conversation of this kind starts with.
    pub fn choice(&self, kind: ConversationKind) -> &ModelChoice {
        match &self.supervisor {
            Some(own) if kind.is_supervised() => own,
            _ => &self.executor,
        }
    }
}

/// What saving the provider does with its API key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyChange {
    /// Keep the saved key, unless the server is another one: a key is only for its own server.
    #[default]
    Keep,
    Set(Secret),
    Remove,
}

/// A credential on its way to the bridge. It stays out of debug output.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// Whether two addresses are the same model server, and so may share a key.
pub fn same_server(a: &str, b: &str) -> bool {
    let bare = |url: &str| url.trim().trim_end_matches('/').to_owned();
    bare(a) == bare(b)
}

pub const REASONING_LEVELS: [&str; 7] =
    ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    pub endpoint: Endpoint,
    pub enabled: bool,
    /// The tools the model may call.
    pub allow: Vec<String>,
    /// Configured for every project in the user's own file, and read-only here.
    #[serde(default)]
    pub global: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum Endpoint {
    Http {
        url: String,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        /// The names are shown; the values stay in the owner-only file and read back empty.
        env: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    /// Why Nano cannot use it, when it cannot.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub source: Option<String>,
    /// Installed by `ferrus init`, and neither updated nor removed here.
    pub builtin: bool,
    /// Edited since it was installed from its source.
    pub modified: bool,
    pub problem: Option<String>,
}

/// What a skill URL serves, before anything is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillPackage {
    pub url: String,
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub files: Vec<String>,
    /// Paths left out, each with the reason.
    pub skipped: Vec<(String, String)>,
    pub instructions: String,
    pub digest: String,
    pub installed: Installed,
}

/// How a package compares to the skill of the same name in the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Installed {
    No,
    Same,
    /// The package would replace the installed copy.
    Different,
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
