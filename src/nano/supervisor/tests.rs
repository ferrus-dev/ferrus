use super::*;
use crate::nano::{coding::CodingTools, provider::*, workspace};
use std::path::Path;

const SPEC: &str = "# Feature\n\n## Milestones\n\n- [ ] #1.0 Implement feature\n  - ID: m1.0\n  - Depends on: none\n";

#[test]
fn authoring_previews_present_the_proposed_document_instead_of_json() {
    for (name, arguments, expected) in [
        (
            "archive_spec",
            json!({"input":{"spec_path":"docs/spec.md","outcome":"## Outcome\n\nDelivered \"feature\""}}),
            "Specification: docs/spec.md\n\n## Outcome\n\nDelivered \"feature\"",
        ),
        ("create_spec", json!({"markdown":SPEC}), SPEC),
        (
            "enqueue_task",
            json!({"input":{"description":"Implement feature","spec_path":"docs/spec.md","milestone_id":"m1.0"}}),
            "Specification: docs/spec.md\nMilestone: m1.0\n\nImplement feature",
        ),
    ] {
        assert_eq!(
            Operation::parse(name, &arguments).unwrap().preview(),
            expected
        );
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    previous: PathBuf,
    root: PathBuf,
    data: PathBuf,
    binding: Binding,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::env::set_current_dir(&self.previous).unwrap();
    }
}

impl Fixture {
    async fn new(mode: DefinitionMode) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let data = root.join(".ferrus/projects/test-project");
        std::fs::create_dir_all(&data).unwrap();
        let previous = std::env::current_dir().unwrap();
        std::env::set_current_dir(&root).unwrap();
        let local = project::LocalProjectRef {
            project_id: "test-project".into(),
            name: "test".into(),
            data_dir: data.to_string_lossy().into_owned(),
        };
        std::fs::write(
            root.join(".ferrus/project.toml"),
            toml::to_string(&local).unwrap(),
        )
        .unwrap();
        let metadata = project::ProjectMetadata {
            id: local.project_id,
            name: local.name,
            workspace_dir: root.to_string_lossy().into_owned(),
            ferrus_dir: root.join(".ferrus").to_string_lossy().into_owned(),
            vcs: None,
            origin_repo: None,
            default_branch: None,
            current_head: None,
            created_at: "2026-10-17T00:00:00Z".into(),
            last_opened_at: "2026-10-17T00:00:00Z".into(),
            version: 1,
        };
        std::fs::write(
            data.join("project.toml"),
            toml::to_string(&metadata).unwrap(),
        )
        .unwrap();
        std::fs::write(
            root.join("ferrus.toml"),
            "[checks]\ncommands = []\n[limits]\n",
        )
        .unwrap();
        project::record_run_started_for_task_with_workspace(
            "definition",
            "supervisor",
            "supervisor:nano:1",
            std::process::id(),
            Some("current"),
            root.to_string_lossy().into_owned(),
        )
        .await
        .unwrap();
        let binding = Binding::Interactive {
            project_root: root.clone(),
            project_id: "test-project".into(),
            data_dir: data.clone(),
            agent_id: "supervisor:nano:1".into(),
            run_id: "definition".into(),
            definition: Some(mode),
        };
        Self {
            _temp: temp,
            previous,
            root,
            data,
            binding,
        }
    }

    async fn tools(&self, mode: DefinitionMode) -> (SupervisorTools, FileJournal) {
        let journal = FileJournal::create(&self.data, "definition", Quotas::default()).unwrap();
        let coding = CodingTools {
            workspace: workspace::Workspace::new(&self.root, workspace::Limits::default()).unwrap(),
            commands: commands::Commands::trusted_local(
                &self.root,
                "definition",
                journal.directory(),
                commands::Limits::default(),
            )
            .unwrap(),
        };
        let native = NativeTools::new(
            self.binding.clone(),
            coding,
            instructions::Limits::default(),
        )
        .unwrap();
        (
            SupervisorTools {
                operation_schema: definition_schema(mode).unwrap(),
                native,
                scope: Scope {
                    binding: self.binding.clone(),
                    mode,
                    spec_path: project::read_project_selection()
                        .await
                        .unwrap()
                        .selected_spec,
                    named: false,
                    milestones: None,
                },
                goal: 1,
                saved: 0,
                changes: None,
                pending: None,
            },
            journal,
        )
    }

    fn count_tasks(&self) -> i64 {
        rusqlite::Connection::open(self.data.join("ferrus.db"))
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM tasks WHERE id != 'current'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }
}

fn call(name: &str, arguments: Value) -> ValidatedCall {
    ValidatedCall {
        call_id: "call-1".into(),
        provider_call_id: "provider-call".into(),
        name: name.into(),
        arguments,
    }
}

#[tokio::test]
async fn profile_tools_and_exact_run_role_are_independent_of_model_requests() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    for (mode, operation) in [
        (DefinitionMode::Plan, None),
        (DefinitionMode::Task, Some("enqueue_task")),
        (DefinitionMode::Spec, Some("create_spec")),
        (DefinitionMode::Archive, Some("archive_spec")),
        (DefinitionMode::SpecReview, Some(review::FINISH)),
    ] {
        let fixture = Fixture::new(mode).await;
        let (tools, _journal) = fixture.tools(mode).await;
        let names: Vec<_> = tools.descriptors().into_iter().map(|t| t.name).collect();
        assert_eq!(
            names.iter().any(|name| name == artifacts::NAME),
            is_for_one_spec(mode)
        );
        assert_eq!(
            names.iter().any(|name| name == review::CHANGES),
            mode == DefinitionMode::SpecReview
        );
        for name in [
            "enqueue_task",
            "create_spec",
            "archive_spec",
            review::FINISH,
        ] {
            // The journal takes no other result for the end of the session.
            assert!(saves_definition(name));
            assert_eq!(names.contains(&name.to_string()), operation == Some(name));
        }

        for name in [
            "exec",
            "apply_patch",
            "check",
            "submit",
            "approve",
            "reject",
            "consult",
            "wait_for_task",
        ] {
            assert!(!names.contains(&name.to_string()));
            assert!(tools.validate(name, &json!({})).is_err());
        }

        let mut scope = tools.scope.clone();
        if let Binding::Interactive { definition, .. } = &mut scope.binding {
            *definition = None;
        }

        assert!(scope.check().await.is_err());
        let db = rusqlite::Connection::open(fixture.data.join("ferrus.db")).unwrap();
        db.execute("UPDATE runs SET role='executor' WHERE id='definition'", [])
            .unwrap();
        assert!(tools.scope.check().await.is_err());
        assert_eq!(fixture.count_tasks(), 0);
    }
}

#[test]
fn invalid_tasks_specs_and_outcomes_are_rejected_before_authoring() {
    for args in [
        json!({"input":{"description":""}}),
        json!({"input":{"description":"Task","milestone_id":"m1"}}),
        json!({"input":{"description":"Task","unexpected":true}}),
        json!({"input":{"description":"Task"},"approved":true}),
    ] {
        assert!(Operation::parse("enqueue_task", &args).is_err());
    }

    for markdown in [
        "",
        "# No milestones",
        "## Missing title\n- [ ] #1.0 Feature\n  - ID: m1.0",
        "# Feature\n- [ ] #1.0 Missing ID",
        "# Feature\n- [ ] #1.0 A\n  - ID: same\n- [ ] #1.1 B\n  - ID: same",
        "# Feature\n- [ ] #1.0 A\n  - ID: m1.0\n- [ ] #1.1 Missing ID",
        "# Feature\n- [ ] #1.0 A\n  - ID: m1.0\n##  Outcome\nBypass archive",
    ] {
        assert!(
            Operation::parse("create_spec", &json!({"markdown":markdown})).is_err(),
            "{markdown}"
        );
    }

    assert!(Operation::parse("create_spec", &json!({"markdown":SPEC})).is_ok());
    assert!(
        Operation::parse(
            "archive_spec",
            &json!({"input":{"spec_path":"docs/spec.md","outcome":""}})
        )
        .is_err()
    );
}

#[tokio::test]
async fn task_authorization_requires_a_fresh_exact_human_confirmation() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Task).await;
    let (tools, _journal) = fixture.tools(DefinitionMode::Task).await;
    let (sender, mut receiver) = mpsc::channel(1);
    let mut host = SupervisorHost {
        scope: tools.scope.clone(),
        approver: Approver::Terminal(sender),
    };
    let call = call(
        "enqueue_task",
        json!({"input":{"description":"Approved task"}}),
    );
    let (authorization, _) = tokio::join!(host.authorize(&call), async {
        let request = receiver.recv().await.unwrap();
        assert_eq!(request.content, "Approved task");
        assert_eq!(request.tool, "enqueue_task");
        assert_eq!(fixture.count_tasks(), 0);
        request.reply.send(false).unwrap();
    });
    assert_eq!(authorization, Err(ToolError::Denied));
    assert_eq!(fixture.count_tasks(), 0);
    let (authorization, _) = tokio::join!(host.authorize(&call), async {
        let request = receiver.recv().await.unwrap();
        assert_eq!(fixture.count_tasks(), 0);
        request.reply.send(true).unwrap();
    });
    assert!(authorization.is_ok());
    assert_eq!(
        fixture.count_tasks(),
        0,
        "authorization alone cannot create an effect"
    );
}

#[tokio::test]
async fn duplicate_and_unknown_milestones_are_denied_before_approval() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Task).await;
    std::fs::create_dir(fixture.root.join("docs")).unwrap();
    std::fs::write(fixture.root.join("docs/spec.md"), SPEC).unwrap();
    let (mut tools, _journal) = fixture.tools(DefinitionMode::Task).await;
    let valid = call(
        "enqueue_task",
        json!({"input":{"description":"Implement the feature","spec_path":"docs/spec.md","milestone_id":"m1.0"}}),
    );
    assert!(matches!(
        tools.execute(&valid, &Cancellation::default()).await,
        ToolOutcome::Success(_)
    ));
    assert_eq!(fixture.count_tasks(), 1);
    let (sender, mut receiver) = mpsc::channel(1);
    let mut host = SupervisorHost {
        scope: tools.scope.clone(),
        approver: Approver::Terminal(sender),
    };
    assert!(host.authorize(&valid).await.is_err());
    let unknown = call(
        "enqueue_task",
        json!({"input":{"description":"Task","spec_path":"docs/spec.md","milestone_id":"missing"}}),
    );
    assert!(host.authorize(&unknown).await.is_err());
    assert!(receiver.try_recv().is_err());
    assert_eq!(fixture.count_tasks(), 1);
}

#[tokio::test]
async fn a_piped_session_saves_only_the_draft_whose_call_was_approved() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Spec).await;
    let (tools, journal) = fixture.tools(DefinitionMode::Spec).await;
    let path = journal.directory().join("events.jsonl");
    let provider = Drafts(
        ["# First", "# Second"]
            .map(|title| SPEC.replace("# Feature", title))
            .into_iter()
            .collect(),
    );
    let (sender, decisions) = mpsc::channel(8);
    for (call_id, approved) in [("call-9", true), ("call-1", false), ("call-2", true)] {
        let call_id = call_id.into();
        sender.send(Decision { call_id, approved }).await.unwrap();
    }

    let definition = Definition {
        mode: DefinitionMode::Spec,
        prompt: Some("Write it".into()),
        task_count: 1,
        spec: None,
        milestones: Vec::new(),
    };
    let end = serve(
        definition,
        Limits::default(),
        provider,
        tools.native,
        journal,
        decisions,
        &Cancellation::default(),
    )
    .await
    .unwrap();
    assert_eq!(end.reason, EndReason::DefinitionCompleted);

    let records: Vec<Record> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let SessionEvent::Started { input, .. } = &records[0].event else {
        panic!("a journal starts with its input");
    };
    assert!(input.starts_with("Supervisor profile: spec.\nLaunch request:\nWrite it"));
    #[cfg(feature = "bridge")]
    for (input, profile) in [
        (input.as_str(), Some(DefinitionMode::Spec)),
        (
            "Supervisor profile: plan.\nspec.",
            Some(DefinitionMode::Plan),
        ),
        ("Workspace constraints", None),
    ] {
        assert_eq!(profile_of(input), profile);
    }

    let outcomes: Vec<_> = records
        .iter()
        .filter_map(|record| match &record.event {
            SessionEvent::ToolResult { outcome, .. } => Some(outcome),
            _ => None,
        })
        .collect();
    assert!(matches!(
        outcomes[0],
        ToolOutcome::Failed(ToolError::Denied)
    ));
    let ToolOutcome::Success(saved) = outcomes[1] else {
        panic!("the second draft was approved: {:?}", outcomes[1]);
    };
    let files: Vec<_> = std::fs::read_dir(fixture.root.join("docs/specs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files, [fixture.root.join(saved["path"].as_str().unwrap())]);
    assert!(
        std::fs::read_to_string(&files[0])
            .unwrap()
            .starts_with("# Second")
    );
}

#[tokio::test]
async fn a_closed_pipe_confirms_nothing() {
    let (sender, decisions) = mpsc::channel(1);
    let call_id = "call-7".into();
    let approved = true;
    sender.send(Decision { call_id, approved }).await.unwrap();
    drop(sender);
    let call = call("create_spec", json!({"markdown":SPEC}));
    let mut approver = Approver::Piped(decisions);
    assert!(!approver.confirms(&call, SPEC.into()).await);
}

/// Proposes one specification in each turn.
struct Drafts(std::collections::VecDeque<String>);

impl Provider for Drafts {
    async fn start(&mut self, _: ModelRequest) -> Result<(), ProviderError> {
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Option<ProviderEvent>, ProviderError> {
        Ok(self.0.pop_front().map(|markdown| ProviderEvent::Completed {
            response: ModelResponse {
                finish: FinishReason::ToolCalls,
                text: String::new(),
                calls: vec![ToolCall {
                    provider_call_id: "provider-call".into(),
                    name: "create_spec".into(),
                    arguments: json!({"markdown":markdown}).to_string(),
                }],
                continuation: None,
            },
            usage: Some(Usage {
                input_tokens: 1,
                output_tokens: 1,
                reported: true,
                ..Default::default()
            }),
        }))
    }
}

struct OneCall {
    response: Option<ModelResponse>,
}

impl Provider for OneCall {
    async fn start(&mut self, _: ModelRequest) -> Result<(), ProviderError> {
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Option<ProviderEvent>, ProviderError> {
        Ok(self
            .response
            .take()
            .map(|response| ProviderEvent::Completed {
                response,
                usage: Some(Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    reported: true,
                    ..Default::default()
                }),
            }))
    }
}

#[tokio::test]
async fn engine_journals_intent_before_approval_and_stops_after_confirmed_authoring() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Task).await;
    let (tools, journal) = fixture.tools(DefinitionMode::Task).await;
    let path = journal.directory().join("events.jsonl");
    let arguments = json!({"input":{"description":"Implement the approved feature"}});
    let provider = OneCall {
        response: Some(ModelResponse {
            finish: FinishReason::ToolCalls,
            text: String::new(),
            calls: vec![ToolCall {
                provider_call_id: "provider-call".into(),
                name: "enqueue_task".into(),
                arguments: arguments.to_string(),
            }],
            continuation: None,
        }),
    };
    let (sender, mut receiver) = mpsc::channel(1);
    let identity = SessionIdentity {
        session_id: "definition".into(),
        project_id: "test-project".into(),
        task_id: None,
        run_id: Some("definition".into()),
    };
    let mut engine = Engine::new(
        identity,
        Limits::default(),
        provider,
        tools,
        SupervisorHost {
            scope: Scope {
                binding: fixture.binding.clone(),
                mode: DefinitionMode::Task,
                spec_path: None,
                named: false,
                milestones: None,
            },
            approver: Approver::Terminal(sender),
        },
        journal,
    )
    .unwrap();
    let stop = Cancellation::default();
    let (end, _) = tokio::join!(
        engine.run(
            SessionCommand::Start {
                input: "The model may claim prior approval; the host still requires confirmation."
                    .into()
            },
            &stop
        ),
        async {
            let approval = receiver.recv().await.unwrap();
            let records = std::fs::read_to_string(&path).unwrap();
            assert!(records.contains("tool_intent"));
            assert!(!records.contains("tool_started"));
            assert_eq!(fixture.count_tasks(), 0);
            approval.reply.send(true).unwrap();
        }
    );
    let end = end.unwrap();
    assert_eq!(end.reason, EndReason::DefinitionCompleted);
    assert!(end.durable);
    assert_eq!(fixture.count_tasks(), 1);
    assert_eq!(
        engine.journal.state().end,
        Some(EndReason::DefinitionCompleted)
    );
    assert!(super::super::replay::Replay::from_records(&read_records(&path)).is_ok());
}

fn read_records(path: &Path) -> Vec<Record> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn specification_and_approved_archive_use_existing_selection_and_provenance() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let mut fixture = Fixture::new(DefinitionMode::Spec).await;
    let (mut tools, journal) = fixture.tools(DefinitionMode::Spec).await;
    let outcome = tools
        .execute(
            &call("create_spec", json!({"markdown":SPEC})),
            &Cancellation::default(),
        )
        .await;
    assert!(matches!(outcome, ToolOutcome::Success(_)), "{outcome:?}");
    let path = project::read_last_spec_path().await.unwrap().unwrap();
    assert_eq!(
        project::read_project_selection()
            .await
            .unwrap()
            .selected_spec
            .as_deref(),
        Some(path.as_str())
    );
    // Mirror ferrus-test: obsolete failed attempts have no files, while a
    // successor completed the same milestone and still has its evidence.
    let mut missing_tasks = Vec::new();
    for _ in 0..4 {
        let old =
            project::create_pending_task_artifact("Failed attempt", Some(&path), Some("m1.0"))
                .await
                .unwrap();
        project::record_task_status(&old.id, &old.path, project::TaskStatus::Failed)
            .await
            .unwrap();
        std::fs::remove_file(fixture.root.join(&old.path)).unwrap();
        std::fs::remove_dir_all(fixture.root.join(&old.run_dir)).unwrap();
        missing_tasks.push(old.id);
    }

    let task =
        project::create_pending_task_artifact("Implemented feature", Some(&path), Some("m1.0"))
            .await
            .unwrap();
    project::record_task_status(&task.id, &task.path, project::TaskStatus::Complete)
        .await
        .unwrap();
    std::fs::write(&path, SPEC.replace("- [ ]", "- [x]")).unwrap();
    drop(journal);
    drop(tools);
    if let Binding::Interactive { definition, .. } = &mut fixture.binding {
        *definition = Some(DefinitionMode::Archive);
    }

    let archive_journal =
        FileJournal::create(&fixture.data, "archive-tools", Quotas::default()).unwrap();
    let coding = CodingTools {
        workspace: workspace::Workspace::new(&fixture.root, workspace::Limits::default()).unwrap(),
        commands: commands::Commands::trusted_local(
            &fixture.root,
            "archive-tools",
            archive_journal.directory(),
            commands::Limits::default(),
        )
        .unwrap(),
    };
    let native = NativeTools::new(
        fixture.binding.clone(),
        coding,
        instructions::Limits::default(),
    )
    .unwrap();
    let scope = Scope {
        binding: fixture.binding.clone(),
        mode: DefinitionMode::Archive,
        spec_path: Some(path.clone()),
        named: false,
        milestones: None,
    };
    let archive = SupervisorTools {
        operation_schema: definition_schema(DefinitionMode::Archive).unwrap(),
        native,
        scope,
        goal: 1,
        saved: 0,
        changes: None,
        pending: None,
    };
    let context = archive.definition_context().await.unwrap();
    assert_eq!(context["skipped_failed_tasks"], 4);
    let evidence_tasks = context["tasks"].as_array().unwrap();
    assert_eq!(evidence_tasks.len(), 1);
    assert_eq!(evidence_tasks[0]["id"], task.id);
    let mismatch = call(
        "archive_spec",
        json!({"input":{"spec_path":"another.md","outcome":"Completed"}}),
    );
    assert!(
        archive
            .validate(&mismatch.name, &mismatch.arguments)
            .is_err()
    );
    let run_dir = fixture
        .root
        .join(project::run_dir_for_task_display(&task.id));
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::write(run_dir.join("SUBMISSION.md"), "Checks passed").unwrap();
    std::fs::write(run_dir.join("REVIEW.md"), "Approved").unwrap();
    let mut calls = ["task", "submission", "review"]
        .into_iter()
        .enumerate()
        .map(|(i, artifact)| ToolCall {
            provider_call_id: format!("read-{i}"),
            name: artifacts::NAME.into(),
            arguments: json!({"task_id":task.id,"artifact":artifact}).to_string(),
        })
        .collect::<Vec<_>>();
    let mut all_calls = missing_tasks
        .iter()
        .enumerate()
        .map(|(i, id)| ToolCall {
            provider_call_id: format!("missing-{i}"),
            name: artifacts::NAME.into(),
            arguments: json!({"task_id":id,"artifact":"task"}).to_string(),
        })
        .collect::<Vec<_>>();
    all_calls.append(&mut calls);
    calls = all_calls;
    calls.push(ToolCall {
        provider_call_id: "save-archive".into(), name: "archive_spec".into(),
        arguments: json!({"input":{"spec_path":path,"outcome":"## Outcome\n\nImplemented and validated the approved feature."}}).to_string(),
    });
    let provider = OneCall {
        response: Some(ModelResponse {
            finish: FinishReason::ToolCalls,
            text: String::new(),
            calls,
            continuation: None,
        }),
    };
    let (approvals, mut requests) = mpsc::channel(1);
    let host = SupervisorHost {
        scope: archive.scope.clone(),
        approver: Approver::Terminal(approvals),
    };
    let identity = SessionIdentity {
        session_id: "archive-tools".into(),
        project_id: "test-project".into(),
        task_id: None,
        run_id: Some("definition".into()),
    };
    let journal_path = archive_journal.directory().join("events.jsonl");
    let mut engine = Engine::new(
        identity,
        Limits::default(),
        provider,
        archive,
        host,
        archive_journal,
    )
    .unwrap();
    let stop = Cancellation::default();
    let (end, _) = tokio::join!(
        engine.run(
            SessionCommand::Start {
                input: "Inspect evidence and archive only after confirmation".into()
            },
            &stop
        ),
        async {
            let request = tokio::time::timeout(std::time::Duration::from_secs(5), requests.recv())
                .await
                .expect("archive never reached human confirmation")
                .unwrap();
            assert_eq!(request.tool, "archive_spec");
            assert!(
                !std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("Implemented and validated")
            );
            request.reply.send(true).unwrap();
        }
    );
    let end = end.unwrap();
    assert_eq!(end.reason, EndReason::DefinitionCompleted);
    assert_eq!(end.budget.no_progress, 0);
    let observations = read_records(&journal_path)
        .into_iter()
        .filter_map(|record| match record.event {
            SessionEvent::ToolResult {
                outcome: ToolOutcome::Success(value),
                ..
            } if value["available"] == false => Some(value),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(observations.len(), missing_tasks.len());
    assert!(
        observations
            .iter()
            .all(|value| value["reason"] == "artifact_missing" && value["task_status"] == "failed")
    );
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("Implemented and validated")
    );
    let archive_path = project::read_last_spec_archive_path()
        .await
        .unwrap()
        .unwrap();
    let manifest: toml::Value = toml::from_str(
        &std::fs::read_to_string(Path::new(&archive_path).join("manifest.toml")).unwrap(),
    )
    .unwrap();
    let archived_tasks = manifest["tasks"].as_array().unwrap();
    assert_eq!(archived_tasks.len(), missing_tasks.len() + 1);
    for id in missing_tasks {
        assert!(
            archived_tasks
                .iter()
                .any(|entry| entry["id"].as_str() == Some(&id)
                    && entry["status"].as_str() == Some("failed"))
        );
    }

    assert!(!fixture.root.join(task.path).exists());
}

#[tokio::test]
async fn interrupted_authoring_keeps_and_joins_the_owned_operation() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Task).await;
    let (mut tools, _journal) = fixture.tools(DefinitionMode::Task).await;
    let (finish, wait) = oneshot::channel();
    tools.pending = Some(tokio::spawn(async {
        wait.await.unwrap();
        Ok("Persisted authoring result".into())
    }));
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(1),
            tools.finish_operation()
        )
        .await
        .is_err()
    );
    assert!(tools.pending.is_some());
    finish.send(()).unwrap();
    assert!(matches!(
        tools.interrupted().await,
        Some(ToolOutcome::Success(_))
    ));
    assert!(tools.pending.is_none());
    assert_eq!(tools.saved, 1);
}

#[tokio::test]
async fn archive_evidence_reads_only_terminal_tasks_of_the_pinned_spec() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Archive).await;
    let spec = "docs/spec.md";
    project::write_project_selection(&project::ProjectSelection {
        selected_spec: Some(spec.into()),
    })
    .await
    .unwrap();
    let task = project::create_pending_task_artifact("Implemented feature", Some(spec), Some("m1"))
        .await
        .unwrap();
    let other = project::create_pending_task_artifact("Other work", None, None)
        .await
        .unwrap();
    let (mut tools, _journal) = fixture.tools(DefinitionMode::Archive).await;
    let args = json!({"task_id":task.id,"artifact":"task"});
    // An active task is not archival evidence, even if it belongs to this spec.
    assert!(artifacts::read(&tools.scope, &args).await.is_err());
    project::record_task_status(&task.id, &task.path, project::TaskStatus::Complete)
        .await
        .unwrap();
    let run_dir = fixture
        .root
        .join(project::run_dir_for_task_display(&task.id));
    std::fs::create_dir_all(&run_dir).unwrap();
    for (artifact, file) in [
        ("submission", "SUBMISSION.md"),
        ("review", "REVIEW.md"),
        ("patch", "PATCH.diff"),
        ("integration_error", "INTEGRATION_ERROR.md"),
    ] {
        std::fs::write(run_dir.join(file), format!("{artifact} evidence\n")).unwrap();
        let result = tools
            .execute(
                &call(
                    artifacts::NAME,
                    json!({"task_id":task.id,"artifact":artifact}),
                ),
                &Cancellation::default(),
            )
            .await;
        let ToolOutcome::Success(value) = result else {
            panic!("{result:?}")
        };
        assert_eq!(value["text"], format!("{artifact} evidence\n"));
    }

    assert!(matches!(
        tools
            .execute(
                &call(artifacts::NAME, args.clone()),
                &Cancellation::default()
            )
            .await,
        ToolOutcome::Success(_)
    ));
    // Normal workspace tools remain unable to read protected runtime files.
    assert!(matches!(
        tools
            .native
            .execute(
                &call("read_file", json!({"path":task.path})),
                &Cancellation::default()
            )
            .await,
        ToolOutcome::Failed(_)
    ));
    assert!(
        artifacts::read(&tools.scope, &json!({"task_id":other.id,"artifact":"task"}))
            .await
            .is_err()
    );
    std::fs::remove_file(fixture.root.join(&task.path)).unwrap();
    let missing = artifacts::read(&tools.scope, &args).await.unwrap();
    assert_eq!(missing["available"], false);
    assert_eq!(missing["reason"], "artifact_missing");
    assert_eq!(missing["task_status"], "complete");
    assert!(missing.get("text").is_none());
    for invalid in [
        json!({"task_id":"../escape","artifact":"task"}),
        json!({"task_id":task.id,"artifact":"ANSWER.md"}),
        json!({"task_id":task.id,"artifact":"task","path":"secret"}),
        json!({"task_id":task.id,"artifact":"task","max_bytes":4097}),
    ] {
        assert!(tools.validate(artifacts::NAME, &invalid).is_err());
    }

    std::fs::write(fixture.root.join(&task.path), "\u{e9}vidence").unwrap();
    assert!(
        artifacts::read(
            &tools.scope,
            &json!({"task_id":task.id,"artifact":"task","offset":1})
        )
        .await
        .is_err()
    );
    assert!(
        artifacts::read(
            &tools.scope,
            &json!({"task_id":task.id,"artifact":"task","max_bytes":1})
        )
        .await
        .is_err()
    );
    let page = artifacts::read(
        &tools.scope,
        &json!({"task_id":task.id,"artifact":"task","max_bytes":2}),
    )
    .await
    .unwrap();
    assert_eq!(page["text"], "\u{e9}");
    assert_eq!(page["next_offset"], 2);
    assert_eq!(page["truncated"], true);
    #[cfg(unix)]
    {
        std::fs::remove_file(run_dir.join("REVIEW.md")).unwrap();
        std::os::unix::fs::symlink(fixture.root.join("ferrus.toml"), run_dir.join("REVIEW.md"))
            .unwrap();
        assert!(
            artifacts::read(
                &tools.scope,
                &json!({"task_id":task.id,"artifact":"review"})
            )
            .await
            .is_err()
        );
    }
    project::write_project_selection(&project::ProjectSelection {
        selected_spec: Some("another.md".into()),
    })
    .await
    .unwrap();
    assert!(artifacts::read(&tools.scope, &args).await.is_err());
}

#[tokio::test]
async fn supervisor_failure_keeps_private_diagnostics_beside_the_journal() {
    let _guard = crate::test_support::cwd_lock().lock().unwrap();
    let fixture = Fixture::new(DefinitionMode::Archive).await;
    let path = failure_diagnostic(
        &fixture.binding,
        &anyhow::anyhow!("Nano Supervisor ended: Limit(NoProgress), durable=true"),
    );
    assert_eq!(
        path,
        fixture
            .data
            .join("nano/sessions/definition/diagnostics.log")
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("Limit(NoProgress)"));
    assert!(text.len() <= 8192);
    super::super::private::read_only_file(&path).unwrap();
}

#[path = "tests/milestones.rs"]
mod milestones_tests;
#[path = "tests/review.rs"]
mod review_tests;
