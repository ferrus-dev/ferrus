//! The messages of the Language Server Protocol: their frames, addresses of files, and places in a
//! text.

use anyhow::{Context, Result, bail, ensure};
use ferrus::bridge::{Diagnostic, Hover, Severity, Spot};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

const HEADER_BYTES: u64 = 8 * 1024;
const MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// Of one file. A broken file can have thousands.
const DIAGNOSTICS: usize = 500;
const DIAGNOSTIC_CHARS: usize = 4_000;
const HOVER_CHARS: usize = 20_000;

/// Both sides count their requests, so the ID alone does not say whose it is.
#[derive(Debug, PartialEq)]
pub(super) enum Message {
    /// The server wants an answer.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    /// The answer to a request of ours.
    Answer {
        id: u64,
        result: Result<Value, String>,
    },
}

pub(super) fn request(id: u64, method: &str, params: Value) -> Vec<u8> {
    frame(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
}

pub(super) fn notification(method: &str, params: Value) -> Vec<u8> {
    frame(json!({"jsonrpc":"2.0", "method":method, "params":params}))
}

pub(super) fn answer(id: Value, result: Option<Value>) -> Vec<u8> {
    frame(match result {
        Some(result) => json!({"jsonrpc":"2.0", "id":id, "result":result}),
        None => {
            json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32601, "message":"Not supported"}})
        }
    })
}

fn frame(message: Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

/// `None` at the end of the stream.
pub(super) async fn read(input: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Message>> {
    loop {
        let mut length = None;
        loop {
            let mut line = Vec::new();
            let mut header = (&mut *input).take(HEADER_BYTES);
            if header.read_until(b'\n', &mut line).await? == 0 {
                ensure!(length.is_none(), "A message without its end");
                return Ok(None);
            }
            let line = std::str::from_utf8(&line).context("A header that is not text")?;
            let line = line
                .strip_suffix("\r\n")
                .context("A header without its end")?;
            if line.is_empty() {
                break;
            }
            let (name, value) = line.split_once(':').context("An unknown header")?;
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>()?);
            }
        }
        let length = length.context("A message without its length")?;
        ensure!(length <= MESSAGE_BYTES, "A message of {length} bytes");
        let mut body = vec![0; length];
        input.read_exact(&mut body).await?;
        // What is neither is left out, as the protocol asks.
        if let Some(message) = parse(serde_json::from_slice(&body)?) {
            return Ok(Some(message));
        }
    }
}

fn parse(mut message: Value) -> Option<Message> {
    let id = message.get("id").filter(|id| !id.is_null()).cloned();
    let method = message["method"].as_str().map(str::to_owned);
    let params = message["params"].take();
    Some(match (method, id) {
        (Some(method), Some(id)) => Message::Request { id, method, params },
        (Some(method), None) => Message::Notification { method, params },
        (None, Some(id)) => Message::Answer {
            id: id.as_u64()?,
            result: match message.get("error") {
                Some(error) => Err(error["message"].as_str().unwrap_or("An error").to_owned()),
                None => Ok(message["result"].take()),
            },
        },
        (None, None) => return None,
    })
}

/// The address of an absolute path.
pub(super) fn uri(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let start = if path.starts_with('/') { "" } else { "/" };
    let mut uri = format!("file://{start}");
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                uri.push(byte as char);
            }
            byte => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// The path of a file below `root`, both as addresses. Servers write the same one in other ways.
pub(super) fn relative(root: &str, uri: &str) -> Option<String> {
    let (root, path) = (decoded(root)?, decoded(uri)?);
    let is_below = match (path.get(..root.len()), cfg!(windows)) {
        (Some(start), true) => start.eq_ignore_ascii_case(&root),
        (Some(start), false) => start == root,
        (None, _) => false,
    };
    let rest = path.get(root.len()..).filter(|_| is_below)?;
    Some(rest.strip_prefix('/')?.to_owned())
}

/// The whole path in the address of a file.
pub(super) fn path_of(uri: &str) -> Option<String> {
    let path = decoded(uri.strip_prefix("file://")?)?;
    let path = if cfg!(windows) {
        path.strip_prefix('/')?.replace('/', "\\")
    } else {
        path
    };
    std::path::Path::new(&path).is_absolute().then_some(path)
}

fn decoded(uri: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        bytes.push(if *first == b'%' {
            let digits = std::str::from_utf8(after.get(..2)?).ok()?;
            rest = &after[2..];
            u8::from_str_radix(digits, 16).ok()?
        } else {
            *first
        });
    }
    String::from_utf8(bytes).ok()
}

/// How a server counts the characters of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Units {
    /// As the bridge does.
    Characters,
    /// The way of a server that does not say.
    Utf16,
}

impl Units {
    pub(super) fn named(encoding: Option<&str>) -> Result<Self> {
        match encoding {
            Some("utf-32") => Ok(Self::Characters),
            Some("utf-16") | None => Ok(Self::Utf16),
            Some(other) => bail!("It counts characters in {other}"),
        }
    }

    pub(super) fn to_server(self, text: &str, at: Spot) -> Value {
        let character = match self {
            Self::Characters => at.character,
            Self::Utf16 => {
                let line = text.lines().nth(at.line as usize).unwrap_or_default();
                let before = line.chars().take(at.character as usize);
                before.map(|character| character.len_utf16() as u32).sum()
            }
        };
        json!({"line":at.line, "character":character})
    }

    fn spot(self, lines: &[&str], place: &Value) -> Option<Spot> {
        let line = u32::try_from(place["line"].as_u64()?).ok()?;
        let character = u32::try_from(place["character"].as_u64()?).ok()?;
        let character = match self {
            Self::Characters => character,
            Self::Utf16 => {
                let mut left = character as usize;
                let text = lines.get(line as usize).copied().unwrap_or_default();
                let before = text.chars().take_while(|character| {
                    let fits = left >= character.len_utf16();
                    left = left.saturating_sub(character.len_utf16());
                    fits
                });
                before.count() as u32
            }
        };
        Some(Spot { line, character })
    }

    pub(super) fn range(self, lines: &[&str], range: &Value) -> Option<(Spot, Spot)> {
        let start = self.spot(lines, &range["start"])?;
        Some((start, self.spot(lines, &range["end"])?))
    }

    /// What a server says about this text, in the order of the text.
    pub(super) fn diagnostics(self, text: &str, items: &[Value]) -> Vec<Diagnostic> {
        let lines: Vec<_> = text.lines().collect();
        let mut found: Vec<_> = items
            .iter()
            .filter_map(|item| {
                let (start, end) = self.range(&lines, &item["range"])?;
                let code = match &item["code"] {
                    Value::Number(code) => Some(code.to_string()),
                    code => code.as_str().map(str::to_owned),
                };
                let source = item["source"].as_str().map(str::to_owned);
                let source: Vec<_> = source.into_iter().chain(code).collect();
                let tags = item["tags"].as_array();
                Some(Diagnostic {
                    start,
                    end,
                    severity: match item["severity"].as_u64() {
                        Some(1) => Severity::Error,
                        Some(2) => Severity::Warning,
                        Some(4) => Severity::Hint,
                        _ => Severity::Info,
                    },
                    message: shortened(item["message"].as_str()?, DIAGNOSTIC_CHARS),
                    source: (!source.is_empty()).then(|| source.join(" ")),
                    unnecessary: tags.is_some_and(|tags| tags.contains(&json!(1))),
                })
            })
            .collect();
        // The errors are the last to be left out.
        found.sort_by_key(|item| item.severity);
        found.truncate(DIAGNOSTICS);
        found.sort_by_key(|item| (item.start, item.end));
        found
    }

    pub(super) fn hover(self, text: &str, answer: &Value) -> Option<Hover> {
        let contents = &answer["contents"];
        let parts = match contents {
            Value::Array(parts) => parts.iter().filter_map(marked).collect(),
            contents => marked(contents).into_iter().collect::<Vec<_>>(),
        };
        let markdown = parts.join("\n\n");
        let lines: Vec<_> = text.lines().collect();
        (!markdown.trim().is_empty()).then(|| Hover {
            text: shortened(markdown.trim(), HOVER_CHARS),
            range: self.range(&lines, &answer["range"]),
        })
    }
}

/// A text, or code with its language.
fn marked(part: &Value) -> Option<String> {
    let text = part.as_str().or(part["value"].as_str())?;
    Some(match part["language"].as_str() {
        Some(language) => format!("```{language}\n{text}\n```"),
        None => text.to_owned(),
    })
}

pub(super) fn shortened(text: &str, characters: usize) -> String {
    match text.char_indices().nth(characters) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn all(bytes: &[u8]) -> Result<Vec<Message>> {
        let mut input = bytes;
        let mut messages = Vec::new();
        while let Some(message) = read(&mut input).await? {
            messages.push(message);
        }
        Ok(messages)
    }

    #[tokio::test]
    async fn messages_are_told_apart_and_garbage_is_an_error() {
        let bytes = [
            request(1, "hover", json!({"a":"\u{e9}"})),
            notification("exit", Value::Null),
            frame(json!({"jsonrpc":"2.0"})),
            frame(json!({"id":1, "result":[2]})),
            answer(json!(1), None),
            frame(json!({"id":"own", "method":"ask"})),
        ];
        let messages = all(&bytes.concat()).await.unwrap();
        let method = |name: &str| name.to_owned();
        assert_eq!(
            messages,
            [
                Message::Request {
                    id: json!(1),
                    method: method("hover"),
                    params: json!({"a":"\u{e9}"})
                },
                Message::Notification {
                    method: method("exit"),
                    params: Value::Null
                },
                Message::Answer {
                    id: 1,
                    result: Ok(json!([2]))
                },
                Message::Answer {
                    id: 1,
                    result: Err("Not supported".into())
                },
                Message::Request {
                    id: json!("own"),
                    method: method("ask"),
                    params: Value::Null
                },
            ]
        );

        for broken in [
            "Hello\r\n\r\n",
            "Content-Length: 5\r\n",
            "Content-Length: 5\r\n\r\n{}",
            "Content-Length: 99999999999\r\n\r\n",
            "Content-Type: x\r\n\r\n{}",
        ] {
            assert!(all(broken.as_bytes()).await.is_err(), "{broken}");
        }
        assert!(all(&[b'a'; 10_000]).await.is_err());
    }

    #[test]
    fn a_file_is_found_by_its_address_however_it_is_written() {
        let root = uri("/a b/\u{e9}");
        assert_eq!(root, "file:///a%20b/%C3%A9");
        let below = |uri: &str| relative(&root, uri);
        assert_eq!(
            below("file:///a%20b/%c3%a9/src/%61.rs").unwrap(),
            "src/a.rs"
        );
        assert_eq!(below(&uri("/a b/\u{e9}/x y#1.rs")).unwrap(), "x y#1.rs");
        for other in [
            "file:///a%20b/%C3%A9",
            "file:///a%20b/%C3%A9x/a.rs",
            "file:///other/a.rs",
            "untitled:a%2",
        ] {
            assert_eq!(below(other), None, "{other}");
        }
    }

    #[test]
    fn places_are_counted_the_way_of_the_server() {
        let text = "ok\nlet \u{1f600} = \u{e9}; x\n";
        let at = |character| Spot { line: 1, character };
        let wide = Units::named(None).unwrap();
        assert_eq!(
            wide.to_server(text, at(11)),
            json!({"line":1, "character":12})
        );
        assert_eq!(Units::named(Some("utf-32")).unwrap(), Units::Characters);
        assert!(Units::named(Some("utf-8")).is_err());

        let place = |start, end| json!({"start":{"line":1, "character":start}, "end":{"line":1, "character":end}});
        let items = [
            json!({"range":place(12, 13), "severity":2, "code":7, "source":"lint", "message":"late", "tags":[1]}),
            json!({"range":place(4, 6), "severity":1, "message":"first"}),
            json!({"message":"nowhere"}),
        ];
        let found = wide.diagnostics(text, &items);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].start, found[0].end), (at(4), at(5)));
        assert_eq!(found[1].start, at(11));
        assert_eq!(found[1].source.as_deref(), Some("lint 7"));
        assert!(found[1].unnecessary && !found[0].unnecessary);
        assert_eq!(Units::Characters.diagnostics(text, &items)[1].start, at(12));
    }

    #[test]
    fn the_errors_stay_when_there_is_too_much() {
        let item = |line: usize, severity| json!({"range":{"start":{"line":line, "character":0}, "end":{"line":line, "character":1}}, "severity":severity, "message":"m"});
        let mut items: Vec<_> = (0..DIAGNOSTICS).map(|line| item(line, 2)).collect();
        items.push(item(DIAGNOSTICS, 1));
        let found = Units::Characters.diagnostics("", &items);
        assert_eq!(found.len(), DIAGNOSTICS);
        assert_eq!(found[DIAGNOSTICS - 1].severity, Severity::Error);
    }

    #[test]
    fn every_way_to_answer_a_hover_becomes_markdown() {
        let hover = |contents: Value| {
            let hover = Units::Characters.hover("", &json!({ "contents": contents }));
            hover.map(|hover| hover.text)
        };
        assert_eq!(
            hover(json!({"kind":"markdown", "value":"\n**a**\n"})).unwrap(),
            "**a**"
        );
        assert_eq!(
            hover(json!([{"language":"rust", "value":"fn a()"}, "docs"])).unwrap(),
            "```rust\nfn a()\n```\n\ndocs"
        );
        assert_eq!(hover(json!([])), None);
        assert_eq!(hover(Value::Null), None);
    }
}
