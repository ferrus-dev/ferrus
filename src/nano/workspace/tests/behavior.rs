//! Tests for behavior.

use super::*;

#[tokio::test]
async fn malformed_patch_feedback_repairs_real_call_shapes_without_effects() {
    let (dir, mut workspace) = setup();
    disk::write(dir.path().join("source.txt"), "old\n").unwrap();
    disk::write(dir.path().join("temporary.txt"), "temporary\n").unwrap();
    for (arguments, expected) in [
        (
            json!({"edits":"[{\"operation\":\"update\",\"secret\":\"do-not-echo\"}]"}),
            "JSON array",
        ),
        (
            json!({"edits":[{"operation":"delete","path":"temporary.txt"}]}),
            "source.digest",
        ),
        (
            json!({"edits":[{"operation":"update","path":"source.txt","expected_digest":digest(b"old\n"),"hunks":[{"start_line":1,"old_text":"old\n","new_text":"new\n","secret":"do-not-echo"}]}]}),
            "No other fields",
        ),
        (
            json!({"operation":"update","path":"source.txt","expected_digest":digest(b"old\n"),"old_text":"do-not-echo","new_text":"new\n","hunks":[{"old_text":"old\n","new_text":"new\n"}]}),
            "either old_text and new_text, or hunks",
        ),
    ] {
        let call = ValidatedCall {
            call_id: "invalid".into(),
            provider_call_id: "invalid".into(),
            name: "apply_patch".into(),
            arguments,
        };
        let error = workspace.validate(&call.name, &call.arguments).unwrap_err();
        let encoded = serde_json::to_string(&error).unwrap();
        assert!(encoded.contains(expected), "{encoded}");
        assert!(!encoded.contains("do-not-echo"));
        assert!(encoded.len() < 512);
        assert_eq!(
            workspace.execute(&call, &Cancellation::default()).await,
            ToolOutcome::Failed(error)
        );
        assert_eq!(
            disk::read_to_string(dir.path().join("source.txt")).unwrap(),
            "old\n"
        );
        assert!(dir.path().join("temporary.txt").exists());
    }

    let arguments = json!({"edits":[
        {"operation":"delete","path":"temporary.txt","expected_digest":read(&workspace,"temporary.txt").source.digest},
        {"operation":"update","path":"source.txt","expected_digest":read(&workspace,"source.txt").source.digest,"hunks":[{"start_line":1,"old_text":"old\n","new_text":"new\n"}]}
    ]});
    workspace.validate("apply_patch", &arguments).unwrap();
    let call = ValidatedCall {
        call_id: "repaired".into(),
        provider_call_id: "repaired".into(),
        name: "apply_patch".into(),
        arguments,
    };
    assert!(matches!(
        workspace.execute(&call, &Cancellation::default()).await,
        ToolOutcome::Success(_)
    ));
    assert_eq!(
        disk::read_to_string(dir.path().join("source.txt")).unwrap(),
        "new\n"
    );
    assert!(!dir.path().join("temporary.txt").exists());
}

#[tokio::test]
async fn a_refused_patch_leads_to_the_one_that_applies() {
    let (dir, mut workspace) = setup();
    disk::write(dir.path().join("a.rs"), "struct A {\n    a: bool,\n}\n").unwrap();
    let digest = read(&workspace, "a.rs").source.digest;
    let call = |arguments: Value| ValidatedCall {
        call_id: "c".into(),
        provider_call_id: "c".into(),
        name: "apply_patch".into(),
        arguments,
    };
    let refused = |outcome: ToolOutcome| match outcome {
        ToolOutcome::Failed(ToolError::Workspace(value)) => value["failure"].clone(),
        other => panic!("{other:?}"),
    };
    let update = |digest: &str, old: &str, line: usize| {
        call(
            json!({"edits":[{"operation":"update","path":"a.rs","expected_digest":digest,
            "hunks":[{"start_line":line,"old_text":old,"new_text":"    a: u8,\n"}]}]}),
        )
    };

    // A digest that was made up: the call says what it should be.
    let stop = Cancellation::default();
    let failure = refused(
        workspace
            .execute(&update("5f50", "    a: bool,\n", 2), &stop)
            .await,
    );
    assert!(failure["message"].as_str().unwrap().contains("no digest"));
    assert_eq!(failure["current_digest"], digest);

    let failure = refused(
        workspace
            .execute(&update(&digest, "  a: bool,\n", 2), &stop)
            .await,
    );
    assert_eq!(
        failure["mismatches"],
        json!([{"line":2,"found":"    a: bool,\n"}])
    );
    let found = failure["mismatches"][0]["found"]
        .as_str()
        .unwrap()
        .to_owned();
    let failure = refused(workspace.execute(&update(&digest, &found, 1), &stop).await);
    assert_eq!(failure["mismatches"][0]["old_text_at"], json!([2]));

    let done = workspace.execute(&update(&digest, &found, 2), &stop).await;
    assert!(matches!(done, ToolOutcome::Success(_)), "{done:?}");
    assert_eq!(
        disk::read_to_string(dir.path().join("a.rs")).unwrap(),
        "struct A {\n    a: u8,\n}\n"
    );
}

#[tokio::test]
async fn one_call_changes_several_places_of_a_file_or_none() {
    let before = "one\ntwo\nthree\n";
    let hunks = json!([{"old_text":"one","new_text":"1"}, {"old_text":"three","new_text":"3"}]);
    let digest = digest(before.as_bytes());
    let update = |fields: Value| {
        let mut call = json!({"operation":"update", "path":"a", "expected_digest":digest});
        call.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        call
    };
    let single = |old: &str, new: &str| update(json!({"old_text":old, "new_text":new}));
    // Models write it in each of these ways.
    for arguments in [
        update(json!({"hunks":hunks})),
        json!({"edits":[update(json!({"hunks":hunks}))]}),
        json!({"edits":[single("three", "3"), single("one", "1")]}),
    ] {
        let (dir, mut workspace) = setup();
        disk::write(dir.path().join("a"), before).unwrap();
        workspace.validate("apply_patch", &arguments).unwrap();
        let call = |arguments: &Value| ValidatedCall {
            call_id: "c".into(),
            provider_call_id: "c".into(),
            name: "apply_patch".into(),
            arguments: arguments.clone(),
        };
        let plan = workspace.effect_plan(&call(&arguments)).unwrap();
        let EffectPlan::Patch { files } = plan;
        assert_eq!(files.len(), 1);
        let stop = Cancellation::default();
        let ToolOutcome::Success(done) = workspace.execute(&call(&arguments), &stop).await else {
            panic!("{arguments}");
        };
        assert_eq!(disk::read(dir.path().join("a")).unwrap(), b"1\ntwo\n3\n");
        assert_eq!(done["changes"].as_array().unwrap().len(), 1);
        assert_eq!(
            done["changes"][0]["after_digest"],
            json!(files[0].after_digest)
        );

        disk::write(dir.path().join("a"), before).unwrap();
        let mut wrong = call(&update(json!({"hunks":hunks})));
        wrong.arguments["hunks"][1]["old_text"] = json!("threes");
        let refused = workspace.execute(&wrong, &stop).await;
        assert!(matches!(refused, ToolOutcome::Failed(_)), "{refused:?}");
        assert_eq!(disk::read_to_string(dir.path().join("a")).unwrap(), before);
    }

    // Updates of different versions of a file are not one update.
    let (dir, mut workspace) = setup();
    disk::write(dir.path().join("a"), before).unwrap();
    let mut other = single("three", "3");
    other["expected_digest"] = json!("a".repeat(64));
    let call = ValidatedCall {
        call_id: "c".into(),
        provider_call_id: "c".into(),
        name: "apply_patch".into(),
        arguments: json!({"edits":[single("one", "1"), other]}),
    };
    let refused = workspace.execute(&call, &Cancellation::default()).await;
    assert!(matches!(refused, ToolOutcome::Failed(_)), "{refused:?}");
    assert_eq!(disk::read_to_string(dir.path().join("a")).unwrap(), before);
}

#[cfg(unix)]
#[tokio::test]
async fn unix_patch_target_keys_use_the_opened_parent_identity() {
    let (dir, mut workspace) = setup();
    let first = "caf\u{e9}";
    let second = "cafe\u{301}";
    disk::create_dir(dir.path().join(first)).unwrap();
    let aliases = dir.path().join(second).exists();
    if !aliases {
        disk::create_dir(dir.path().join(second)).unwrap();
    }

    let result = apply(
        &mut workspace,
        [first, second]
            .into_iter()
            .map(|parent| Edit::Create {
                path: format!("{parent}/new"),
                content: parent.into(),
            })
            .collect(),
    )
    .await;
    if aliases {
        assert!(!result.complete && result.changes.is_empty(), "{result:?}");
        assert_eq!(result.failure.unwrap().code, Code::InvalidPatch);
        assert!(!dir.path().join(first).join("new").exists());
    } else {
        assert!(result.complete, "{result:?}");
        assert_eq!(
            disk::read_to_string(dir.path().join(first).join("new")).unwrap(),
            first
        );
        assert_eq!(
            disk::read_to_string(dir.path().join(second).join("new")).unwrap(),
            second
        );
    }
}

#[tokio::test]
async fn ordered_hunks_insert_and_delete_against_original_line_numbers() {
    let (dir, mut workspace) = setup();
    let before = "one\r\ntwo\nthree\r\nlast";
    disk::write(dir.path().join("source"), before).unwrap();
    let result = apply(
        &mut workspace,
        vec![Edit::Update {
            path: "source".into(),
            expected_digest: digest(before.as_bytes()),
            hunks: vec![
                Hunk {
                    start_line: Some(2),
                    old_text: String::new(),
                    new_text: "insert\n".into(),
                },
                Hunk {
                    start_line: Some(3),
                    old_text: "three\r\n".into(),
                    new_text: String::new(),
                },
                Hunk {
                    start_line: Some(4),
                    old_text: "last".into(),
                    new_text: "end".into(),
                },
            ],
        }],
    )
    .await;
    assert!(result.complete, "{result:?}");
    assert_eq!(
        disk::read(dir.path().join("source")).unwrap(),
        b"one\r\ninsert\ntwo\nend"
    );
    assert_eq!(
        path(".g\u{131}t/config").unwrap_err().code,
        Code::ProtectedPath
    );
    assert_eq!(
        path("ferru\u{17f}.db").unwrap_err().code,
        Code::ProtectedPath
    );
    assert!(
        workspace
            .validate("read_file", &json!({"path":"source","start_line":0}))
            .is_err()
    );
}
