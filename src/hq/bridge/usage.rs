//! What Nano spent on a task or on a specification, from the journals of its runs.

use super::project::{TASKLESS, is_nano, journal};
use crate::{
    agents::DefinitionMode,
    nano::{
        conversation::Records,
        session::SessionEvent,
        statistics::{Counter, Source, Statistics},
        supervisor,
        tools::ToolOutcome,
    },
    project::{self as runtime, RunRecord},
};
use anyhow::Result;
use ferrus::bridge::{
    ConversationKind, UsageOf, UsageReport, UsageShare, UsageSource, UsageTotals, UsedBy, UsedPart,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// Every run there is.
const RUNS: usize = i64::MAX as usize;

/// The journals read so far, by run. Each is read once, and then only what is new.
#[derive(Clone, Default)]
pub(super) struct Usage(Arc<Mutex<HashMap<String, Journal>>>);

struct Journal {
    records: Records,
    counter: Counter,
    session: Session,
}

/// What a taskless session was for.
#[derive(Default)]
struct Session {
    profile: Option<DefinitionMode>,
    spec: Option<String>,
}

impl Session {
    fn follow(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::Started { input, .. } => {
                self.profile = supervisor::profile_of(input);
                self.spec = supervisor::spec_of(input).map(str::to_owned);
            }
            // A new specification has its path once it is saved.
            SessionEvent::ToolResult {
                outcome: ToolOutcome::Success(result),
                ..
            } if self.profile == Some(DefinitionMode::Spec)
                && result["status"] == "definition_saved" =>
            {
                self.spec = result["path"].as_str().map(str::to_owned);
            }
            _ => {}
        }
    }

    fn kind(&self) -> Option<ConversationKind> {
        Some(match self.profile? {
            DefinitionMode::Plan => return None,
            DefinitionMode::Task => ConversationKind::Tasks,
            DefinitionMode::Spec => ConversationKind::Spec,
            DefinitionMode::Archive => ConversationKind::Archive,
            DefinitionMode::SpecReview => ConversationKind::Review,
        })
    }
}

impl Journal {
    fn new(path: PathBuf, run_id: &str) -> Self {
        Self {
            records: Records::new(path, run_id.into()),
            counter: Counter::default(),
            session: Session::default(),
        }
    }

    /// Read what is new. What came before a damaged record still counts.
    fn follow(&mut self) {
        let (counter, session) = (&mut self.counter, &mut self.session);
        while let Ok(true) = self.records.replay(|record, replay| {
            counter.count(record, replay);
            session.follow(&record.event);
        }) {}
    }
}

/// Adds up runs, and keeps what each part of the whole used.
#[derive(Default)]
struct Sum {
    total: Statistics,
    parts: Vec<(UsedBy, Statistics)>,
    uncounted_runs: u64,
}

impl Sum {
    fn add(&mut self, by: UsedBy, statistics: &Statistics) {
        self.total.add(statistics);
        match self.parts.iter_mut().find(|(other, _)| *other == by) {
            Some((_, part)) => part.add(statistics),
            None => self.parts.push((by, statistics.clone())),
        }
    }

    fn report(self) -> UsageReport {
        UsageReport {
            total: shown(self.total),
            parts: self
                .parts
                .into_iter()
                .map(|(by, statistics)| UsedPart {
                    by,
                    usage: shown(statistics),
                })
                .collect(),
            uncounted_runs: self.uncounted_runs,
        }
    }
}

impl Usage {
    pub(super) async fn report(self, of: UsageOf, data_dir: PathBuf) -> Result<UsageReport> {
        let mut runs = runtime::list_runs(RUNS).await?;
        runs.sort_by(|a, b| (&a.started_at, &a.id).cmp(&(&b.started_at, &b.id)));
        let tasks = match &of {
            UsageOf::Task { id } => vec![id.clone()],
            UsageOf::Spec { path } => {
                let tasks = runtime::list_tasks_for_spec(path).await?;
                tasks.into_iter().map(|task| task.id).collect()
            }
        };
        tokio::task::spawn_blocking(move || self.sum(&of, &runs, &tasks, &data_dir)).await?
    }

    fn sum(
        &self,
        of: &UsageOf,
        runs: &[RunRecord],
        tasks: &[String],
        data_dir: &Path,
    ) -> Result<UsageReport> {
        let mut journals = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut sum = Sum::default();
        for run in runs {
            let taskless = run.task_id == TASKLESS;
            let wanted = match of {
                UsageOf::Spec { .. } if taskless => {
                    is_nano(run) && run.role == crate::agent_id::ROLE_SUPERVISOR
                }
                _ => tasks.contains(&run.task_id),
            };
            if !wanted {
                continue;
            }

            let path = journal(data_dir, &run.id)?;
            if !is_nano(run) || !path.is_file() {
                sum.uncounted_runs += u64::from(!taskless);
                continue;
            }

            let journal = journals
                .entry(run.id.clone())
                .or_insert_with(|| Journal::new(path, &run.id));
            journal.follow();
            let by = match of {
                UsageOf::Task { .. } => UsedBy::Run { id: run.id.clone() },
                UsageOf::Spec { path } if taskless => {
                    let session = &journal.session;
                    match session.kind() {
                        Some(kind) if session.spec.as_ref() == Some(path) => {
                            UsedBy::Conversations { kind }
                        }
                        _ => continue,
                    }
                }
                UsageOf::Spec { .. } => UsedBy::Task {
                    id: run.task_id.clone(),
                },
            };
            sum.add(by, &journal.counter.statistics);
        }
        Ok(sum.report())
    }
}

fn shown(statistics: Statistics) -> UsageTotals {
    let mut shares: Vec<_> = statistics
        .sources
        .into_iter()
        .filter(|(_, tokens)| *tokens > 0)
        .map(|(source, tokens)| UsageShare {
            source: match source {
                Source::Tools => UsageSource::Tools,
                Source::SystemPrompt => UsageSource::SystemPrompt,
                Source::Messages => UsageSource::Messages,
                Source::Answers => UsageSource::Answers,
                Source::Reasoning => UsageSource::Reasoning,
                Source::Results(tool) => UsageSource::Results { tool },
            },
            tokens,
        })
        .collect();
    shares.sort_by_key(|share| std::cmp::Reverse(share.tokens));
    UsageTotals {
        requests: statistics.requests,
        failed_requests: statistics.failed_requests,
        empty_answers: statistics.empty_answers,
        empty_answer_tokens: statistics.empty_answer_tokens,
        tool_calls: statistics.tool_calls,
        input_tokens: statistics.input_tokens,
        output_tokens: statistics.output_tokens,
        cached_tokens: statistics.cached_tokens,
        reasoning_tokens: statistics.reasoning_tokens,
        estimated: statistics.estimated,
        model_seconds: statistics.model_ms / 1000,
        tool_seconds: statistics.tool_ms / 1000,
        largest_request: statistics.largest_request,
        context_window: statistics.context_window,
        shares,
    }
}
