//! Bounded JSON-lines transport on stdio, and the wording of process diagnostics.

use crate::nano::provider::{ProviderDiagnostic, ProviderErrorKind};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Answer, EVENT_BYTES, Event, Level, REQUEST_BYTES, Request};
use std::{
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};

/// Previews are cumulative, so a slow frontend misses nothing when some are dropped.
const PREVIEW_BACKLOG: usize = 8;

#[derive(Clone)]
pub(super) struct Output {
    sender: mpsc::Sender<Event>,
    queued: Arc<AtomicUsize>,
}

pub(super) struct Writer(std::thread::JoinHandle<()>);

impl Writer {
    /// Wait for the last events, unless the frontend has stopped reading.
    pub(super) async fn finish(self) {
        let joined = tokio::task::spawn_blocking(move || self.0.join());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), joined).await;
    }
}

impl Output {
    pub(super) fn spawn() -> (Self, Writer) {
        let (sender, receiver) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let written = queued.clone();
        let writer = std::thread::spawn(move || {
            let mut stdout = std::io::stdout().lock();
            for event in receiver {
                let result = write_event(&mut stdout, &event);
                written.fetch_sub(1, Ordering::Relaxed);
                if result.is_err() {
                    break;
                }
            }
        });
        (Self { sender, queued }, Writer(writer))
    }

    pub(super) fn send(&self, event: Event) {
        self.queued.fetch_add(1, Ordering::Relaxed);
        if self.sender.send(event).is_err() {
            self.queued.fetch_sub(1, Ordering::Relaxed);
        }
    }

    pub(super) fn preview(&self, event: Event) {
        if self.queued.load(Ordering::Relaxed) < PREVIEW_BACKLOG {
            self.send(event);
        }
    }

    pub(super) fn notice(&self, level: Level, text: impl Into<String>) {
        self.send(Event::Notice {
            level,
            text: text.into(),
        });
    }

    pub(super) fn reply(&self, id: u64, result: Result<Answer>) {
        self.send(Event::Reply {
            id,
            result: result.map_err(|error| format!("{error:#}")),
        });
    }
}

fn write_event(writer: &mut impl Write, event: &Event) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(event)?;
    if line.len() >= EVENT_BYTES {
        line = serde_json::to_vec(&oversized(event))?;
    }

    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}

/// What is sent in place of an event over the limit. A request still gets its answer.
fn oversized(event: &Event) -> Event {
    let text = "This is too large to show".to_owned();
    match event {
        Event::Reply { id, .. } => Event::Reply {
            id: *id,
            result: Err(text),
        },
        _ => Event::Notice {
            level: Level::Error,
            text,
        },
    }
}

/// Read requests until stdin closes. A malformed line ends the bridge: the two sides disagree.
pub(super) fn requests() -> tokio::sync::mpsc::Receiver<Result<Request>> {
    let (sender, receiver) = tokio::sync::mpsc::channel(32);
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin());
        loop {
            match read_request(&mut input) {
                Ok(Some(request)) => {
                    if sender.blocking_send(Ok(request)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = sender.blocking_send(Err(error));
                    break;
                }
            }
        }
    });
    receiver
}

fn read_request(input: &mut impl BufRead) -> Result<Option<Request>> {
    let mut line = Vec::new();
    input
        .take(REQUEST_BYTES as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }

    ensure!(line.len() <= REQUEST_BYTES, "A request exceeds its limit");
    ensure!(line.last() == Some(&b'\n'), "Incomplete request");
    serde_json::from_slice(&line)
        .map(Some)
        .context("Malformed request")
}

/// What a Nano diagnostic code means to the user; `None` for ones shown elsewhere.
pub(super) fn diagnostic(code: &str) -> Option<String> {
    if code.starts_with("input_queue_full") {
        return None;
    }

    if let Some(servers) = code.strip_prefix(crate::nano::mcp::UNAVAILABLE) {
        return Some(format!(
            "MCP servers left out of this conversation: {servers}. Check them in Settings."
        ));
    }

    Some(match code {
        "session_failed" => "The Nano session failed.".into(),
        "invalid_command" => "Nano rejected a command.".into(),
        "choice_refused" => "Nano kept its model. Choose the other one again.".into(),
        "decision_refused" => "Nano did not take the decision. Try again.".into(),
        code => format!("Nano reported {code}"),
    })
}

/// Why a request to a model failed, as far as its kind says. It follows "The model did not answer: ".
pub(super) fn failure(kind: &ProviderErrorKind, diagnostic: Option<&ProviderDiagnostic>) -> String {
    use ProviderErrorKind::*;
    let status = match diagnostic {
        Some(ProviderDiagnostic::Http { status }) => Some(status),
        _ => None,
    };
    let words = match kind {
        Transport if status.is_some() => "its server failed",
        Transport => "its server cannot be reached",
        Timeout => "its server took too long",
        RateLimited => "its server is busy or a limit is reached",
        Authentication => "its server did not accept the API key",
        ResponseLimit => "its answer was too long",
        TruncatedStream => "its answer broke off",
        ContextOverflow => "the request is too long for it",
        Unsupported if status.is_some() => "its server refused the request",
        Unsupported if diagnostic.is_none() => "Nano cannot send it this request",
        Protocol | Unsupported => "its server failed on the way, or its answer cannot be read",
    };
    match status {
        Some(status) => format!("{words} (HTTP {status})"),
        None => words.into(),
    }
}

/// The last line an agent logged, and where the rest is.
pub(super) fn log_hint(path: &Path) -> String {
    let last = tail(path).ok().and_then(|text| {
        text.lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| line.chars().take(400).collect::<String>())
    });
    match last {
        Some(last) => format!("{last}\nLog: {}", path.display()),
        None => format!("Log: {}", path.display()),
    }
}

fn tail(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(4096);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(4096).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrus::bridge::Command;

    #[test]
    fn requests_are_bounded_complete_lines() {
        let mut line = serde_json::to_vec(&Request {
            id: 1,
            command: Command::ListSkills,
        })
        .unwrap();
        assert!(read_request(&mut line.as_slice()).is_err());
        line.push(b'\n');
        assert_eq!(read_request(&mut line.as_slice()).unwrap().unwrap().id, 1);
        assert!(read_request(&mut [].as_slice()).unwrap().is_none());

        let long = vec![b' '; REQUEST_BYTES + 1];
        assert!(read_request(&mut long.as_slice()).is_err());
        assert!(read_request(&mut b"{\"id\":1}\n".as_slice()).is_err());
    }

    #[test]
    fn an_answer_over_the_limit_is_still_an_answer() {
        let task = ferrus::bridge::TaskDetails {
            task: "x".repeat(EVENT_BYTES),
            ..Default::default()
        };
        let mut line = Vec::new();
        let event = Event::Reply {
            id: 7,
            result: Ok(Answer::Task { task }),
        };
        write_event(&mut line, &event).unwrap();
        let sent = serde_json::from_slice(&line).unwrap();
        assert!(matches!(
            sent,
            Event::Reply {
                id: 7,
                result: Err(_)
            }
        ));
    }

    #[test]
    fn an_exit_is_explained_by_the_last_logged_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        assert!(log_hint(&path).starts_with("Log: "));
        std::fs::write(&path, "starting\nError: no model\n\n").unwrap();
        assert!(log_hint(&path).starts_with("Error: no model\nLog: "));
    }
}
