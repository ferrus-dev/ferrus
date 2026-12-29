//! The specifications of a project: the files in its directory, and the ones in its archive.

use super::project::title;
use crate::{
    config::Config,
    project::{self as runtime, SpecArchive, TaskRecord},
    specs::{self, MilestoneReadiness, SpecDocument},
};
use anyhow::{Context, Result};
use ferrus::bridge::{
    Author, Milestone, PATCH_BYTES, ReviewDetails, SPEC_BYTES, SpecDetails, SpecReview, SpecSummary,
};
use std::{collections::BTreeMap, path::Path};

/// A specification by its file, its last archive, or both.
struct Source {
    path: String,
    in_project: bool,
    archive: Option<SpecArchive>,
}

struct Document {
    text: String,
    spec: SpecDocument,
    archived_at: Option<String>,
}

/// Open specifications first, then the archived ones, each the newest first.
pub(super) async fn list() -> Result<Vec<SpecSummary>> {
    let mut summaries = Vec::new();
    for source in sources().await? {
        let document = source.load().await.ok();
        let milestones = document
            .as_ref()
            .map_or(&[][..], |document| &document.spec.milestones);
        summaries.push(SpecSummary {
            title: heading(
                document.as_ref().map(|document| &*document.text),
                &source.path,
            ),
            milestones: milestones.len(),
            completed: milestones.iter().filter(|item| item.completed).count(),
            archived_at: match document {
                Some(document) => document.archived_at,
                None => source.archive.map(|archive| archive.closed_at),
            },
            path: source.path,
        });
    }

    summaries.sort_by(|a, b| {
        a.archived_at
            .is_some()
            .cmp(&b.archived_at.is_some())
            .then_with(|| (&b.archived_at, &b.path).cmp(&(&a.archived_at, &a.path)))
    });
    Ok(summaries)
}

/// Only a listed specification can be read: `path` comes from the frontend.
pub(super) async fn read(path: &str) -> Result<SpecDetails> {
    let source = sources()
        .await?
        .into_iter()
        .find(|source| source.path == path)
        .with_context(|| format!("{path} is not a specification of this project"))?;
    let document = source.load().await?;
    let tasks = runtime::list_tasks_for_spec(&source.path).await?;
    let (archive_blocker, review_blocker) = match document.archived_at {
        Some(_) => (None, None),
        None => {
            let root = runtime::canonical_project_root().await?;
            (
                runtime::archive_blocker(&document.spec, &tasks),
                runtime::spec_review_blocker(&root, &source.path, &tasks).await?,
            )
        }
    };
    let data_dir = runtime::current_project_data_dir().await?;
    let mut reviews = Vec::new();
    for review in runtime::spec_reviews().await? {
        if review.spec_path == source.path {
            reviews.push(summary(review, &data_dir).await);
        }
    }
    Ok(SpecDetails {
        archive_blocker,
        review_blocker,
        reviews,
        title: heading(Some(&document.text), &source.path),
        path: source.path,
        milestones: milestones(&document.spec, &tasks)
            .into_iter()
            .map(|milestone| Milestone {
                // Nothing starts from the archive.
                ready: milestone.ready && document.archived_at.is_none(),
                ..milestone
            })
            .collect(),
        archived_at: document.archived_at,
        text: document.text,
    })
}

/// `id` comes from the frontend.
pub(super) async fn find_review(id: &str) -> Result<runtime::SpecReview> {
    let mut reviews = runtime::spec_reviews().await?.into_iter();
    reviews
        .find(|review| !id.is_empty() && review.id == id)
        .context("This review does not exist")
}

async fn summary(review: runtime::SpecReview, data_dir: &Path) -> SpecReview {
    let directory = runtime::review_dir(data_dir, &review.id);
    SpecReview {
        comments: crate::comments::read(&directory).await.len(),
        has_changes: directory.join("PATCH.diff").is_file(),
        id: review.id,
        report: review.report,
        task_id: review.task_id,
        reviewed_at: review.reviewed_at,
        earlier: review.archived,
    }
}

/// A review with the changes and the comments that were kept.
pub(super) async fn review(id: &str, data_dir: &Path) -> Result<ReviewDetails> {
    let review = find_review(id).await?;
    let directory = runtime::review_dir(data_dir, &review.id);
    let patch = tokio::fs::read(directory.join("PATCH.diff")).await.ok();
    let patch = patch
        .map(|patch| super::project::readable_patch(&String::from_utf8_lossy(&patch), PATCH_BYTES));
    let (patch, patch_cut) = patch.unzip();
    let mut comments = crate::comments::read(&directory).await;
    // Older ones do not say it. The Supervisor wrote them all for this review.
    for comment in comments.iter_mut().filter(|item| item.time().is_none()) {
        comment.written_at = Some(review.reviewed_at.clone());
    }
    let spec_path = review.spec_path.clone();
    // The specification may be gone since.
    let title = read(&spec_path).await.map(|details| details.title);
    Ok(ReviewDetails {
        spec_title: title.unwrap_or_else(|_| spec_path.clone()),
        spec_path,
        comments,
        review: summary(review, data_dir).await,
        patch,
        patch_cut: patch_cut.unwrap_or_default(),
    })
}

/// The comments of a review for the next one, without the lines that they are on.
async fn remarks(id: &str) -> Result<String> {
    let data_dir = runtime::current_project_data_dir().await?;
    let comments = crate::comments::read(&runtime::review_dir(&data_dir, id)).await;
    let own = comments.iter().filter(|item| item.by == Author::Supervisor);
    let listed = own.map(|item| {
        let note = item.note.then_some(" (a note, not to be corrected)");
        format!(
            "\n- {}, {}{}: {}",
            item.path,
            crate::comments::place(item),
            note.unwrap_or_default(),
            item.text.replace('\n', "\n  ")
        )
    });
    let listed: String = listed.collect();
    Ok(match listed.is_empty() {
        true => listed,
        false => format!("\n\nIts comments:{listed}"),
    })
}

/// The outline of the project, or the one that Ferrus has.
pub(super) async fn template() -> Result<String> {
    match tokio::fs::read_to_string(".ferrus/SPEC_TEMPLATE.md").await {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(crate::templates::SPEC_TEMPLATE.into())
        }
        Err(error) => Err(error).context("Cannot read .ferrus/SPEC_TEMPLATE.md"),
    }
}

/// Save a specification written by the user, under the rules for the ones Nano writes.
pub(super) async fn create(markdown: String) -> Result<String> {
    anyhow::ensure!(
        markdown.len() <= SPEC_BYTES,
        "The specification is {} KB, over the {} KB that Nano reads whole",
        markdown.len().div_ceil(1024),
        SPEC_BYTES / 1024
    );
    specs::check_new_spec(&markdown)?;
    let created = crate::server::tools::create_spec::create(markdown).await?;
    Ok(name(&created.path))
}

/// What Nano is told about a specification that is ready to be archived.
pub(super) async fn archive_prompt(path: &str) -> Result<String> {
    let details = read(path).await?;
    anyhow::ensure!(
        details.archived_at.is_none(),
        "{path} is already in the archive"
    );
    if let Some(blocker) = details.archive_blocker {
        anyhow::bail!("Cannot archive the specification: {blocker}");
    }

    let tasks = runtime::list_tasks_for_spec(path).await?;
    let context = super::archive_spec_prompt_context(path, &tasks);
    Ok(super::agent_manager::supervisor_archive_spec_prompt(
        &context,
    ))
}

/// The same path, while the specification is still worked on. New work for an archived one would
/// belong to nothing.
pub(super) async fn open_path(path: Option<&str>) -> Option<String> {
    let details = read(path?).await.ok()?;
    details.archived_at.is_none().then_some(details.path)
}

/// What Nano is told about a specification whose whole change it reviews.
pub(super) async fn review_prompt(path: &str) -> Result<String> {
    let details = read(path).await?;
    anyhow::ensure!(
        details.archived_at.is_none(),
        "{path} is already in the archive"
    );
    if let Some(blocker) = details.review_blocker {
        anyhow::bail!("Cannot review the specification: {blocker}");
    }

    let checks = Config::load().await?.checks.commands;
    let mut lines = vec![
        format!("Spec path: {path}"),
        if checks.is_empty() {
            "Checks: none. Nothing was built or tested when the tasks were accepted.".into()
        } else {
            format!("Checks that passed for each task: {}", checks.join("; "))
        },
        "Tasks:".into(),
    ];
    let tasks = runtime::list_tasks_for_spec(path).await?;
    let is_open = |task: &TaskRecord| {
        let status = task.status.parse::<runtime::TaskStatus>();
        !status.is_ok_and(runtime::TaskStatus::is_terminal)
    };
    lines.extend(super::planning::linked_tasks(&tasks));
    let milestones = details.milestones.iter().filter(|item| !item.completed);
    let to_come: Vec<_> = milestones
        .map(|item| format!("- Milestone {}: {}", item.id, item.title))
        .chain(
            tasks
                .iter()
                .filter(|task| is_open(task))
                .map(|task| format!("- Task {}: {}", task.id, task.status)),
        )
        .collect();
    if !to_come.is_empty() {
        lines.push(format!(
            "\nWORK IN PROGRESS. The diff does not have these yet, and that is no finding:\n{}",
            to_come.join("\n")
        ));
    }
    if let Some(review) = details.review() {
        let answer = match &review.task_id {
            Some(id) => {
                let task = tasks.iter().find(|task| task.id == *id);
                let status = task.map_or("removed", |task| &task.status);
                if task.is_some_and(is_open) {
                    format!(
                        "Task {id} ({status}) is to correct what it found: ask for none of that again."
                    )
                } else {
                    format!(
                        "Task {id} ({status}) was to correct what it found: see whether it did."
                    )
                }
            }
            None => "It asked for no corrections.".into(),
        };
        lines.push(format!(
            "\nThe review before this one, at {}. {answer}\n\n{}{}",
            review.reviewed_at,
            review.report,
            remarks(&review.id).await?
        ));
    }
    Ok(super::agent_manager::supervisor_spec_review_prompt(
        &lines.join("\n"),
    ))
}

/// What Nano is told about the milestones to prepare tasks for, and their IDs in its order.
pub(super) async fn tasks_prompt(
    path: &str,
    milestones: &[String],
) -> Result<(String, Vec<String>)> {
    anyhow::ensure!(!milestones.is_empty(), "Which milestones to start?");
    let details = read(path).await?;
    anyhow::ensure!(
        details.archived_at.is_none(),
        "{path} is in the archive, so its milestones cannot be started"
    );
    let mut plan = super::build_run_plan(path).await?;
    for id in milestones {
        if let Some(milestone) = plan.skipped.iter().find(|milestone| milestone.id == *id) {
            anyhow::bail!("Cannot start {}: {}", milestone.title, milestone.reason);
        }
        anyhow::ensure!(
            plan.eligible.iter().any(|milestone| milestone.id == *id),
            "{path} has no milestone {id}"
        );
    }

    plan.eligible
        .retain(|milestone| milestones.contains(&milestone.id));
    let count = plan.eligible.len();
    let context = super::run_plan_prompt_context(&plan, count);
    Ok((
        super::agent_manager::supervisor_batch_task_prompt(&context, count),
        plan.eligible
            .into_iter()
            .map(|milestone| milestone.id)
            .collect(),
    ))
}

/// `tasks` may include those of other specifications.
pub(super) fn milestones(spec: &SpecDocument, tasks: &[TaskRecord]) -> Vec<Milestone> {
    let working_on = |id: &str| {
        tasks
            .iter()
            .find(|task| {
                task.spec_path.as_deref() == Some(&*spec.path)
                    && task.milestone_id.as_deref() == Some(id)
                    && !task
                        .status
                        .parse::<runtime::TaskStatus>()
                        .is_ok_and(runtime::TaskStatus::is_terminal)
            })
            .map(|task| task.id.clone())
    };
    spec.milestone_plan()
        .into_iter()
        .map(|item| Milestone {
            task: working_on(&item.milestone.id),
            id: item.milestone.id,
            title: item.milestone.title,
            completed: item.milestone.completed,
            ready: matches!(item.readiness, MilestoneReadiness::Ready),
        })
        .collect()
}

/// The first heading of the document, or the name of its file.
pub(super) fn heading(text: Option<&str>, path: &str) -> String {
    text.and_then(|text| text.lines().find(|line| line.trim().starts_with("# ")))
        .and_then(title)
        .unwrap_or_else(|| specs::spec_display_name(path))
}

async fn sources() -> Result<Vec<Source>> {
    let mut sources = BTreeMap::new();
    let directory = Config::load().await?.spec.directory;
    // A project without specifications has no directory for them.
    if tokio::fs::try_exists(directory.trim()).await? {
        for path in specs::list_spec_paths().await? {
            let source = Source {
                path: name(&path),
                in_project: true,
                archive: None,
            };
            sources.insert(source.path.clone(), source);
        }
    }

    for archive in runtime::list_spec_archives().await? {
        let path = name(&archive.spec_path);
        let source = sources.entry(path.clone()).or_insert(Source {
            path,
            in_project: false,
            archive: None,
        });
        source.archive = Some(archive);
    }

    Ok(sources.into_values().collect())
}

/// Ferrus records paths with `/` on every system.
fn name(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

impl Source {
    /// An archived specification is read from its archive, where nothing changes it. One that got
    /// open milestones since then is being worked on again, so its file counts.
    async fn load(&self) -> Result<Document> {
        let file = if self.in_project {
            tokio::fs::read_to_string(&self.path)
                .await
                .with_context(|| format!("Cannot read {}", self.path))
        } else {
            Err(anyhow::anyhow!("{} is no longer there", self.path))
        };
        let file = file.map(|text| (specs::parse_spec(&self.path, &text), text));
        let open = |spec: &SpecDocument| spec.milestones.iter().any(|item| !item.completed);
        let archive = self
            .archive
            .as_ref()
            .filter(|_| !matches!(&file, Ok((spec, _)) if open(spec)));
        let Some(archive) = archive else {
            let (spec, text) = file?;
            return Ok(Document {
                text,
                spec,
                archived_at: None,
            });
        };

        let copy = Path::new(&archive.archive_dir).join("spec.md");
        let (spec, text) = match tokio::fs::read_to_string(&copy).await {
            Ok(text) => (specs::parse_spec(&self.path, &text), text),
            Err(error) => file.with_context(|| {
                format!("Cannot read the archived copy {}: {error}", copy.display())
            })?,
        };
        Ok(Document {
            text,
            spec,
            archived_at: Some(archive.closed_at.clone()),
        })
    }
}
