//! The checks of a project: their part of `ferrus.toml`, and a run that the user starts.

use crate::{
    config::Config, nano::tools::Cancellation,
    server::tools::approve::acquire_canonical_approval_lock_at,
};
use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{CheckResult, CheckRun, ProjectState};
use std::{
    ops::Range,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};
use tokio::task::JoinHandle;

mod suggest;

pub(super) use suggest::suggest;

const FILE: &str = "ferrus.toml";
const NO_COMMANDS: &str = "[checks]\ncommands = []\n";

/// The `[checks]` table as it is in the file, with the comments right above and below it.
pub(super) async fn read() -> Result<String> {
    let text = tokio::fs::read_to_string(FILE)
        .await
        .context("Cannot read ferrus.toml")?;
    Ok(match section(&text)? {
        Some(range) => text[range].to_owned(),
        None => NO_COMMANDS.into(),
    })
}

/// Put this table in place of the present one, and keep the rest of the file as it is.
pub(super) async fn save(table: &str) -> Result<String> {
    commands(table)?;
    let text = tokio::fs::read_to_string(FILE)
        .await
        .context("Cannot read ferrus.toml")?;
    let text = with_section(&text, table)?;
    Config::from_toml(&text)?;
    tokio::fs::write(FILE, text)
        .await
        .context("Cannot write ferrus.toml")?;
    read().await
}

/// The commands in a text that is to be the `[checks]` table and nothing else.
fn commands(table: &str) -> Result<Vec<String>> {
    if table.trim().is_empty() {
        return Ok(Vec::new());
    }

    let document = table.parse::<toml_edit::DocumentMut>()?;
    ensure!(
        !document.is_empty(),
        "There are only comments. \"Suggest\" writes the commands they ask for."
    );
    if let Some((name, _)) = document.iter().find(|(name, _)| *name != "checks") {
        bail!("`{name}` does not belong here. The commands are under [checks].");
    }

    let checks = document["checks"]
        .as_table()
        .context("The commands are under a [checks] header")?;
    if let Some((name, _)) = checks.iter().find(|(name, _)| *name != "commands") {
        bail!("[checks] has no setting `{name}`. It has a list of `commands`.");
    }

    let list = checks
        .get("commands")
        .and_then(toml_edit::Item::as_array)
        .context("[checks] needs a list, such as commands = [\"cargo test\"]")?;
    list.iter()
        .map(|command| {
            let command = command.as_str().map(str::trim);
            let command = command.filter(|command| !command.is_empty());
            Ok(command.context("Each command is a text in quotes")?.into())
        })
        .collect()
}

fn with_section(text: &str, table: &str) -> Result<String> {
    let table = match table.trim() {
        "" => NO_COMMANDS.trim_end(),
        table => table,
    };
    Ok(match section(text)? {
        Some(range) => {
            // The end of the range has the line break, unless the file ends there.
            let after = &text[range.end..];
            format!("{}{table}\n{after}", &text[..range.start])
        }
        None => format!("{table}\n\n{}", text.trim_start()),
    })
}

/// Where the `[checks]` table is, if there is one.
fn section(text: &str) -> Result<Option<Range<usize>>> {
    let document =
        toml_edit::Document::parse(text.to_owned()).context("ferrus.toml is not valid TOML")?;
    let Some(item) = document.get("checks") else {
        return Ok(None);
    };
    let checks = item
        .as_table()
        .filter(|table| !table.is_dotted())
        .and_then(|table| Some((table, table.span()?)));
    let Some((checks, header)) = checks else {
        bail!("The checks in ferrus.toml are not under a [checks] header. Edit them there.");
    };

    let mut start = line_start(text, header.start);
    while start > 0 {
        let above = line_start(text, start - 1);
        if !is_comment(&text[above..start]) {
            break;
        }

        start = above;
    }

    // After the last setting there are only comments and the next header.
    let values = checks.iter().filter_map(|(_, value)| value.span());
    let last = values.map(|span| span.end).max().unwrap_or(header.start);
    let mut end = line_end(text, last.max(header.start));
    let mut below = end;
    while below < text.len() {
        let next = line_end(text, below);
        let line = &text[below..next];
        if is_comment(line) {
            below = next;
        } else {
            // A comment right above another header is about that one.
            if line.trim().is_empty() {
                end = below;
            }
            break;
        }
    }
    if below == text.len() {
        end = below;
    }
    Ok(Some(start..end))
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |line| line + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..]
        .find('\n')
        .map_or(text.len(), |line| at + line + 1)
}

const FIX: &str = "# Make the checks pass

The checks of the project fail in its files as they are now, before any change of this task. Run them, find the cause of each failure, and correct it.

- Correct what the checks complain about, and nothing else. If only the formatting is wrong, run the formatter
- Never change the checks themselves, and do not remove, skip, or weaken a test or a lint so that they pass
- Change a test only if it contradicts the specification or the documentation, and say so when you submit

## Acceptance criteria

- All checks of the project pass

## What failed";

/// The run of the checks that the user started last.
#[derive(Default)]
pub(super) struct Checks {
    shown: Arc<Mutex<Option<CheckRun>>>,
    /// The task that corrects what they found.
    fix: Option<String>,
    running: Option<(Cancellation, JoinHandle<()>)>,
}

impl Checks {
    pub(super) fn shown(&self) -> Option<CheckRun> {
        let shown = self.shown.lock();
        let run = shown.unwrap_or_else(PoisonError::into_inner).clone();
        run.map(|run| CheckRun {
            fix_task: self.fix.clone(),
            ..run
        })
    }

    /// The text of a task that makes the checks pass.
    pub(super) fn correction(&self) -> Result<String> {
        ensure!(self.fix.is_none(), "Nano corrects this already");
        let result = self.shown().and_then(|run| run.result);
        let failure = result.filter(|result| !result.passed);
        let report = failure.context("The checks did not fail")?.report;
        // The log is not in the worktree of the task, and Nano runs the checks itself.
        let report = report
            .split("Full log: ")
            .next()
            .unwrap_or_default()
            .trim_end();
        Ok(format!("{FIX}\n\n{report}\n"))
    }

    /// The checks run again once this task is complete.
    pub(super) fn corrected_by(&mut self, task_id: String) {
        self.fix = Some(task_id);
    }

    /// Forget the correcting task once it ended. Returns whether the checks are to run again, to
    /// say how the files are now.
    pub(super) fn settle(&mut self, state: &ProjectState) -> bool {
        let task = state
            .tasks
            .iter()
            .find(|task| self.fix.as_ref() == Some(&task.id));
        let done = task.is_some_and(|task| task.status == "complete");
        if done {
            self.fix = None;
        }

        done && self.shown().is_none_or(|run| run.result.is_some())
    }

    /// The user runs the checks again after the correction failed, so it can be asked for again.
    pub(super) fn give_up(&mut self, state: &ProjectState) {
        let failed = |id: &String| {
            let mut tasks = state.tasks.iter();
            tasks.all(|task| task.id != *id || task.status == "failed")
        };
        self.fix.take_if(|id| failed(id));
    }

    /// Run the commands in the files of the user, as they are now.
    pub(super) async fn start(&mut self, root: PathBuf, data_dir: PathBuf) -> Result<()> {
        let is_running = |(_, run): &(_, JoinHandle<()>)| !run.is_finished();
        ensure!(
            !self.running.as_ref().is_some_and(is_running),
            "The checks are running already"
        );
        let config = Config::load().await?;
        ensure!(
            !commands(&read().await?)?.is_empty(),
            "The project has no checks. Set them in Settings."
        );

        let started_at = crate::project::timestamp();
        show(&self.shown, started_at.clone(), None);
        let (stop, shown) = (Cancellation::default(), self.shown.clone());
        let stopped = stop.clone();
        let run = tokio::spawn(async move {
            let began = Instant::now();
            let result = tokio::select! {
                biased;
                _ = stopped.cancelled() => None,
                result = run(&config, root, data_dir, &stopped) => Some(result),
            };
            // A run that was stopped says nothing about the project.
            let Some(result) = result.filter(|_| !stopped.is_cancelled()) else {
                *shown.lock().unwrap_or_else(PoisonError::into_inner) = None;
                return;
            };
            let (passed, report) = result
                .unwrap_or_else(|error| (false, format!("The checks could not run: {error:#}")));
            let result = CheckResult {
                passed,
                report,
                seconds: began.elapsed().as_secs(),
            };
            show(&shown, started_at, Some(result));
        });
        self.running = Some((stop, run));
        Ok(())
    }

    /// Stop the commands, and wait until their processes are gone.
    pub(super) async fn stop(&mut self) {
        if let Some((stop, run)) = self.running.take() {
            stop.cancel();
            let _ = run.await;
        }
    }
}

fn show(shown: &Mutex<Option<CheckRun>>, started_at: String, result: Option<CheckResult>) {
    *shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(CheckRun {
        started_at,
        result,
        fix_task: None,
    });
}

async fn run(
    config: &Config,
    root: PathBuf,
    data_dir: PathBuf,
    stop: &Cancellation,
) -> Result<(bool, String)> {
    let id = crate::project::allocate_run_id("check", "user");
    // An integration changes the same files, and takes them back when its own checks fail.
    let lock = data_dir.join("canonical-approval.lock");
    let _lock = acquire_canonical_approval_lock_at(&lock, &id).await?;
    let logs = root.join(".ferrus/logs");
    tokio::fs::create_dir_all(&logs).await?;
    let log = logs.join(format!("check_user_{id}.txt"));
    let (passed, report, _) = crate::nano::checks::run(config, &root, &log, stop).await?;
    Ok((passed, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "# Settings of Ferrus\n\n# Rust checks\n[checks]\ncommands = [ # all\n  \"cargo fmt --check\",\n  \"cargo test\", # slow\n]\n# keep them fast\n\n# Limits\n[limits]\nmax_check_retries = 20 # many\n\n[hq.executor]\nagent = \"nano\"\n";

    fn table(text: &str) -> &str {
        &text[section(text).unwrap().unwrap()]
    }

    #[test]
    fn the_table_is_read_with_its_comments_and_nothing_else() {
        assert_eq!(
            table(CONFIG),
            "# Rust checks\n[checks]\ncommands = [ # all\n  \"cargo fmt --check\",\n  \"cargo test\", # slow\n]\n# keep them fast\n"
        );
        assert_eq!(
            table("[checks]\ncommands = []\n# Limits\n[limits]\n"),
            NO_COMMANDS
        );
        assert_eq!(table("[limits]\n\n[checks]"), "[checks]");
        assert_eq!(table("[checks]\n# none yet"), "[checks]\n# none yet");
        assert_eq!(section("[limits]\n").unwrap(), None);
        assert!(section("checks = { commands = [] }\n").is_err());
        assert!(section("checks.commands = []\n").is_err());
    }

    #[test]
    fn another_table_takes_its_place_and_the_file_stays_as_it_is() {
        let new = "# Go\n[checks]\ncommands = [\"go vet ./...\"]";
        let changed = with_section(CONFIG, new).unwrap();
        assert_eq!(table(&changed), format!("{new}\n"));
        assert_eq!(
            changed.replace(new, "?"),
            CONFIG.replace(table(CONFIG).trim_end(), "?")
        );
        // Saving what was read changes nothing, however often.
        assert_eq!(with_section(CONFIG, table(CONFIG)).unwrap(), CONFIG);

        let cleared = with_section(CONFIG, " \n").unwrap();
        assert_eq!(table(&cleared), NO_COMMANDS);
        let added = with_section("[limits]\n", new).unwrap();
        assert_eq!(added, format!("{new}\n\n[limits]\n"));
        assert_eq!(with_section("[checks]", new).unwrap(), format!("{new}\n"));
    }

    #[test]
    fn only_a_list_of_commands_is_accepted_and_the_refusal_says_why() {
        assert_eq!(commands("").unwrap(), Vec::<String>::new());
        assert_eq!(
            commands("[checks]\ncommands = [\"a\", 'b']").unwrap(),
            ["a", "b"]
        );
        for (text, reason) in [
            ("# Rust checks", "Suggest"),
            ("[checks]\ncommands = [", "TOML parse error"),
            (
                "[checks]\ncommands = []\n[limits]",
                "`limits` does not belong",
            ),
            ("[checks]\ncommand = []", "no setting `command`"),
            ("[checks]", "needs a list"),
            ("[checks]\ncommands = \"cargo test\"", "needs a list"),
            ("[checks]\ncommands = [\"\"]", "text in quotes"),
            ("[checks]\ncommands = [1]", "text in quotes"),
        ] {
            let error = commands(text).unwrap_err().to_string();
            assert!(error.contains(reason), "{text}: {error}");
        }
    }
}
