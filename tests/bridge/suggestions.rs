//! Suggestions of a model at the cursor, with a model server played here.

use super::*;
use ferrus::bridge::{Suggesting, SuggestionSettings, SuggestionWay, TriedSuggestion};

/// What the server saw of a request: its first line, whether it had the key, and its body.
type Seen = (String, bool, Value);

/// How the server is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Takes any prompt, as LM Studio and llama.cpp do. It never ends an answer to `wait`.
    Plain,
    /// Sets the marks itself.
    Ollama,
    /// Has only chat models.
    Chat,
}

fn serve(kind: Kind) -> (String, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (sender, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let sender = sender.clone();
            std::thread::spawn(move || answer(kind, stream.unwrap(), &sender));
        }
    });
    (url, seen)
}

fn answer(kind: Kind, mut stream: TcpStream, seen: &mpsc::Sender<Seen>) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap().to_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "));
    let mut body = vec![0; length.map_or(0, |length| length.parse().unwrap())];
    stream.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let first = head.lines().next().unwrap().replace(" http/1.1", "");
    let has_key = head.contains("authorization: bearer fixture-key");
    let tell = |first: &str| seen.send((first.to_owned(), has_key, body.clone()));
    let mut reply = |status: &str, kind: &str, body: &str| {
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nConnection: close\r\n\r\n{body}"
        )
        .unwrap();
    };
    match first.as_str() {
        "get /api/version" if kind == Kind::Ollama => {
            return reply("200 OK", "application/json", r#"{"version":"0.9.0"}"#);
        }
        "get /api/version" => {
            // As LM Studio does.
            return reply(
                "200 OK",
                "application/json",
                r#"{"error":"Unexpected endpoint"}"#,
            );
        }
        "get /v1/models" => {
            let models = if has_key {
                r#"{"data":[{"id":"own"}]}"#
            } else {
                r#"{"data":[]}"#
            };
            return reply("200 OK", "application/json", models);
        }
        _ => {}
    }

    tell(&first).unwrap();
    let is_chat = first.ends_with("chat/completions");
    if is_chat != (kind == Kind::Chat) {
        return reply("404 Not Found", "application/json", "{}");
    }
    let piece = |text: &str| match is_chat {
        true => json!({"choices":[{"index":0, "delta":{"content":text}, "finish_reason":null}]}),
        false => json!({"choices":[{"index":0, "text":text}]}),
    };
    let start = format!("data: {}\n\n", piece("width *"));
    reply("200 OK", "text/event-stream", &start);
    if body["prompt"]
        .as_str()
        .is_some_and(|prompt| prompt.contains("wait"))
    {
        // Nothing comes, so this returns when the other side has closed the connection.
        let _ = stream.read(&mut [0]);
        return tell("closed").unwrap();
    }
    let end = json!({"choices":[{"index":0, "delta":{}, "finish_reason":"stop"}]});
    let end = if is_chat { end } else { piece("") };
    let _ = write!(
        stream,
        "data: {}\n\ndata: {end}\n\ndata: [DONE]\n\n",
        piece(" height\n")
    );
}

fn settings(base_url: &str, model: &str) -> SuggestionSettings {
    SuggestionSettings {
        enabled: true,
        base_url: Some(base_url.into()),
        model: model.into(),
        ..SuggestionSettings::default()
    }
}

fn save(settings: &SuggestionSettings) -> Action {
    Action::SaveSuggestionSettings {
        settings: settings.clone(),
        key: KeyChange::Set(Secret("fixture-key".into())),
    }
}

fn suggest(path: &str, before: &str) -> Action {
    Action::Suggest {
        path: path.into(),
        before: before.into(),
        after: "\n}\n".into(),
    }
}

fn suggestion(text: &str) -> Result<Answer, String> {
    Ok(Answer::Suggestion { text: text.into() })
}

fn project() -> Project {
    let project = Project::new();
    for name in ["a.rs", "secret.env"] {
        fs::write(project.root.join(name), "text\n").unwrap();
    }
    fs::write(project.root.join(".gitignore"), ".ferrus/\n*.env\n").unwrap();
    let git = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&project.root)
        .status();
    assert!(git.unwrap().success());
    project
}

#[test]
fn a_model_goes_on_between_two_texts() {
    let (url, seen) = serve(Kind::Plain);
    let project = project();
    let mut bridge = Bridge::open(&project);
    // It is off until the user turns it on.
    assert_eq!(bridge.state.suggestions, None);
    assert_eq!(bridge.call(suggest("a.rs", "a")), suggestion(""));

    let saved = bridge
        .call(save(&settings(&url, "Qwen2.5-Coder-1.5B")))
        .unwrap();
    let said = serde_json::to_string(&saved).unwrap();
    assert!(said.contains(r#""has_key":true"#) && !said.contains("fixture-key"));
    let own = Some(Suggesting {
        shares_server: false,
    });
    bridge.until(|state| state.suggestions == own);
    let area = "fn area() {\n    let a = ";
    assert_eq!(
        bridge.call(suggest("a.rs", area)),
        suggestion("width * height")
    );
    let (first, has_key, body) = seen.recv_timeout(PATIENCE).unwrap();
    assert_eq!((first.as_str(), has_key), ("post /v1/completions", true));
    let prompt = format!("<|fim_prefix|>{area}<|fim_suffix|>\n}}\n<|fim_middle|>");
    assert_eq!(body["prompt"], prompt);
    assert!(body["suffix"].is_null() && body["stop"].as_array().unwrap().len() <= 4);

    // What Git ignores goes nowhere: the next request is of another file.
    assert_eq!(bridge.call(suggest("secret.env", "KEY=")), suggestion(""));
    // A key press ends a question, and another one does.
    let first = bridge.send(suggest("a.rs", "wait 1"));
    let is_of = |body: &Value, text: &str| body["prompt"].as_str().unwrap().contains(text);
    assert!(is_of(&seen.recv_timeout(PATIENCE).unwrap().2, "wait 1"));
    let second = bridge.send(suggest("a.rs", "wait 2"));
    let ended = |id: u64| move |event: &Event| matches!(event, Event::Reply { id: reply, result } if *reply == id && *result == suggestion(""));
    bridge.wait(ended(first));
    // The server learns of both, in any order.
    let mut then: Vec<_> = (0..2)
        .map(|_| seen.recv_timeout(PATIENCE).unwrap())
        .collect();
    then.sort_by_key(|(first, ..)| first.clone());
    assert!(then[0].0 == "closed" && is_of(&then[0].2, "wait 1"));
    assert!(is_of(&then[1].2, "wait 2"));
    bridge.send(Action::StopSuggesting);
    bridge.wait(ended(second));
    assert_eq!(seen.recv_timeout(PATIENCE).unwrap().0, "closed");

    // The key goes to its own server when that is asked for its models.
    let models = |base_url: &str| Action::ListModels {
        base_url: Some(base_url.into()),
        key: None,
    };
    let own = Ok(Answer::Models {
        models: vec!["own".into()],
    });
    assert_eq!(bridge.call(models(&url)), own);
    let (other, _seen) = serve(Kind::Plain);
    assert_eq!(
        bridge.call(models(&other)),
        Ok(Answer::Models { models: vec![] })
    );

    // The server of Nano, which is the same one now.
    let provider = provider(url.clone());
    let key = KeyChange::Keep;
    bridge.call(Action::SaveProvider { provider, key }).unwrap();
    let shared = Some(Suggesting {
        shares_server: true,
    });
    bridge.until(|state| state.suggestions == shared);
    assert!(bridge.close());
}

#[test]
fn each_server_is_asked_as_it_can_answer() {
    let project = project();
    let mut bridge = Bridge::open(&project);
    let mut tries = |kind: Kind, model: &str, way: SuggestionWay| {
        let (url, seen) = serve(kind);
        let settings = SuggestionSettings {
            way,
            ..settings(&url, model)
        };
        let key = KeyChange::Set(Secret("fixture-key".into()));
        let answer = bridge.call(Action::TrySuggestions { settings, key });
        let seen: Vec<_> = seen.try_iter().collect();
        assert!(seen.iter().all(|(_, has_key, _)| *has_key));
        let answer = answer.map(|answer| match answer {
            Answer::TriedSuggestion {
                tried: TriedSuggestion { text, way, .. },
            } => (text, way),
            other => panic!("{other:?}"),
        });
        (answer, seen)
    };
    let written = |way| Ok(("width * height".to_owned(), way));

    let (answer, seen) = tries(Kind::Ollama, "qwen2.5-coder:1.5b", SuggestionWay::Auto);
    assert_eq!(answer, written(SuggestionWay::Middle));
    assert!(seen[0].2["suffix"].as_str().unwrap().contains("print(area"));
    assert!(
        seen[0].2["prompt"]
            .as_str()
            .unwrap()
            .starts_with("def area")
    );

    // Its server cannot do what the model could.
    let (answer, seen) = tries(Kind::Chat, "qwen2.5-coder", SuggestionWay::Auto);
    assert_eq!(answer, written(SuggestionWay::Chat));
    let paths: Vec<_> = seen.iter().map(|(first, ..)| first.as_str()).collect();
    let fill = "post /v1/completions";
    assert_eq!(paths, [fill, fill, "post /v1/chat/completions"]);

    let (answer, seen) = tries(Kind::Chat, "small", SuggestionWay::Auto);
    assert_eq!(answer, written(SuggestionWay::Chat));
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].2["reasoning_effort"], "none");
    let asked = seen[0].2["messages"].to_string();
    assert!(asked.contains("return <cursor/>") && asked.contains("area.py"));

    let (answer, _) = tries(Kind::Chat, "small", SuggestionWay::Middle);
    assert!(answer.unwrap_err().contains("404"));
    // Nothing was saved.
    assert_eq!(bridge.state.suggestions, None);
    assert!(bridge.close());
}
