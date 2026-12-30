//! Tests for old results in a whole session.

use super::*;

const FILES: usize = 12;

/// Read `FILES` files of so many bytes, one in each answer, and finish.
async fn read_files(
    bytes: usize,
    limits: Limits,
    enabled: bool,
) -> (Vec<ModelRequest>, Vec<Record>, EndReason) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut turns = Vec::new();
    for index in 0..FILES {
        let path = format!("source-{index}.txt");
        std::fs::write(
            root.join(&path),
            format!("{}\n", "x".repeat(63)).repeat(bytes / 64),
        )
        .unwrap();
        turns.push(response(
            "",
            vec![ToolCall {
                provider_call_id: format!("read-{index}"),
                name: "read_file".into(),
                arguments: json!({"path":path}).to_string(),
            }],
        ));
    }
    turns.push(response("done", vec![]));
    let workspace =
        super::super::workspace::Workspace::new(&root, super::super::workspace::Limits::default());
    let mut engine = Engine::new(
        identity(),
        limits,
        scripted(turns),
        EvidenceTools {
            workspace: workspace.unwrap(),
            enabled,
            preparation_delay: Duration::ZERO,
        },
        FakeHost::default(),
        FileJournal::create(&root, "session-1", Quotas::default()).unwrap(),
    )
    .unwrap();
    let end = run(&mut engine, &Cancellation::default()).await;
    (engine.provider.requests, engine.host.records, end.reason)
}

/// Which results of a request are folded, by the file that was read.
fn folded(request: &ModelRequest) -> Vec<bool> {
    let results = request.messages.iter().filter_map(|message| match message {
        Message::Tool {
            outcome: ToolOutcome::Success(value),
            ..
        } => Some(value["kind"] == "old_result"),
        _ => None,
    });
    results.collect()
}

fn summaries(records: &[Record]) -> usize {
    let is_summary =
        |record: &&Record| matches!(record.event, SessionEvent::CompactionStarted { .. });
    records.iter().filter(is_summary).count()
}

#[tokio::test]
async fn old_results_leave_the_requests_and_the_journal_can_say_which() {
    // With the working set of the host, and without it.
    for enabled in [true, false] {
        let (requests, records, end) = read_files(8 * 1024, limits(), enabled).await;
        assert_eq!(end, EndReason::ModelFinished);
        assert_eq!(requests.len(), FILES + 1);

        let mut changes = 0;
        for pair in requests.windows(2) {
            let (before, after) = (&pair[0].messages, &pair[1].messages);
            changes += usize::from(after[..before.len()] != before[..]);
            let results = folded(&pair[1]);
            assert!(!results.iter().rev().take(5).any(|is_folded| *is_folded));
            assert!(results.is_sorted_by(|one, next| one >= next));
        }
        // The server reads the history anew once, and not with every result.
        assert_eq!(changes, 1);
        let last = folded(requests.last().unwrap());
        assert_eq!(last.iter().filter(|is_folded| **is_folded).count(), 4);

        let mut replay = Replay::default();
        let mut sent = requests.iter();
        for record in &records {
            replay.apply(record).unwrap();
            if let SessionEvent::ContextComposed { composition } = &record.event {
                let request = sent.next().unwrap();
                let results = folded(request).into_iter().filter(|is_folded| *is_folded);
                assert_eq!(composition.evicted_outputs, results.count());
                let prepared = replay.projection.clone().unwrap_or_default();
                assert_eq!(prepared.apply(&replay.messages).unwrap(), request.messages);
            }
        }
        // What was read is still in the journal.
        assert!(replay.messages.iter().all(|message| {
            !matches!(message, Message::Tool { outcome: ToolOutcome::Success(value), .. }
                if value["kind"] == "old_result")
        }));

        // An old result does not come back.
        let is_folded = |record: &Record| {
            matches!(&record.event, SessionEvent::ContextPrepared { preparation }
                if preparation.folded > 0)
        };
        let mut forged = records.clone();
        let last = forged.iter().rposition(is_folded).unwrap();
        if let SessionEvent::ContextPrepared { preparation } = &mut forged[last].event {
            preparation.folded -= 1;
        }
        assert!(Replay::from_records(&forged[..=last]).is_err());
    }
}

#[tokio::test]
async fn a_full_context_folds_old_results_before_it_costs_a_summary() {
    let bounds = Limits {
        context_bytes: 40 * 1024,
        response_bytes: 1024,
        ..limits()
    };
    let (requests, records, end) = read_files(3 * 1024, bounds, true).await;
    assert_eq!(end, EndReason::ModelFinished);
    assert_eq!(summaries(&records), 0);
    let last = folded(requests.last().unwrap());
    assert!(last[0] && !last[FILES - 5..].contains(&true), "{last:?}");
}
