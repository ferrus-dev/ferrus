//! The settings in `ferrus.toml` that the window shows and changes. The checks have a module of their own.

use crate::{
    config::{Config, LeaseConfig, LimitsConfig, SpecConfig},
    repository_graph::{config::RepositoryGraphConfig, domain::RepoPath},
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Graph, GraphSwitch, Limit, Limits};
use toml_edit::{DocumentMut, Item, Table, Value};

const FILE: &str = "ferrus.toml";

pub(super) struct Settings {
    pub(super) graph: Graph,
    pub(super) limits: Limits,
    pub(super) spec_directory: String,
    /// Whether there is a command that tests the work of a task.
    pub(super) has_checks: bool,
}

pub(super) async fn read() -> Result<Settings> {
    let text = match tokio::fs::read_to_string(FILE).await {
        // The branch that is checked out may not have it. The user can still go to another one.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        text => text.context("Cannot read ferrus.toml")?,
    };
    from_toml(&text)
}

fn from_toml(text: &str) -> Result<Settings> {
    let graph = RepositoryGraphConfig::from_ferrus_toml(text)?;
    // The queue refuses to start with other settings it cannot read, and says so.
    let (commands, limits, lease, spec) = match Config::from_toml(text) {
        Ok(config) => (
            config.checks.commands,
            config.limits,
            config.lease,
            config.spec,
        ),
        Err(_) => (
            Vec::new(),
            LimitsConfig::default(),
            LeaseConfig::default(),
            SpecConfig::default(),
        ),
    };
    Ok(Settings {
        graph: Graph {
            enabled: graph.enabled,
            untracked: graph.source.include_untracked,
            generated: graph.source.include_generated,
            vendor: graph.source.include_vendor,
        },
        limits: Limits {
            // The scheduler takes zero for one.
            parallel_tasks: limits.max_parallel_tasks.max(1) as u64,
            check_retries: limits.max_check_retries.into(),
            review_cycles: limits.max_review_cycles.into(),
            executor_dispatches: limits.max_executor_dispatches.into(),
            feedback_lines: limits.max_feedback_lines as u64,
            lease_seconds: lease.ttl_secs,
        },
        spec_directory: spec.directory,
        has_checks: commands.iter().any(|command| !command.trim().is_empty()),
    })
}

pub(super) async fn set_limit(limit: Limit, value: u64) -> Result<()> {
    let (table, name) = match limit {
        Limit::ParallelTasks => ("limits", "max_parallel_tasks"),
        Limit::CheckRetries => ("limits", "max_check_retries"),
        Limit::ReviewCycles => ("limits", "max_review_cycles"),
        Limit::ExecutorDispatches => ("limits", "max_executor_dispatches"),
        Limit::FeedbackLines => ("limits", "max_feedback_lines"),
        Limit::LeaseSeconds => ("lease", "ttl_secs"),
    };
    let range = limit.range();
    ensure!(
        range.contains(&value),
        "{table}.{name} can be {} to {}",
        range.start(),
        range.end()
    );
    change(&[table], name, i64::try_from(value)?.into()).await
}

pub(super) async fn set_graph(switch: GraphSwitch, on: bool) -> Result<()> {
    const SOURCE: &[&str] = &["repository_graph", "source"];
    let (tables, name) = match switch {
        GraphSwitch::Enabled => (&SOURCE[..1], "enabled"),
        GraphSwitch::Untracked => (SOURCE, "include_untracked"),
        GraphSwitch::Generated => (SOURCE, "include_generated"),
        GraphSwitch::Vendor => (SOURCE, "include_vendor"),
    };
    change(tables, name, on.into()).await
}

pub(super) async fn set_spec_directory(path: &str) -> Result<()> {
    let directory = spec_directory(path)?;
    let is_file = tokio::fs::metadata(&directory)
        .await
        .is_ok_and(|there| !there.is_dir());
    ensure!(!is_file, "{directory} is a file, not a folder");
    change(&["spec"], "directory", directory.into()).await
}

/// The folder as `ferrus.toml` is to have it. Nano reads only what is in the project, and the other
/// people who work on it have the same file.
fn spec_directory(path: &str) -> Result<String> {
    let path = path.trim().trim_end_matches(['/', '\\']);
    let path = path.strip_prefix("./").unwrap_or(path);
    let directory = RepoPath::new(path)
        .ok()
        .context("Enter a folder inside of the project, such as docs/specs")?;
    let first = directory.as_str().split('/').next().unwrap_or_default();
    let is_reserved = [".git", ".ferrus"]
        .iter()
        .any(|name| first.eq_ignore_ascii_case(name));
    ensure!(!is_reserved, "{first} is not for files of the project");
    Ok(directory.to_string())
}

/// Change one setting and keep the rest of the file as it is.
async fn change(tables: &[&str], name: &str, value: Value) -> Result<()> {
    let text = tokio::fs::read_to_string(FILE)
        .await
        .context("Cannot read ferrus.toml")?;
    tokio::fs::write(FILE, with_setting(&text, tables, name, value)?)
        .await
        .context("Cannot write ferrus.toml")
}

/// The setting is in the last of the tables, each of which is in the one before it.
fn with_setting(text: &str, tables: &[&str], name: &str, mut value: Value) -> Result<String> {
    let mut document = text
        .parse::<DocumentMut>()
        .context("ferrus.toml is not valid TOML")?;
    let mut settings: &mut dyn toml_edit::TableLike = document.as_table_mut();
    for (depth, table) in tables.iter().enumerate() {
        let new = || {
            let mut new = Table::new();
            // One that only has other tables needs no header.
            new.set_implicit(depth + 1 < tables.len());
            Item::Table(new)
        };
        settings = settings
            .entry(table)
            .or_insert_with(new)
            .as_table_like_mut()
            .with_context(|| format!("[{}] in ferrus.toml is not a table", tables.join(".")))?;
    }
    // The comment after a value belongs to it.
    if let Some(present) = settings.get(name).and_then(Item::as_value) {
        *value.decor_mut() = present.decor().clone();
    }
    settings.insert(name, Item::Value(value));
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAPH: &[&str] = &["repository_graph"];
    const SOURCE: &[&str] = &["repository_graph", "source"];

    #[test]
    fn a_setting_is_changed_without_touching_the_others() {
        let fresh = "[checks]\ncommands = [\"true\"] # mine\n";
        let on = with_setting(fresh, GRAPH, "enabled", true.into()).unwrap();
        assert!(on.starts_with(fresh));
        assert!(on.ends_with("[repository_graph]\nenabled = true\n"), "{on}");

        let off = "[repository_graph]\nenabled = false\nexclude = [\"a\"]\n";
        assert_eq!(
            with_setting(off, GRAPH, "enabled", true.into()).unwrap(),
            "[repository_graph]\nenabled = true\nexclude = [\"a\"]\n"
        );
        assert!(with_setting("repository_graph = 1", GRAPH, "enabled", true.into()).is_err());

        // `ferrus init` explains each limit beside its value.
        let limits = "[limits]\nmax_parallel_tasks = 1 # one at a time\nmax_review_cycles = 3\n";
        assert_eq!(
            with_setting(limits, &["limits"], "max_parallel_tasks", 3.into()).unwrap(),
            limits.replace("= 1 #", "= 3 #")
        );
    }

    #[test]
    fn a_table_in_a_table_is_found_or_made_below_it() {
        let vendor = |text| with_setting(text, SOURCE, "include_vendor", true.into()).unwrap();
        let made = vendor("[checks]\ncommands = []\n");
        assert!(made.contains("[repository_graph.source]\ninclude_vendor = true\n"));
        assert!(!made.contains("[repository_graph]\n"), "{made}");

        let whole = "[repository_graph]\nenabled = true\n\n[hq.executor]\nagent = \"nano\"\n";
        for text in [
            vendor(whole),
            vendor("[repository_graph]\nsource = { include_vendor = false }\n"),
        ] {
            let settings = RepositoryGraphConfig::from_ferrus_toml(&text).unwrap();
            assert!(settings.source.include_vendor, "{text}");
            assert!(settings.source.include_untracked, "{text}");
        }
        assert!(vendor(whole).contains("[hq.executor]\nagent = \"nano\"\n"));
    }

    #[test]
    fn what_the_file_does_not_say_has_the_value_that_ferrus_uses() {
        let settings = from_toml("").unwrap();
        assert_eq!(
            settings.limits,
            Limits {
                parallel_tasks: 1,
                check_retries: 20,
                review_cycles: 3,
                executor_dispatches: 6,
                feedback_lines: 30,
                lease_seconds: 90,
            }
        );
        assert_eq!(settings.spec_directory, "docs/specs");
        assert!(!settings.graph.enabled && settings.graph.untracked);

        let text = "[checks]\ncommands = ['a']\n[limits]\nmax_parallel_tasks = 0\nmax_executor_dispatches = 0\n[lease]\nttl_secs = 5\n[spec]\ndirectory = 'specs'\n";
        let settings = from_toml(text).unwrap();
        assert!(settings.has_checks);
        assert_eq!(settings.limits.parallel_tasks, 1);
        assert_eq!(settings.limits.executor_dispatches, 0);
        assert_eq!(settings.limits.lease_seconds, 5);
        assert_eq!(settings.spec_directory, "specs");
    }

    #[test]
    fn specifications_are_in_a_folder_of_the_project() {
        for (path, directory) in [
            (" docs/specs/ ", "docs/specs"),
            ("./specs", "specs"),
            ("docs\\specs", "docs/specs"),
            (".github/specs", ".github/specs"),
        ] {
            assert_eq!(spec_directory(path).unwrap(), directory);
        }
        for path in [
            "", " ", ".", "/", "/tmp", "../specs", "a/../b", "a//b", "C:\\a", ".git/a", ".Ferrus",
        ] {
            assert!(spec_directory(path).is_err(), "{path}");
        }
    }
}
