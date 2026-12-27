//! The review of a whole specification, from the first task to the archive.

use super::*;

const SPEC: &str = "docs/specs/done.md";
const REPORT: &str = "# One thing to correct\n\nmade.txt:1 has half of the text.";
const FIX: &str = "# Correct it\n\nWrite all of made.txt.";

/// As models write them: a wrong number, a remark for the user, and a file that did not change.
fn remarks() -> Value {
    json!([
        {"path":"made.txt", "line":7, "code":"half", "text":"Half of the text is missing"},
        {"path":"made.txt", "line":1, "code":"half", "text":"Say why", "note":true},
        {"path":"docs/other.md", "line":2, "code":"half", "text":"Still says half"},
    ])
}

/// Plays the reviewer: it reads the changes, and finds one thing wrong until that is corrected.
pub(super) fn review(body: &Value) -> Option<Value> {
    let tools = body["tools"].as_array()?;
    let has = |name: &str| tools.iter().any(|tool| tool["function"]["name"] == name);
    if !has("finish_review") {
        return None;
    }

    assert!(!has("exec") && has("read_archive_artifact"));
    let messages = body["messages"].as_array()?;
    let start = messages[..2]
        .iter()
        .map(Value::to_string)
        .collect::<String>();
    assert!(start.contains("Spec path: docs/specs/done.md") && start.contains("t-001"));
    assert!(start.contains("Checks that passed for each task: echo ok"));
    let last = messages.last()?;
    let (name, arguments) = if last["role"] != "tool" {
        ("read_spec_changes", json!({}))
    } else {
        let changes = last["content"].to_string();
        assert!(!changes.contains("notes.md"), "{changes}");
        if changes.contains("+half") {
            assert!(!start.contains("The review before this one"));
            // It is asked for early, and must not call the rest missing.
            let (_, open) = start.split_once("WORK IN PROGRESS. The diff").unwrap();
            assert!(open.contains("- Milestone m2.0: Part") && !open.contains("m1.0"));
            let review = json!({"report":REPORT, "comments":remarks(), "fix_task":FIX});
            ("finish_review", review)
        } else {
            // Still against the project before the first task, not before the correction.
            assert!(
                changes.contains("+whole") && !changes.contains("-half"),
                "{changes}"
            );
            assert!(start.contains("Task t-002 (complete) was to correct"));
            assert!(!start.contains("WORK IN PROGRESS. The diff"));
            assert!(start.contains("made.txt:1 has half of the text."));
            assert!(start.contains("- made.txt, line 1: Half of the text is missing"));
            assert!(start.contains("line 1 (a note, not to be corrected): Say why"));
            (
                "finish_review",
                json!({"report":"# Delivered", "fix_task":""}),
            )
        }
    };
    let id = format!("call-{}", messages.len());
    Some(
        json!({"tool_calls":[{"index":0, "id":id, "type":"function", "function":{"name":name, "arguments":arguments.to_string()}}]}),
    )
}

fn spec(bridge: &mut Bridge) -> SpecDetails {
    match bridge.call(Action::ReadSpec { path: SPEC.into() }) {
        Ok(Answer::Spec { spec }) => spec,
        other => panic!("{other:?}"),
    }
}

fn read(bridge: &mut Bridge, id: &str) -> ReviewDetails {
    match bridge.call(Action::ReadReview { id: id.into() }) {
        Ok(Answer::Review { review }) => review,
        other => panic!("{other:?}"),
    }
}

/// The comments are at their lines, and say which of them the task corrects.
fn commented(bridge: &mut Bridge, id: &str) {
    let details = read(bridge, id);
    assert_eq!((&*details.spec_path, &*details.spec_title), (SPEC, "Done"));
    let patch = details.patch.unwrap();
    assert!(patch.contains("\n+half\n") && !patch.contains("notes.md"));
    let report = &details.review.report;
    assert!(report.starts_with(REPORT), "{report}");
    let outside = "\n\n## Outside of the changes\n\n**`docs/other.md:2`**\n\nStill says half";
    assert!(report.ends_with(outside), "{report}");
    let task = Sent::Task {
        id: "t-002".into(),
        number: Some(1),
    };
    let comments = details.comments.iter().map(|comment| {
        assert_eq!(
            (&*comment.path, comment.by),
            ("made.txt", Author::Supervisor)
        );
        assert_eq!((comment.start, comment.end), (comment.end, comment.start));
        (comment.start.number, &*comment.text, comment.sent.as_ref())
    });
    assert_eq!(
        comments.collect::<Vec<_>>(),
        [
            (1, "Half of the text is missing", Some(&task)),
            (1, "Say why", None)
        ]
    );
}

fn git(project: &Project, arguments: &[&str]) -> String {
    let mut command = Command::new("git");
    let output = command.args(arguments).current_dir(&project.root).output();
    let output = output.unwrap();
    assert!(output.status.success(), "{arguments:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn converse(kind: ConversationKind) -> Action {
    Action::StartConversation {
        kind,
        spec: Some(SPEC.into()),
        milestones: Vec::new(),
    }
}

/// Talk until there is a draft, and save it.
fn approve(bridge: &mut Bridge, kind: ConversationKind) -> (Entry, DraftOutcome) {
    let run_id = match bridge.call(converse(kind)) {
        Ok(Answer::Conversation { run_id }) => run_id,
        other => panic!("{other:?}"),
    };
    let begin = Action::SendMessage {
        run_id: run_id.clone(),
        input_id: "1".into(),
        text: "Go on".into(),
    };
    bridge.call(begin).unwrap();
    let mut entries = Vec::new();
    until(bridge, &mut entries, |activity| {
        *activity == Activity::Deciding
    });
    let draft = entries.last().cloned().unwrap();
    let Entry::Draft { id, .. } = &draft else {
        panic!("no draft: {entries:?}");
    };
    bridge.until(|state| {
        let mut chats = state.conversations.iter();
        chats.any(|chat| chat.run_id == run_id && chat.kind == kind)
    });

    let save = Action::SaveDraft {
        run_id,
        draft_id: id.clone(),
    };
    bridge.call(save).unwrap();
    until(bridge, &mut entries, |activity| is_finished(activity));
    match entries.pop() {
        Some(Entry::DraftResult { outcome, .. }) => (draft, outcome),
        other => panic!("no result: {other:?}"),
    }
}

/// What the specification used is what its tasks and its conversations used.
fn spent(bridge: &mut Bridge) {
    let mut read = |of: UsageOf| match bridge.call(Action::ReadUsage { of }) {
        Ok(Answer::Usage { usage }) => usage,
        other => panic!("{other:?}"),
    };
    let whole = read(UsageOf::Spec { path: SPEC.into() });
    let by: Vec<_> = whole.parts.iter().map(|part| part.by.clone()).collect();
    let task = |id: &str| UsedBy::Task { id: id.into() };
    let conversations = |kind| UsedBy::Conversations { kind };
    assert_eq!(
        by,
        [
            task("t-001"),
            conversations(ConversationKind::Review),
            task("t-002"),
            conversations(ConversationKind::Archive),
        ]
    );
    // Two requests for each task, two for each review, and one for the archive.
    let requests: Vec<_> = whole.parts.iter().map(|part| part.usage.requests).collect();
    assert_eq!(requests, [2, 4, 2, 1]);
    assert_eq!((whole.total.requests, whole.uncounted_runs), (9, 0));
    let input = |report: &UsageReport| report.total.input_tokens;
    assert_eq!(input(&whole), 9 * 1_000);
    assert_eq!(whole.total.cached_tokens, Some(9 * 600));
    assert!(!whole.total.estimated && whole.total.context_window.is_none());
    let shares: u64 = whole.total.shares.iter().map(|share| share.tokens).sum();
    assert!((8_800..=9_000).contains(&shares), "{shares}");
    let exec = UsageSource::Results {
        tool: "exec".into(),
    };
    assert!(whole.total.shares.iter().any(|share| share.source == exec));

    let id = "t-001".to_owned();
    let task = read(UsageOf::Task { id });
    assert_eq!(input(&task), 2_000);
    assert!(matches!(
        &task.parts[..],
        [UsedPart {
            by: UsedBy::Run { .. },
            ..
        }]
    ));
}

fn completes(bridge: &mut Bridge, task_id: &str) {
    bridge.until(|state| {
        let task = state.tasks.iter().find(|task| task.id == task_id);
        task.is_some_and(|task| {
            assert_ne!(task.status, "failed", "{task:#?}");
            task.status == "complete"
        }) && state.runs.iter().all(|run| run.status != "running")
    });
}

#[test]
fn a_specification_is_reviewed_as_a_whole_corrected_and_archived() {
    let project = Project::new();
    fs::create_dir_all(project.root.join("docs/specs")).unwrap();
    let text = "# Done\n\n## Milestones\n\n- [ ] #1.0 Greet\n  - ID: m1.0\n- [ ] #2.0 Part\n  - ID: m2.0\n";
    fs::write(project.root.join(SPEC), text).unwrap();
    fs::write(project.root.join("notes.md"), "mine\n").unwrap();
    let mut bridge = Bridge::open(&project);
    let provider = provider(serve_model());
    let key = KeyChange::Keep;
    bridge.call(Action::SaveProvider { provider, key }).unwrap();
    bridge.call(Action::InitGit).unwrap();
    let description = "# Make a file".into();
    bridge.call(Action::EnqueueTask { description }).unwrap();
    let database = rusqlite::Connection::open(project.root.join(".ferrus/data/ferrus.db")).unwrap();
    let link = "UPDATE tasks SET spec_path = ?1, milestone_id = 'm1.0'";
    assert_eq!(database.execute(link, [SPEC]).unwrap(), 1);
    let blocker = spec(&mut bridge).review_blocker.unwrap();
    assert!(blocker.contains("none of its tasks"), "{blocker}");
    assert!(bridge.call(converse(ConversationKind::Review)).is_err());

    bridge.call(Action::SetQueue { running: true }).unwrap();
    completes(&mut bridge, "t-001");
    // One milestone is open, which only stops the archive.
    let ready = spec(&mut bridge);
    assert_eq!(ready.review_blocker, None);
    assert_eq!(ready.reviews, []);
    assert!(ready.archive_blocker.unwrap().contains("Part (m2.0)"));
    // What the user does meanwhile is not a part of the specification.
    fs::write(project.root.join("notes.md"), "mine, longer\n").unwrap();

    let (draft, outcome) = approve(&mut bridge, ConversationKind::Review);
    let Entry::Draft { text, fix_task, .. } = draft else {
        panic!("no draft");
    };
    assert!(text.starts_with(REPORT) && text.contains("\n\n## Comments\n\n**`made.txt:7`**\n"));
    assert_eq!(fix_task.as_deref(), Some(FIX));
    let DraftOutcome::Reviewed {
        path,
        task_id,
        review_id: Some(first),
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!((&*path, task_id.as_deref()), (SPEC, Some("t-002")));
    commented(&mut bridge, &first);
    let task = fs::read_to_string(project.root.join(".ferrus/tasks/t-002.md")).unwrap();
    let end = "\n### 1. `made.txt`, line 1\n\n```diff\n+half\n```\n\n> Half of the text is missing\n\n### In files that the specification did not change\n\n**`docs/other.md:2`**\n\nStill says half\n";
    assert!(task.contains(FIX) && task.ends_with(end), "{task}");

    // The queue is on, so the correction runs by itself.
    completes(&mut bridge, "t-002");
    let made = fs::read_to_string(project.root.join("made.txt")).unwrap();
    assert_eq!(made.trim(), "whole");
    let text = fs::read_to_string(project.root.join(SPEC)).unwrap();
    assert!(text.contains("- [x] #1.0"));
    let text = text.replace("- [ ] #2.0", "- [x] #2.0");
    fs::write(project.root.join(SPEC), text).unwrap();
    let corrected = spec(&mut bridge);
    assert_eq!(corrected.review_blocker, None);
    let review = corrected.review().unwrap();
    assert_eq!(
        (&review.id, review.task_id.as_deref()),
        (&first, Some("t-002"))
    );
    assert_eq!((review.comments, review.has_changes), (2, true));
    // The review stays as it was, and shows what became of its lines.
    let of = Subject::Review { id: first.clone() };
    let now = bridge.call(Action::ReadCurrentChanges { of });
    assert!(
        matches!(&now, Ok(Answer::Changes { patch, .. }) if patch.contains("\n+whole\n")),
        "{now:?}"
    );
    commented(&mut bridge, &first);

    let (draft, outcome) = approve(&mut bridge, ConversationKind::Review);
    assert!(matches!(draft, Entry::Draft { fix_task: None, .. }));
    assert!(matches!(
        outcome,
        DraftOutcome::Reviewed { task_id: None, .. }
    ));
    let reviews = spec(&mut bridge).reviews;
    assert_eq!((reviews.len(), &*reviews[0].report), (2, "# Delivered"));
    assert_eq!((reviews[0].comments, &reviews[1].id), (0, &first));
    assert_eq!(bridge.state.tasks.len(), 2);

    let list = ["for-each-ref", "--format=%(refname)", "refs/ferrus/specs"];
    let kept = git(&project, &list);
    assert_eq!(kept.lines().count(), 1);
    // Without the tree that was kept, the one the first task started from does as well.
    let tree = git(&project, &["rev-parse", &kept]);
    git(&project, &["update-ref", "-d", &kept]);
    assert_eq!(spec(&mut bridge).review_blocker, None);
    git(&project, &["update-ref", &kept, &tree]);

    let (_, outcome) = approve(&mut bridge, ConversationKind::Archive);
    assert_eq!(outcome, DraftOutcome::Saved { path: SPEC.into() });
    assert_eq!(git(&project, &list), "");
    spent(&mut bridge);
    let archived = spec(&mut bridge);
    assert!(archived.archived_at.is_some() && archived.review_blocker.is_none());
    assert_eq!(archived.review().unwrap().report, "# Delivered");
    assert!(bridge.call(converse(ConversationKind::Review)).is_err());

    // Work that is added later was never reviewed, and has no review to show.
    let more = "# Done\n\n## Milestones\n\n- [x] #1.0 Greet\n  - ID: m1.0\n- [ ] #3.0 More\n  - ID: m3.0\n";
    fs::write(project.root.join(SPEC), more).unwrap();
    let later = spec(&mut bridge);
    assert!(later.review().is_none() && later.reviews.iter().all(|review| review.earlier));

    // The old ones can still be read without their conversations, and what they left sent on.
    let run_id = first.clone();
    let delete = Action::DeleteConversation {
        run_id: run_id.clone(),
    };
    assert_eq!(bridge.call(delete), Ok(Answer::Done));
    commented(&mut bridge, &first);
    // A note is sent only when the user asks for that.
    let on = Subject::Review { id: first };
    let send = Action::SendComments { on: on.clone() };
    let refusal = bridge.call(send).unwrap_err();
    assert!(refusal.contains("no comments"), "{refusal}");
    let read = bridge.call(Action::ReadComments { on: on.clone() });
    let Ok(Answer::Comments { mut comments }) = read else {
        panic!("{read:?}");
    };
    comments[1].note = false;
    let ids = [0, 1].map(|at: usize| comments[at].id.clone());
    let save = Action::SaveComments {
        on: on.clone(),
        comments,
    };
    assert_eq!(bridge.call(save), Ok(Answer::Done));
    let sent = bridge.call(Action::SendComments { on });
    let Ok(Answer::Comments { comments }) = sent else {
        panic!("{sent:?}");
    };
    let third = Sent::Task {
        id: "t-003".into(),
        number: Some(1),
    };
    assert_eq!(comments[1].sent.as_ref(), Some(&third));
    let task = fs::read_to_string(project.root.join(".ferrus/tasks/t-003.md")).unwrap();
    assert!(task.starts_with("# Address the comments on the review of done.md\n"));
    assert!(
        task.contains("> Say why") && !task.contains("is missing"),
        "{task}"
    );
    completes(&mut bridge, "t-003");
    // Each comment has the answer of its own task.
    let on = Subject::Review { id: run_id };
    let replies = comments_tests::replies(&mut bridge, on);
    let replies = replies
        .iter()
        .map(|reply| (&*reply.comment, reply.text.as_deref()));
    let text = Some("Says it whole.");
    assert_eq!(
        replies.collect::<Vec<_>>(),
        [(&*ids[0], text), (&*ids[1], text)]
    );
    let on = Subject::Review { id: "../x".into() };
    let refusal = bridge.call(Action::ReadComments { on }).unwrap_err();
    assert!(refusal.contains("does not exist"), "{refusal}");
    assert!(bridge.close());
}

#[test]
fn work_from_before_reviews_is_not_reviewed_in_part() {
    let project = Project::new();
    fs::create_dir_all(project.root.join("docs/specs")).unwrap();
    let text = "# Done\n\n## Milestones\n\n- [x] #1.0 Greet\n  - ID: m1.0\n";
    fs::write(project.root.join(SPEC), text).unwrap();
    let mut bridge = Bridge::open(&project);
    bridge.call(Action::InitGit).unwrap();
    for title in ["# One", "# Two"] {
        let description = title.into();
        bridge.call(Action::EnqueueTask { description }).unwrap();
    }
    let database = rusqlite::Connection::open(project.root.join(".ferrus/data/ferrus.db")).unwrap();
    let link = "UPDATE tasks SET status = 'complete', spec_path = ?1, milestone_id = 'm1.0'";
    assert_eq!(database.execute(link, [SPEC]).unwrap(), 2);
    let blocker = spec(&mut bridge).review_blocker.unwrap();
    assert!(blocker.contains("none of its tasks"), "{blocker}");

    fs::write(project.root.join(".ferrus/runs/t-001/PATCH.diff"), "diff").unwrap();
    let blocker = spec(&mut bridge).review_blocker.unwrap();
    assert!(blocker.contains("before the first task"), "{blocker}");
    let refusal = bridge.call(converse(ConversationKind::Review)).unwrap_err();
    assert!(refusal.contains(&blocker), "{refusal}");
    assert!(bridge.close());
}
