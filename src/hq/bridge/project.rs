//! The project state a frontend shows, read from SQLite and the scoped artifacts.

use crate::{
    agents::DefinitionMode,
    config::Config,
    nano::{conversation::Records, session::SessionEvent, supervisor},
    project::{self as runtime, RunRecord, TaskRecord},
    repository_graph::config::RepositoryGraphConfig,
    specs,
    state::store,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{
    Conversation, ConversationKind, PATCH_BYTES, ProjectState, Question, Run, Spec, Task,
    TaskDetails,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

const RUNS: usize = 200;
/// More would only wait for the model server.
const PARALLEL_TASKS: usize = 16;
const TITLE_CHARS: usize = 120;
/// The bookkeeping row taskless runs are recorded under.
pub(super) const TASKLESS: &str = "current";

/// Reads the state repeatedly, keeping what does not change between reads.
#[derive(Default)]
pub(super) struct Projector {
    task_titles: HashMap<String, String>,
    conversations: HashMap<String, Outline>,
}

/// What a journal says about its conversation.
#[derive(Clone, Default)]
struct Outline {
    /// The first message, when there is one.
    title: Option<String>,
    /// What it is for, when it is not for work in the project files.
    profile: Option<DefinitionMode>,
}

impl Projector {
    pub(super) async fn project(
        &mut self,
        data_dir: &Path,
        queue_running: bool,
        live: &HashSet<String>,
    ) -> Result<ProjectState> {
        let tasks = runtime::list_tasks().await?;
        let runs = runtime::list_runs(RUNS).await?;
        let Repository { git, branch, head } = repository().await;
        let settings = settings().await?;
        let mut state = ProjectState {
            git,
            branch,
            head,
            queue_running,
            graph_enabled: settings.graph,
            has_checks: settings.checks,
            parallel_tasks: settings.parallel_tasks,
            spec: selected_spec(&tasks).await,
            questions: runtime::list_human_questions()
                .await?
                .into_iter()
                .map(|question| Question {
                    task_id: question.task_id,
                    text: question.question,
                })
                .collect(),
            ..ProjectState::default()
        };
        for task in tasks.into_iter().filter(|task| task.id != TASKLESS) {
            state.tasks.push(self.task(task).await);
        }

        for run in runs {
            let journal = journal(data_dir, &run.id)?;
            let has_transcript = is_nano(&run) && journal.is_file();
            if run.task_id != TASKLESS {
                state.runs.push(Run {
                    has_transcript,
                    id: run.id,
                    task_id: run.task_id,
                    role: run.role,
                    agent: run.agent,
                    status: run.status,
                    started_at: run.started_at,
                });
            } else if has_transcript
                && let Some(conversation) = self.conversation(run, journal, live)
            {
                state.conversations.push(conversation);
            }
        }

        state
            .conversations
            .sort_by(|a, b| (&b.started_at, &b.run_id).cmp(&(&a.started_at, &a.run_id)));
        Ok(state)
    }

    async fn task(&mut self, task: TaskRecord) -> Task {
        let title = match self.task_titles.get(&task.id) {
            Some(title) => title.clone(),
            None => {
                let title = store::read_task_at(&task.path)
                    .await
                    .ok()
                    .and_then(|text| title(&text));
                if let Some(title) = &title {
                    self.task_titles.insert(task.id.clone(), title.clone());
                }

                title.unwrap_or_else(|| task.id.clone())
            }
        };
        Task {
            title,
            id: task.id,
            status: task.status,
            spec_path: task.spec_path,
            milestone_id: task.milestone_id,
            check_retries: task.check_retries,
            review_cycles: task.review_cycles,
            failure: task.failure_reason.map(|reason| describe_failure(&reason)),
        }
    }

    fn conversation(
        &mut self,
        run: RunRecord,
        journal: PathBuf,
        live: &HashSet<String>,
    ) -> Option<Conversation> {
        let live = live.contains(&run.id);
        let archived = super::chats::is_archived(&journal);
        let outline = match self.conversations.get(&run.id) {
            Some(outline) => outline.clone(),
            None => {
                let outline = outline(journal, &run.id);
                // A live conversation may still get its first message.
                if outline.title.is_some() || !live {
                    self.conversations.insert(run.id.clone(), outline.clone());
                }

                outline
            }
        };
        let kind = match (run.role.as_str(), outline.profile) {
            (crate::agent_id::ROLE_EXECUTOR, _) => ConversationKind::Work,
            (crate::agent_id::ROLE_SUPERVISOR, Some(DefinitionMode::Spec)) => {
                ConversationKind::Spec
            }
            (crate::agent_id::ROLE_SUPERVISOR, Some(DefinitionMode::Archive)) => {
                ConversationKind::Archive
            }
            (crate::agent_id::ROLE_SUPERVISOR, Some(DefinitionMode::Task)) => {
                ConversationKind::Tasks
            }
            (crate::agent_id::ROLE_SUPERVISOR, Some(DefinitionMode::SpecReview)) => {
                ConversationKind::Review
            }
            _ => return None,
        };
        // Closed before anything was said: there is nothing to go back to.
        (live || outline.title.is_some()).then_some(Conversation {
            run_id: run.id,
            kind,
            title: outline.title,
            started_at: run.started_at,
            live,
            archived,
        })
    }
}

pub(super) fn is_nano(run: &RunRecord) -> bool {
    run.agent.split(':').nth(1) == Some(crate::nano::agent::NAME)
}

pub(super) fn is_running(state: &ProjectState, run_id: &str) -> bool {
    state.runs.iter().any(|run| {
        run.id == run_id && matches!(run.status.as_str(), "running" | "checking" | "reviewing")
    })
}

/// The journal of a run. IDs come from the frontend, so they must not lead anywhere else.
pub(super) fn journal(data_dir: &Path, run_id: &str) -> Result<PathBuf> {
    ensure!(crate::nano::journal::valid_id(run_id), "Invalid run ID");
    Ok(data_dir
        .join("nano/sessions")
        .join(run_id)
        .join("events.jsonl"))
}

fn outline(journal: PathBuf, run_id: &str) -> Outline {
    let mut outline = Outline::default();
    // What was read before a damaged record still counts.
    let _ = Records::new(journal, run_id.into()).poll(|record| match &record.event {
        SessionEvent::Started { input, .. } => {
            outline.profile = supervisor::profile_of(input);
        }
        SessionEvent::UserInput { text, .. }
            if outline.title.is_none() && text != supervisor::BEGIN =>
        {
            outline.title = title(text);
        }
        _ => {}
    });
    outline
}

pub(super) fn title(text: &str) -> Option<String> {
    text.lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(TITLE_CHARS).collect())
}

/// What `ferrus.toml` says that the window shows.
struct Settings {
    graph: bool,
    checks: bool,
    parallel_tasks: usize,
}

async fn settings() -> Result<Settings> {
    let text = match tokio::fs::read_to_string("ferrus.toml").await {
        // The branch that is checked out may not have it. The user can still go to another one.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        text => text.context("Cannot read ferrus.toml")?,
    };
    let graph = RepositoryGraphConfig::from_ferrus_toml(&text)?.enabled;
    // The queue refuses to start with other settings it cannot read, and says so.
    let config = Config::load().await.ok();
    let commands = config.iter().flat_map(|config| &config.checks.commands);
    let checks = commands
        .into_iter()
        .any(|command| !command.trim().is_empty());
    let parallel = config
        .as_ref()
        .map(|config| config.limits.max_parallel_tasks);
    Ok(Settings {
        graph,
        checks,
        parallel_tasks: parallel.unwrap_or(1).max(1),
    })
}

pub(super) async fn enable_graph() -> Result<()> {
    change_setting("repository_graph", "enabled", true.into()).await
}

pub(super) async fn set_parallel_tasks(count: usize) -> Result<()> {
    ensure!(
        (1..=PARALLEL_TASKS).contains(&count),
        "Nano can work on 1 to {PARALLEL_TASKS} tasks at the same time"
    );
    let count = i64::try_from(count)?;
    change_setting("limits", "max_parallel_tasks", count.into()).await
}

/// Change one setting of `ferrus.toml` and keep the rest of the file as it is.
async fn change_setting(table: &str, name: &str, value: toml_edit::Value) -> Result<()> {
    let text = tokio::fs::read_to_string("ferrus.toml")
        .await
        .context("Cannot read ferrus.toml")?;
    tokio::fs::write("ferrus.toml", with_setting(&text, table, name, value)?)
        .await
        .context("Cannot write ferrus.toml")
}

fn with_setting(
    text: &str,
    table: &str,
    name: &str,
    mut value: toml_edit::Value,
) -> Result<String> {
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .context("ferrus.toml is not valid TOML")?;
    let settings = document
        .entry(table)
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .with_context(|| format!("[{table}] in ferrus.toml is not a table"))?;
    // The comment after a value belongs to it.
    if let Some(present) = settings.get(name).and_then(toml_edit::Item::as_value) {
        *value.decor_mut() = present.decor().clone();
    }
    settings.insert(name, toml_edit::Item::Value(value));
    Ok(document.to_string())
}

#[derive(Default)]
struct Repository {
    /// Whether the workspace is in one.
    git: bool,
    /// Both are known once there is a commit.
    branch: Option<String>,
    head: Option<String>,
}

async fn repository() -> Repository {
    let question = [
        "rev-parse",
        "--is-inside-work-tree",
        "HEAD",
        "--abbrev-ref",
        "HEAD",
    ];
    let Ok(output) = git(&question).await else {
        return Repository::default();
    };
    // Without a commit the command fails, after it has answered the first question.
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines().map(str::trim);
    let git = lines.next() == Some("true");
    let mut answer = || lines.next().filter(|_| output.status.success());
    let (head, branch) = (answer(), answer());
    Repository {
        git,
        branch: branch
            .filter(|name| !name.is_empty() && *name != "HEAD")
            .map(str::to_owned),
        head: head.map(str::to_owned),
    }
}

pub(super) async fn has_repository() -> bool {
    repository().await.git
}

/// An existing repository around the workspace is used as it is.
pub(super) async fn init_repository() -> Result<()> {
    if has_repository().await {
        return Ok(());
    }

    let output = git(&["init", "--quiet"])
        .await
        .context("Cannot run git. Is it installed?")?;
    ensure!(
        output.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

async fn git(arguments: &[&str]) -> std::io::Result<std::process::Output> {
    tokio::process::Command::new("git")
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .await
}

async fn selected_spec(tasks: &[TaskRecord]) -> Option<Spec> {
    let path = runtime::read_project_selection()
        .await
        .ok()?
        .selected_spec
        .filter(|path| !path.trim().is_empty())?;
    let text = tokio::fs::read_to_string(&path).await.ok();
    Some(Spec {
        title: super::specs::heading(text.as_deref(), &path),
        milestones: text
            .map(|text| super::specs::milestones(&specs::parse_spec(&path, &text), tasks))
            .unwrap_or_default(),
        path,
    })
}

/// The artifacts of a task, from the checkout or from its archive.
pub(super) async fn task_details(task_id: &str, data_dir: &Path) -> Result<TaskDetails> {
    let task = runtime::list_tasks()
        .await?
        .into_iter()
        .find(|task| task.id == task_id && task.id != TASKLESS)
        .with_context(|| format!("Task {task_id} does not exist"))?;
    let run_dir = runtime::artifact_run_dir(&task, data_dir)
        .display()
        .to_string();
    let present = |result: Result<String>| result.ok().filter(|text| !text.trim().is_empty());
    let (patch, patch_cut) = present(store::read_patch_for_run_dir(&run_dir).await)
        .map(|patch| readable_patch(&patch, PATCH_BYTES))
        .unzip();
    Ok(TaskDetails {
        task: store::read_task_at(&task.path).await.unwrap_or_default(),
        submission: present(store::read_submission_for_run_dir(&run_dir).await),
        review: present(store::read_review_for_run_dir(&run_dir).await),
        patch,
        patch_cut: patch_cut.unwrap_or_default(),
        comments: crate::comments::read(Path::new(&run_dir)).await,
        integration_error: present(store::read_integration_error_for_run_dir(&run_dir).await),
    })
}

/// The patch as people read it: binary contents are left out, and it ends at a whole line within
/// `limit` bytes. Also says whether the limit cut it.
pub(super) fn readable_patch(patch: &str, limit: usize) -> (String, bool) {
    let mut text = String::new();
    let mut binary = false;
    for line in patch.split_inclusive('\n') {
        // Lines of a file start with a space, `+`, or `-`, so neither can be a part of one.
        if line.starts_with("diff --git ") {
            binary = false;
        }
        if binary {
            continue;
        }
        if text.len() + line.len() > limit {
            return (text, true);
        }
        text.push_str(line);
        binary = line.trim_end() == "GIT binary patch";
    }
    (text, false)
}

/// Queue a failed task again.
pub(super) async fn restart_task(task_id: &str) -> Result<()> {
    runtime::restart_failed_task(task_id).await?;
    crate::repository_graph_runtime::release_submitted_tree_pin_for_task_best_effort(task_id).await;
    Ok(())
}

/// Why a task failed, if it did.
pub(super) async fn failure(task_id: Option<&str>) -> Option<String> {
    let task_id = task_id?;
    let tasks = runtime::list_tasks().await.ok()?;
    let task = tasks
        .into_iter()
        .find(|task| task.id == task_id && task.status == "failed")?;
    task.failure_reason.map(|reason| describe_failure(&reason))
}

/// SQLite keeps a code for a failure of Nano, and a sentence for any other.
fn describe_failure(reason: &str) -> String {
    match reason {
        "nano_limit_tokens" => {
            "Nano used all the tokens one session was allowed. The limit is in Settings."
        }
        "nano_limit_model_turns" => {
            "Nano made all the requests one session was allowed. The limit is in Settings."
        }
        "nano_limit_tool_calls" => "Nano made all the tool calls one session was allowed.",
        "nano_limit_no_progress" => {
            "Nano stopped, because the model repeated one step or its tool calls kept failing. The run shows them. A clearer task or another model may help."
        }
        "nano_limit_retries" | "nano_provider_failed" => {
            "The model server failed or refused a request. See that it works, and look at the log of the run."
        }
        "nano_provider_protocol" => {
            "The model server refused a request, or sent an answer Nano does not understand. The run says more."
        }
        "nano_provider_truncated" => "The model server cut an answer short.",
        "nano_effect_unknown" => {
            "Nano was stopped in the middle of a command or an edit, and cannot tell how it ended. See that no command of it still runs before you start the task again."
        }
        "nano_supervisor_incomplete" => "The reviewer ended without a decision.",
        "nano_review_source_limit" => "The change is too large for Nano to review.",
        reason if reason.starts_with("Task rejected ") => {
            "The work came back to Nano several times, and still does not fit your files or pass the checks there. The reason is below."
        }
        reason if reason.starts_with("Executor was dispatched ") => {
            "Nano started on this task several times and never got to the end of it. The runs show how far it came. A smaller task or another model may help."
        }
        reason => reason,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_sent_without_binary_contents_and_ends_at_a_line() {
        let text = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-GIT binary patch\n+two\n";
        let binary = "diff --git a/i.png b/i.png\nindex 1..2 100644\nGIT binary patch\n";
        let patch = format!("{binary}literal 9\nzcmV\n\nliteral 0\nHcmV\n\n{text}");
        let whole = format!("{binary}{text}");
        assert_eq!(readable_patch(&patch, 1000), (whole.clone(), false));
        assert_eq!(readable_patch(&patch, whole.len()), (whole.clone(), false));

        let (cut, was_cut) = readable_patch(&patch, whole.len() - 1);
        assert!(was_cut && whole.starts_with(&cut) && cut.ends_with("-GIT binary patch\n"));
    }

    #[test]
    fn a_failure_of_nano_is_said_in_words() {
        for code in [
            "nano_limit_tokens",
            "nano_limit_model_turns",
            "nano_limit_tool_calls",
            "nano_limit_retries",
            "nano_limit_no_progress",
            "nano_provider_failed",
            "nano_provider_protocol",
            "nano_provider_truncated",
            "nano_effect_unknown",
            "nano_supervisor_incomplete",
            "nano_review_source_limit",
        ] {
            let text = describe_failure(code);
            assert!(!text.contains("nano_") && text.ends_with('.'), "{text}");
        }
        let endless = "Executor was dispatched 6 times in one work phase without reaching review.";
        assert!(describe_failure(endless).contains("never got to the end"));
        let returned = describe_failure("Task rejected 3 times without resolution.");
        assert!(returned.contains("several times"), "{returned}");
        assert_eq!(describe_failure("tests failed"), "tests failed");
    }

    #[test]
    fn a_title_is_the_first_line_with_words_in_it() {
        assert_eq!(
            title("\n## Fix the parser\n\nMore"),
            Some("Fix the parser".into())
        );
        assert_eq!(title("  \n\n"), None);
        assert_eq!(title(&"x".repeat(500)).unwrap().len(), TITLE_CHARS);
    }

    #[test]
    fn the_graph_is_turned_on_without_touching_other_settings() {
        let fresh = "[checks]\ncommands = [\"true\"] # mine\n";
        let with_graph = |text| with_setting(text, "repository_graph", "enabled", true.into());
        let on = with_graph(fresh).unwrap();
        assert!(on.starts_with(fresh));
        assert!(on.ends_with("[repository_graph]\nenabled = true\n"), "{on}");

        let off = "[repository_graph]\nenabled = false\nexclude = [\"a\"]\n";
        assert_eq!(
            with_graph(off).unwrap(),
            "[repository_graph]\nenabled = true\nexclude = [\"a\"]\n"
        );
        assert!(with_graph("repository_graph = 1").is_err());

        // `ferrus init` explains each limit beside its value.
        let limits = "[limits]\nmax_parallel_tasks = 1 # one at a time\nmax_review_cycles = 3\n";
        assert_eq!(
            with_setting(limits, "limits", "max_parallel_tasks", 3.into()).unwrap(),
            limits.replace("= 1 #", "= 3 #")
        );
    }

    #[test]
    fn a_run_id_cannot_leave_the_session_directory() {
        let data = Path::new("/data");
        assert!(journal(data, "../../etc/passwd").is_err());
        assert!(
            journal(data, "run-1")
                .unwrap()
                .starts_with("/data/nano/sessions")
        );
    }
}
