//! Language servers. This test program plays one, in the place of `rust-analyzer`.

use super::*;
use ferrus::bridge::{
    AddedServer, CodePlace, Completion, Diagnostic, FoundServer, Hover, ServerChoice, ServerState,
    Severity, Spot, TextChange,
};
use std::{os::unix::fs::PermissionsExt, path::Path};

const LOG: &str = "server.log";
/// A text file that is not in the project.
const OUTSIDE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");

/// A `PATH` on which this program comes first as `rust-analyzer`.
fn with_server(project: &Project) -> std::ffi::OsString {
    let directory = project.root.join(".ferrus/bin");
    write_server(&directory, "rust-analyzer");
    let path = std::env::var_os("PATH").unwrap();
    let path = std::iter::once(directory).chain(std::env::split_paths(&path));
    std::env::join_paths(path).unwrap()
}

/// Returns the program.
fn write_server(directory: &Path, name: &str) -> PathBuf {
    fs::create_dir_all(directory).unwrap();
    let program = directory.join(name);
    let this = std::env::current_exe().unwrap();
    // The test harness writes to the standard output, so the messages have another way out.
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo \"rust-analyzer 9.9 $RUSTUP_TOOLCHAIN\" $(ls Cargo.toml) && exit\nexec 3>&1 >/dev/null\nexec '{}' code_tests::plays_a_language_server --exact --ignored --nocapture\n",
        this.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    program
}

/// The lines with BAD are wrong, and CRASH ends it. Like the real one it says nothing twice, uses
/// the same numbers for its requests as the other side, and counts in UTF-16.
#[test]
#[ignore = "it is started by the other tests"]
fn plays_a_language_server() {
    let mut input = BufReader::new(std::io::stdin());
    let mut output = fs::OpenOptions::new()
        .write(true)
        .open("/dev/fd/3")
        .unwrap();
    let mut send = |message: Value| {
        let body = message.to_string();
        write!(output, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    };
    let log = |line: &str| {
        let file = fs::OpenOptions::new().create(true).append(true).open(LOG);
        writeln!(file.unwrap(), "{line}").unwrap();
    };
    let mut said = std::collections::HashMap::new();
    let mut manifests = Value::Null;
    loop {
        let mut length = 0;
        loop {
            let mut line = String::new();
            if input.read_line(&mut line).unwrap() == 0 {
                return log("gone");
            }
            match line.trim_end().strip_prefix("Content-Length: ") {
                Some(bytes) => length = bytes.parse().unwrap(),
                None => break,
            }
        }
        let mut body = vec![0; length];
        input.read_exact(&mut body).unwrap();
        let message: Value = serde_json::from_slice(&body).unwrap();
        let (id, params) = (&message["id"], &message["params"]);
        let Some(method) = message["method"].as_str() else {
            // The settings it asked for.
            let settings = &message["result"][0];
            manifests = json!([settings["linkedProjects"], settings["cargo"]["features"]]);
            continue;
        };
        log(method);
        let settings = json!({"id":1, "method":"workspace/configuration", "params":{"items":[{"section":"rust-analyzer"}]}});
        match method {
            "initialize" => {
                let capabilities = &params["capabilities"];
                assert_eq!(capabilities["general"]["positionEncodings"][0], "utf-32");
                // Otherwise documentation would be left out.
                let completion = &capabilities["textDocument"]["completion"]["completionItem"];
                let later = &completion["resolveSupport"]["properties"];
                assert_eq!(*later, json!(["additionalTextEdits"]));
                send(json!({"id":id, "result":{"capabilities":{}}}));
            }
            "initialized" | "workspace/didChangeConfiguration" => send(settings),
            "textDocument/hover" => {
                let at = params["position"].to_string();
                let text = format!("{at} {manifests}");
                send(json!({"id":id, "result":{"contents":{"kind":"markdown", "value":text}}}));
            }
            "textDocument/definition" | "textDocument/references" => {
                let at = &params["position"];
                let end =
                    json!({"line":at["line"], "character":at["character"].as_u64().unwrap() + 3});
                let name = json!({"start":at, "end":end});
                let start = json!({"line":0, "character":0});
                let start = json!({"start":start, "end":start});
                let uri = &params["textDocument"]["uri"];
                let result = if method.ends_with("definition") {
                    json!([{"originSelectionRange":name, "targetUri":format!("file://{OUTSIDE}"), "targetRange":start, "targetSelectionRange":start}])
                } else {
                    assert_eq!(params["context"]["includeDeclaration"], true);
                    let other = uri.as_str().unwrap().replace("/src/", "/tools/one/src/");
                    json!([{"uri":other, "range":start}, {"uri":uri, "range":name}])
                };
                send(json!({"id":id, "result":result}));
            }
            "textDocument/completion" => {
                let items = json!([
                    {"label":"bad", "sortText":"3", "deprecated":true, "documentation":"It is bad.\n# Examples"},
                    {"label":"Bag", "sortText":"1", "data":1, "labelDetails":{"detail":"(use a::Bag)"}},
                    {"label":"ball", "sortText":"2", "data":2, "detail":"Ball"},
                    {"label":"bar", "sortText":"4", "data":2},
                    {"label":"other", "sortText":"0"},
                ]);
                let result = json!({"isIncomplete":true, "items":items});
                send(json!({"id":id, "result":result}));
            }
            // It cannot say what the ball needs, and nothing more about the bar.
            "completionItem/resolve" if params["data"] == 2 => {
                send(json!({"id":id, "error":{"code":-32801, "message":"content modified"}}));
            }
            "completionItem/resolve" => {
                let mut item = params.clone();
                let start = json!({"line":0, "character":0});
                item["additionalTextEdits"] =
                    json!([{"range":{"start":start, "end":start}, "newText":"use a::Bag;\n"}]);
                send(json!({"id":id, "result":item}));
            }
            "textDocument/didOpen" | "textDocument/didChange" => {
                let document = &params["textDocument"];
                let text = document["text"].as_str();
                let text = text
                    .or(params["contentChanges"][0]["text"].as_str())
                    .unwrap();
                if text.contains("CRASH") {
                    eprintln!("it broke");
                    std::process::exit(3);
                }
                let mut wrong = Vec::new();
                for (line, text) in text.lines().enumerate() {
                    if let Some(at) = text.find("BAD") {
                        let start = text[..at].encode_utf16().count();
                        let place = |character| json!({"line":line, "character":character});
                        wrong.push(json!({"range":{"start":place(start), "end":place(start + 3)}, "severity":1, "source":"rustc", "code":"E1", "message":"This is bad"}));
                    }
                }
                let uri = document["uri"].as_str().unwrap();
                if said
                    .insert(uri.to_owned(), wrong.clone())
                    .unwrap_or_default()
                    != wrong
                {
                    send(
                        json!({"method":"textDocument/publishDiagnostics", "params":{"uri":uri, "version":document["version"], "diagnostics":wrong}}),
                    );
                }
            }
            "workspace/didChangeWatchedFiles" => {
                let changes = params["changes"].as_array().unwrap().iter();
                changes.for_each(|change| log(&format!("told of {change}")));
            }
            "shutdown" => send(json!({"id":id, "result":null})),
            "exit" => std::process::exit(0),
            _ => {}
        }
    }
}

fn state(bridge: &Bridge) -> (bool, ServerState) {
    let server = &bridge.state.language_servers[0];
    assert_eq!(
        (&*server.name, &*server.files),
        ("rust-analyzer", &["rs".to_owned()][..])
    );
    (server.choice.enabled, server.state.clone())
}

fn enable(bridge: &mut Bridge, enabled: bool) {
    let choice = ServerChoice {
        enabled,
        all_features: false,
    };
    choose(bridge, choice);
}

fn choose(bridge: &mut Bridge, choice: ServerChoice) {
    let name = "rust-analyzer".to_owned();
    let set = bridge.call(Action::SetLanguageServer { name, choice });
    assert_eq!(set, Ok(Answer::Done));
    bridge.until(|state| state.language_servers[0].choice == choice);
}

fn open(bridge: &mut Bridge, path: &str, version: i32, text: &str) {
    let (path, text) = (path.to_owned(), text.to_owned());
    bridge.send(Action::OpenDocument {
        path,
        version,
        text,
    });
}

fn change(bridge: &mut Bridge, path: &str, version: i32, text: &str, saved: bool) {
    let (path, text) = (path.to_owned(), text.to_owned());
    bridge.send(Action::ChangeDocument {
        path,
        version,
        text,
        saved,
    });
}

fn said(bridge: &mut Bridge) -> (String, i32, Vec<Diagnostic>) {
    match bridge.wait(|event| matches!(event, Event::Diagnostics { .. })) {
        Event::Diagnostics {
            path,
            version,
            items,
        } => (path, version, items),
        _ => unreachable!(),
    }
}

fn hover(bridge: &mut Bridge, path: &str, at: Spot) -> Option<Hover> {
    let path = path.to_owned();
    match bridge.call(Action::Hover { path, at }).unwrap() {
        Answer::Hover { hover } => hover,
        other => panic!("{other:?}"),
    }
}

/// Only a repository says which files belong to the project.
fn init_git(project: &Project) {
    let mut git = Command::new("git");
    git.args(["init", "--quiet"]).current_dir(&project.root);
    assert!(git.status().unwrap().success());
}

fn crate_at(project: &Project, folder: &str) {
    let folder = project.root.join(folder);
    fs::create_dir_all(folder.join("src")).unwrap();
    let manifest =
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n";
    fs::write(folder.join("Cargo.toml"), manifest).unwrap();
    fs::write(folder.join("src/lib.rs"), "").unwrap();
}

#[test]
fn a_language_server_speaks_of_the_text_in_the_editor() {
    let project = Project::new();
    crate_at(&project, "");
    crate_at(&project, "tools/one");
    init_git(&project);
    let path = with_server(&project);
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    let log = || fs::read_to_string(project.root.join(LOG)).unwrap_or_default();

    // Looking for it starts nothing, and neither does a text while it is off.
    assert_eq!(state(&bridge), (false, ServerState::Idle));
    // It does not run in the project, which could bring a toolchain with it.
    let toolchain = project.root.join("rust-toolchain.toml");
    fs::write(&toolchain, "[toolchain]\nchannel = \"nightly\"\n").unwrap();
    let found = bridge.call(Action::FindLanguageServers).unwrap();
    fs::remove_file(toolchain).unwrap();
    let Answer::LanguageServers { servers } = found else {
        panic!("{found:?}");
    };
    let expected = FoundServer {
        name: "rust-analyzer".into(),
        title: "Rust".into(),
        fits: true,
        version: Ok("rust-analyzer 9.9 nightly".into()),
        install: Some("rustup component add rust-analyzer".into()),
        about: servers[0].about.clone(),
    };
    assert_eq!(servers[0], expected);
    // Others may be on this computer. The project has no files for them.
    let others = servers[1..]
        .iter()
        .map(|server| (&*server.name, server.fits));
    let expected =
        ["gopls", "typescript-language-server", "basedpyright"].map(|name| (name, false));
    assert_eq!(others.collect::<Vec<_>>(), expected);
    open(&mut bridge, "src/lib.rs", 1, "BAD");
    let at = |line, character| Spot { line, character };
    assert_eq!(hover(&mut bridge, "src/lib.rs", at(0, 0)), None);
    assert_eq!(log(), "");

    // Places are counted in characters, however the server counts them.
    enable(&mut bridge, true);
    let text = "ok\n\u{1f600}\u{e9} BAD\n";
    open(&mut bridge, "src/lib.rs", 2, text);
    let (path, version, items) = said(&mut bridge);
    assert_eq!((&*path, version), ("src/lib.rs", 2));
    let expected = Diagnostic {
        start: at(1, 3),
        end: at(1, 6),
        severity: Severity::Error,
        message: "This is bad".into(),
        source: Some("rustc E1".into()),
        unnecessary: false,
    };
    assert_eq!(items, [expected]);
    bridge.until(|state| state.language_servers[0].state == ServerState::Ready { problem: None });
    let about = hover(&mut bridge, "src/lib.rs", at(1, 3)).unwrap().text;
    assert!(about.starts_with(r#"{"character":4,"line":1}"#), "{about}");
    let manifest = |folder: &str| project.root.join(folder).join("Cargo.toml");
    let own = manifest("").display().to_string();
    let inner = manifest("tools/one").display().to_string();
    assert!(about.contains(&own) && !about.contains(&inner), "{about}");

    // It does not repeat itself, so the bridge does for another editor with the same text.
    change(&mut bridge, "src/lib.rs", 3, &format!("{text}more"), true);
    open(&mut bridge, "src/lib.rs", 4, &format!("{text}more"));
    let (_, version, items) = said(&mut bridge);
    assert_eq!((version, items.len()), (4, 1));
    // The server learns of it after it has spoken of the text.
    let deadline = Instant::now() + PATIENCE;
    while !log().contains("textDocument/didSave") {
        assert!(Instant::now() < deadline, "{}", log());
        std::thread::sleep(Duration::from_millis(20));
    }

    // The workspace of another file is added to the first.
    open(&mut bridge, "tools/one/src/lib.rs", 5, "BAD");
    assert_eq!(said(&mut bridge).0, "tools/one/src/lib.rs");
    let about = hover(&mut bridge, "tools/one/src/lib.rs", at(0, 0));
    let about = about.unwrap().text;
    assert!(about.contains(&own) && about.contains(&inner), "{about}");

    // Another choice starts the server again, with the texts it had.
    assert!(!about.contains("all"), "{about}");
    let choice = ServerChoice {
        enabled: true,
        all_features: true,
    };
    choose(&mut bridge, choice);
    let mut again =
        [said(&mut bridge), said(&mut bridge)].map(|(path, version, _)| (path, version));
    again.sort();
    let texts = [
        ("src/lib.rs".to_owned(), 4),
        ("tools/one/src/lib.rs".to_owned(), 5),
    ];
    assert_eq!(again, texts);
    let about = hover(&mut bridge, "tools/one/src/lib.rs", at(0, 0));
    assert!(about.unwrap().text.contains(r#""all""#));

    // The choice is kept for the next time, and the server ends with the project.
    assert!(bridge.close());
    assert!(log().ends_with("shutdown\nexit\n"), "{}", log());
    let path = with_server(&project);
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    bridge.until(|state| !state.language_servers.is_empty());
    assert_eq!(state(&bridge), (true, ServerState::Idle));
    assert!(bridge.state.language_servers[0].choice.all_features);
    open(&mut bridge, "src/lib.rs", 1, "BAD");
    assert_eq!(said(&mut bridge).2.len(), 1);
    enable(&mut bridge, false);
    assert_eq!(state(&bridge), (false, ServerState::Idle));
    assert_eq!(log().matches("exit\n").count(), 3);
}

#[test]
fn a_name_leads_to_its_definition_and_its_uses() {
    let project = Project::new();
    crate_at(&project, "");
    crate_at(&project, "tools/one");
    fs::write(project.root.join("tools/one/src/lib.rs"), "one\n").unwrap();
    let path = with_server(&project);
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    let spot = |line, character| Spot { line, character };
    let path = || "src/lib.rs".to_owned();
    let at = spot(1, 2);
    let uses = || Action::FindUses { path: path(), at };
    let source = |path: &str| Action::ReadSource { path: path.into() };
    let refusal = bridge.call(uses()).unwrap_err();
    assert!(refusal.contains("is off"), "{refusal}");

    enable(&mut bridge, true);
    open(&mut bridge, "src/lib.rs", 1, "ok\n\u{1f600}\u{e9}BAD\n");
    said(&mut bridge);
    let place = |path: &str, start, end, line: &str| CodePlace {
        path: path.into(),
        start,
        end,
        line: line.into(),
    };
    // One of them is in the editor, and the other one on the disk.
    let expected = Answer::Places {
        name: None,
        places: vec![
            place("src/lib.rs", at, spot(1, 5), "\u{1f600}\u{e9}BAD"),
            place("tools/one/src/lib.rs", spot(0, 0), spot(0, 0), "one"),
        ],
        cut: false,
    };
    assert_eq!(bridge.call(uses()), Ok(expected));

    // Outside of the project only that is read what the server has named.
    let refusal = bridge.call(source(OUTSIDE)).unwrap_err();
    assert!(refusal.contains("has named"), "{refusal}");
    let find = Action::FindDefinitions { path: path(), at };
    let expected = Answer::Places {
        name: Some((at, spot(1, 5))),
        places: vec![place(OUTSIDE, spot(0, 0), spot(0, 0), "[package]")],
        cut: false,
    };
    assert_eq!(bridge.call(find), Ok(expected));
    let Ok(Answer::File { text, .. }) = bridge.call(source(OUTSIDE)) else {
        panic!("it was not read");
    };
    assert_eq!(text, fs::read_to_string(OUTSIDE).unwrap());
    assert!(bridge.call(source("/etc/hosts")).is_err());
}

#[test]
fn a_name_is_completed_together_with_its_import() {
    let project = Project::new();
    let path = with_server(&project);
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    let spot = |line, character| Spot { line, character };
    let complete = |bridge: &mut Bridge, at| {
        let path = "src/lib.rs".into();
        match bridge.call(Action::Complete { path, at }).unwrap() {
            Answer::Completions { items } => items,
            other => panic!("{other:?}"),
        }
    };
    let at = spot(1, 5);
    assert_eq!(complete(&mut bridge, at), []);

    enable(&mut bridge, true);
    open(&mut bridge, "src/lib.rs", 1, "BAD\n\u{1f600}\u{e9} ba\n");
    said(&mut bridge);
    let change = |start, end, text: &str| TextChange {
        start,
        end,
        text: text.into(),
    };
    let item = |name: &str| Completion {
        label: name.into(),
        name: name.into(),
        detail: None,
        documentation: None,
        deprecated: false,
        change: change(spot(1, 3), at, name),
        others: Vec::new(),
    };
    let bad = Completion {
        documentation: Some("It is bad.".into()),
        deprecated: true,
        ..item("bad")
    };
    let bar = item("bar");
    let bag = Completion {
        detail: Some("use a::Bag".into()),
        documentation: Some("```rust\nuse a::Bag;\n```".into()),
        others: vec![change(spot(0, 0), spot(0, 0), "use a::Bag;\n")],
        ..item("Bag")
    };
    assert_eq!(complete(&mut bridge, at), [bad, bar, bag]);
}

#[test]
fn a_server_of_the_user_comes_before_the_known_one() {
    let project = Project::new();
    init_git(&project);
    let path = with_server(&project);
    let elsewhere = tempfile::tempdir().unwrap();
    let program = write_server(elsewhere.path(), "my-server");
    let command = format!("'{}' --stdio", program.display());
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    let save =
        |bridge: &mut Bridge, name: &str, command: &str, files: &str, replaces: Option<&str>| {
            let server = AddedServer {
                name: name.into(),
                command: command.into(),
                files: vec![files.into()],
            };
            let replaces = replaces.map(str::to_owned);
            bridge.call(Action::SaveLanguageServer { server, replaces })
        };
    let remove = |bridge: &mut Bridge, name: &str| {
        let name = name.to_owned();
        bridge.call(Action::RemoveLanguageServer { name })
    };
    let added = |state: &ferrus::bridge::ProjectState| {
        let mut servers = state.language_servers.iter();
        let server = servers.rfind(|server| server.command.is_some())?;
        let is_on = server.choice.enabled;
        Some((server.name.clone(), server.files.join(" "), is_on))
    };
    let is = |name: &str, files: &str| Some((name.to_owned(), files.to_owned(), true));
    assert!(save(&mut bridge, "gopls", &command, "rs", None).is_err());
    assert!(remove(&mut bridge, "rust-analyzer").is_err());

    // Both take the file. Only the known one gets the settings it asks for.
    enable(&mut bridge, true);
    assert_eq!(
        save(&mut bridge, "", &command, "*.rs .txt", None),
        Ok(Answer::Done)
    );
    bridge.until(|state| added(state) == is("my-server", "rs txt"));
    let refusal = save(&mut bridge, "my-server", &command, "rs", None).unwrap_err();
    assert!(refusal.contains("already"), "{refusal}");
    open(&mut bridge, "a.rs", 1, "BAD");
    assert_eq!(said(&mut bridge).0, "a.rs");
    let about = hover(&mut bridge, "a.rs", Spot::default()).unwrap().text;
    assert!(about.ends_with("[null,null]"), "{about}");

    // It is told what something else has written. The first look only remembers the files.
    let log = || fs::read_to_string(project.root.join(LOG)).unwrap_or_default();
    fs::write(project.root.join("new.txt"), "new").unwrap();
    for version in 2.. {
        change(&mut bridge, "a.rs", version, "BAD", true);
        hover(&mut bridge, "a.rs", Spot::default());
        fs::write(project.root.join("new.txt"), "new".repeat(version as usize)).unwrap();
        if log().contains("new.txt\"}") {
            break;
        }
        assert!(version < 200, "{}", log());
        std::thread::sleep(Duration::from_millis(50));
    }

    // Another name and other files, and the known one has its file again.
    let saved = save(&mut bridge, "other", &command, "txt", Some("my-server"));
    assert_eq!(saved, Ok(Answer::Done));
    bridge.until(|state| added(state) == is("other", "txt"));
    open(&mut bridge, "a.rs", 300, "BAD BAD");
    assert_eq!(said(&mut bridge).1, 300);
    let about = hover(&mut bridge, "a.rs", Spot::default()).unwrap().text;
    assert!(!about.contains("null"), "{about}");

    assert!(bridge.close());
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    bridge.until(|state| added(state) == is("other", "txt"));
    assert_eq!(remove(&mut bridge, "other"), Ok(Answer::Done));
    bridge.until(|state| added(state).is_none());

    // A program that is not there is not tried again and again.
    assert_eq!(
        save(&mut bridge, "gone", "/no/such/server", "txt", None),
        Ok(Answer::Done)
    );
    open(&mut bridge, "a.txt", 1, "BAD");
    let reason = "/no/such/server is not installed.".to_owned();
    let failed = ServerState::Failed { reason };
    bridge.until(|state| {
        state
            .language_servers
            .last()
            .is_some_and(|server| server.state == failed)
    });
}

#[test]
fn a_language_server_that_keeps_ending_stays_off() {
    let project = Project::new();
    let path = with_server(&project);
    let mut bridge = Bridge::start(&project, Some(("PATH", &*path)));
    enable(&mut bridge, true);
    open(&mut bridge, "a.rs", 1, "CRASH");
    bridge.until(|state| matches!(state.language_servers[0].state, ServerState::Failed { .. }));
    let reason = "It ended 3 times, exit status: 3. The last line of its log: it broke".to_owned();
    assert_eq!(state(&bridge), (true, ServerState::Failed { reason }));
    change(&mut bridge, "a.rs", 2, "BAD", false);
    let at = Spot::default();
    assert_eq!(hover(&mut bridge, "a.rs", at), None);

    // Another try starts with the text as it is now.
    enable(&mut bridge, true);
    assert_eq!(said(&mut bridge).1, 2);
}
