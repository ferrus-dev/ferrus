//! What the user can change of the settings in `ferrus.toml`: those that matter for Nano.

use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// A number that the work on tasks goes by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    /// How many tasks Nano may work on at the same time.
    ParallelTasks,
    /// The failed check in a row with which a task fails.
    CheckRetries,
    /// The return from the project to Nano with which a task fails.
    ReviewCycles,
    /// How many times Nano is started on a task before it submits. Zero is no limit.
    ExecutorDispatches,
    /// How many lines Nano gets of what a failed check printed, the last ones.
    FeedbackLines,
    /// After how many seconds a task goes on whose work ended without a word.
    LeaseSeconds,
}

impl Limit {
    /// What can be set. The file may have another number.
    pub fn range(self) -> RangeInclusive<u64> {
        match self {
            // More would only wait for the model server.
            Self::ParallelTasks => 1..=16,
            Self::CheckRetries | Self::ReviewCycles => 1..=100,
            Self::ExecutorDispatches => 0..=100,
            // Nano gets 4 KB of a report, whatever the number of lines.
            Self::FeedbackLines => 1..=200,
            // Nano renews a lease three times before it ends, and a busy computer may be late.
            Self::LeaseSeconds => 30..=3600,
        }
    }
}

/// The [`Limit`]s as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub parallel_tasks: u64,
    pub check_retries: u64,
    pub review_cycles: u64,
    pub executor_dispatches: u64,
    pub feedback_lines: u64,
    pub lease_seconds: u64,
}

impl Limits {
    pub fn get(&self, limit: Limit) -> u64 {
        match limit {
            Limit::ParallelTasks => self.parallel_tasks,
            Limit::CheckRetries => self.check_retries,
            Limit::ReviewCycles => self.review_cycles,
            Limit::ExecutorDispatches => self.executor_dispatches,
            Limit::FeedbackLines => self.feedback_lines,
            Limit::LeaseSeconds => self.lease_seconds,
        }
    }
}

/// A switch of the repository graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphSwitch {
    Enabled,
    /// It has files that Git does not track yet, unless Git ignores them.
    Untracked,
    /// It has folders for what a build writes, such as `dist`.
    Generated,
    /// It has folders with the code of others, such as `vendor`.
    Vendor,
}

/// The repository graph helps Nano to find code. Nothing depends on it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Graph {
    pub enabled: bool,
    pub untracked: bool,
    pub generated: bool,
    pub vendor: bool,
}

impl Graph {
    pub fn get(&self, switch: GraphSwitch) -> bool {
        match switch {
            GraphSwitch::Enabled => self.enabled,
            GraphSwitch::Untracked => self.untracked,
            GraphSwitch::Generated => self.generated,
            GraphSwitch::Vendor => self.vendor,
        }
    }
}
