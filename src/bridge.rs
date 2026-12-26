//! Versioned JSON-lines contract between `ferrus bridge` and a graphical frontend.
//!
//! One bridge process serves one project, with its workspace as the current directory. The frontend
//! writes one [`Request`] per line; the bridge writes one [`Event`] per line. SQLite and the Nano
//! journals stay authoritative: every event is a projection of them.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Both sides refuse to talk to another version.
pub const VERSION: u32 = 1;
/// The longest request line, its newline included.
pub const REQUEST_BYTES: usize = 1024 * 1024;
/// The longest event line, its newline included.
pub const EVENT_BYTES: usize = 32 * 1024 * 1024;
/// The longest patch one answer has, in UTF-8 bytes.
pub const PATCH_BYTES: usize = 4 * 1024 * 1024;
/// The longest message one conversation turn accepts, in UTF-8 bytes.
pub const MESSAGE_BYTES: usize = 24 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Echoed by the matching [`Event::Reply`].
    pub id: u64,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Start a direct Nano conversation in the project workspace. Only one can be live, so the
    /// previous one ends.
    StartConversation {
        model: Option<String>,
    },
    /// Show a conversation, live or ended, from its beginning.
    OpenConversation {
        run_id: String,
    },
    /// Stop following the shown conversation. It keeps running.
    CloseConversation,
    SendMessage {
        run_id: String,
        input_id: String,
        text: String,
    },
    CancelConversation {
        run_id: String,
    },
    /// Queue a task written by the user. It starts once the queue runs.
    EnqueueTask {
        description: String,
    },
    ReadTask {
        task_id: String,
    },
    AnswerQuestion {
        task_id: String,
        text: String,
    },
    /// Turn the repository graph on in `ferrus.toml`.
    EnableGraph,
    /// Dispatch queued work to Nano, or stop dispatching. Running agents finish either way.
    SetQueue {
        running: bool,
        model: Option<String>,
    },
    ReadProvider,
    SaveProvider {
        provider: Provider,
    },
    /// The chat models of the configured provider, or of the one being configured.
    ListModels {
        base_url: Option<String>,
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
    Conversation { run_id: String },
    Task { task: TaskDetails },
    Provider { provider: Provider },
    Models { models: Vec<String> },
    Servers { servers: Vec<McpServer> },
    Tools { tools: Vec<McpTool> },
    Skills { skills: Vec<Skill> },
    SkillPackage { package: SkillPackage },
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
    pub branch: Option<String>,
    pub queue_running: bool,
    /// Nano reviews the tree that the repository graph freezes, so the queue needs it.
    pub graph_enabled: bool,
    pub spec: Option<Spec>,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub questions: Vec<Question>,
    pub conversations: Vec<Conversation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spec {
    pub title: String,
    pub milestones: Vec<Milestone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Milestone {
    pub title: String,
    pub completed: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    pub milestone_id: Option<String>,
    pub check_retries: u32,
    pub review_cycles: u32,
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

/// A direct workspace conversation, not bound to a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub run_id: String,
    /// The first message, when there is one.
    pub title: Option<String>,
    pub started_at: String,
    pub live: bool,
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
    pub integration_error: Option<String>,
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
    pub tokens: u64,
    /// Whether the conversation takes messages.
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Activity {
    Starting,
    Generating { turn: u64 },
    Tool { name: String },
    Working,
    Waiting,
    Ended { reason: String },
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
    Failure {
        text: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub base_url: String,
    pub model: String,
    /// One of [`REASONING_LEVELS`], or the server's default.
    pub reasoning_effort: Option<String>,
    /// Whether the settings file exists. Ignored when saving.
    #[serde(default)]
    pub configured: bool,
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
