//! Bounded frontend protocol. Durable session records remain authoritative.

use super::{
    journal::Journal,
    provider::{ModelChoice, ProviderErrorKind},
    session::{Budget, EndReason, Record, SessionEvent},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::sync::{Arc, Condvar, Mutex};

pub(crate) const VERSION: u32 = 1;
pub(crate) const FRAME_BYTES: usize = 32 * 1024;
pub(crate) const PREVIEW_BYTES: usize = 256 * 1024;
// Cumulative text previews must fit even after worst-case JSON escaping.
const EVENT_FRAME_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Preview {
    turn: u64,
    text: String,
    published: Option<std::time::Instant>,
}

impl Preview {
    pub(crate) fn update(&mut self, turn: u64, text: &str) -> Option<Event> {
        if self.turn != turn {
            self.turn = turn;
            self.text.clear();
            self.published = None;
        }

        let mut end = text
            .len()
            .min(PREVIEW_BYTES.saturating_sub(self.text.len()));
        while !text.is_char_boundary(end) {
            end -= 1;
        }

        self.text.push_str(&text[..end]);
        if end < text.len() {
            const NOTICE: &str =
                "\n[Streaming display limit reached; full response appears when complete]";
            let mut keep = PREVIEW_BYTES - NOTICE.len();
            while !self.text.is_char_boundary(keep) {
                keep -= 1;
            }

            self.text.truncate(keep);
            self.text.push_str(NOTICE);
        }

        // Keep provider callbacks cheap; the UI paints at most ten times a second.
        if self
            .published
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(100))
        {
            return None;
        }

        self.published = Some(std::time::Instant::now());
        Some(Event::Text {
            turn,
            text: self.text.clone(),
        })
    }
}

/// Own a pipe handle without holding Rust's global stdout lock during blocked I/O.
pub(crate) fn stdout_file() -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(std::fs::File::from(
            std::io::stdout().as_fd().try_clone_to_owned()?,
        ))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(std::fs::File::from(
            std::io::stdout().as_handle().try_clone_to_owned()?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CommandKind {
    Start,
    Cancel,
    Interact,
    Steer {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_id: Option<String>,
    },
    Decide(Decision),
    /// Continue with another model, from the next request on.
    Choose(ModelChoice),
}

/// The user's answer to a proposed definition. It names the call whose content was on screen, so
/// a late answer cannot confirm another draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Decision {
    pub call_id: String,
    pub approved: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Command {
    pub version: u32,
    pub command: CommandKind,
}

impl Command {
    pub(crate) fn new(command: CommandKind) -> Self {
        Self {
            version: VERSION,
            command,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Event {
    Ready,
    Text {
        turn: u64,
        text: String,
    },
    Progress {
        sequence: u64,
        phase: Phase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<ProgressDetail>,
    },
    Ended {
        reason: EndReason,
        durable: bool,
    },
    Error {
        code: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Started,
    Model,
    ModelFailed,
    ModelTruncated,
    Tool,
    ToolFinished,
    InputRequested,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ProgressDetail {
    Model {
        turn: u64,
    },
    Tool {
        name: String,
    },
    ModelFailed {
        error: Option<ProviderErrorKind>,
        /// For the user who watches. Neither the journal nor a log has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
}

/// Coalesce previews while retaining the latest diagnostic until each frontend observes it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ObservedEvents {
    pub latest: Option<Event>,
    pub notice: Option<String>,
    pub notice_sequence: u64,
    pub rejected_input: Option<String>,
    pub failure: Option<Failure>,
}

/// Why a request failed, and the record that it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub sequence: u64,
    pub why: String,
}

impl ObservedEvents {
    pub(crate) fn observe(&mut self, event: Event) {
        if let Event::Error { code } = &event {
            if let Some(id) = code.strip_prefix("input_queue_full:") {
                self.rejected_input = Some(id.into());
            }

            self.notice = Some(code.clone());
            self.notice_sequence = self.notice_sequence.saturating_add(1);
        }

        if let Some(failure) = event.failure() {
            self.failure = Some(failure);
        }

        self.latest = Some(event);
    }
}

impl Event {
    /// Say why the request failed, if the event is about one that did.
    pub(crate) fn explain(&mut self, reason: Option<String>) {
        if let Self::Progress {
            detail: Some(ProgressDetail::ModelFailed { why, .. }),
            ..
        } = self
        {
            *why = reason;
        }
    }

    fn failure(&self) -> Option<Failure> {
        match self {
            Self::Progress {
                sequence,
                detail: Some(ProgressDetail::ModelFailed { why: Some(why), .. }),
                ..
            } => Some(Failure {
                sequence: *sequence,
                why: why.clone(),
            }),
            _ => None,
        }
    }

    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Ready => "ready".into(),
            Self::Text { .. } => "streaming response".into(),
            Self::Progress { phase, detail, .. } => match detail {
                Some(ProgressDetail::Model { turn }) => {
                    format!("generating response (turn {turn})")
                }
                Some(ProgressDetail::Tool { name }) => {
                    format!("tool request: {}", tool_label(name))
                }
                Some(ProgressDetail::ModelFailed {
                    error: Some(error), ..
                }) => {
                    format!("model request failed: {error:?}")
                }
                _ => match phase {
                    Phase::Started => "session started",
                    Phase::Model => "generating response",
                    Phase::ModelFailed => "model request failed; see diagnostics",
                    Phase::ModelTruncated => "response reached output limit; continuing",
                    Phase::Tool => "tool request",
                    Phase::ToolFinished => "tool finished",
                    Phase::InputRequested => "waiting for your input",
                }
                .into(),
            },
            Self::Ended { reason, durable } => {
                if *reason == EndReason::ProviderTruncated {
                    return format!(
                        "session ended: ProviderTruncated (model output limit reached), durable={durable}"
                    );
                }

                format!("session ended: {reason:?}, durable={durable}")
            }
            Self::Error { .. } => "session error; see diagnostics".into(),
        }
    }

    /// Keep internal model/finish markers in the scoped log, not the HQ transcript.
    pub(crate) fn show_in_hq(&self) -> bool {
        matches!(
            self,
            Self::Ended { .. }
                | Self::Error { .. }
                | Self::Progress {
                    phase: Phase::ModelFailed,
                    ..
                }
                | Self::Progress {
                    phase: Phase::ModelTruncated,
                    ..
                }
                | Self::Progress {
                    phase: Phase::Tool,
                    detail: Some(ProgressDetail::Tool { .. }),
                    ..
                }
        )
    }
}

fn tool_label(name: &str) -> &str {
    if !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        name
    } else {
        "[invalid tool name]"
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Frame {
    pub version: u32,
    pub event: Event,
}

pub(crate) fn read_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    read_bounded_line(reader, FRAME_BYTES)
}

fn read_bounded_line(reader: &mut impl BufRead, limit: usize) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    std::io::Read::take(reader, limit as u64 + 1).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }

    ensure!(line.len() <= limit, "Nano frame exceeds byte limit");
    ensure!(line.last() == Some(&b'\n'), "Incomplete nano frame");
    Ok(Some(line))
}

pub(crate) fn read_command(reader: &mut impl BufRead) -> Result<Option<CommandKind>> {
    let Some(line) = read_line(reader)? else {
        return Ok(None);
    };
    let frame: Command =
        serde_json::from_slice(&line).map_err(|_| anyhow::anyhow!("Malformed nano command"))?;
    ensure!(
        frame.version == VERSION,
        "Unsupported nano protocol version"
    );
    Ok(Some(frame.command))
}

pub(crate) fn read_event(reader: &mut impl BufRead) -> Result<Option<Event>> {
    let Some(line) = read_bounded_line(reader, EVENT_FRAME_BYTES)? else {
        return Ok(None);
    };
    let frame: Frame =
        serde_json::from_slice(&line).map_err(|_| anyhow::anyhow!("Malformed nano event"))?;
    ensure!(
        frame.version == VERSION,
        "Unsupported nano protocol version"
    );
    Ok(Some(frame.event))
}

pub(crate) fn write_command(writer: &mut impl Write, command: CommandKind) -> Result<()> {
    writer.write_all(&super::journal::encode(
        &Command::new(command),
        FRAME_BYTES - 1,
    )?)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// Apply the exact wire limit, including JSON escaping and the terminating newline.
pub(crate) fn validate_identified_steer(text: &str, input_id: Option<&str>) -> Result<()> {
    ensure!(
        input_id.is_none_or(super::journal::valid_id),
        "Invalid input identity"
    );
    write_command(
        &mut std::io::sink(),
        CommandKind::Steer {
            text: text.into(),
            input_id: input_id.map(str::to_owned),
        },
    )
}

#[derive(Default)]
struct Mailbox {
    latest: Option<Event>,
    notice: Option<Event>,
    rejection: Option<Event>,
    /// The end of the session follows it at once, and does not replace it.
    failure: Option<Event>,
    closed: bool,
}

/// One coalesced pending event; a blocked UI never holds up a journal append or heartbeat.
#[derive(Clone)]
pub(crate) struct Output(Arc<(Mutex<Mailbox>, Condvar)>);

impl Output {
    pub(crate) fn spawn(
        writer: impl Write + Send + 'static,
    ) -> (Self, tokio::sync::oneshot::Receiver<()>) {
        let output = Self(Arc::new((Mutex::new(Mailbox::default()), Condvar::new())));
        let owned = output.clone();
        let (done, receiver) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = owned.write(writer);
            let _ = done.send(());
        });
        (output, receiver)
    }

    pub(crate) fn publish(&self, event: Event) {
        let mut mailbox = self
            .0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !mailbox.closed {
            if matches!(&event, Event::Error { code } if code.starts_with("input_queue_full:")) {
                mailbox.rejection = Some(event);
            } else if matches!(event, Event::Error { .. }) {
                mailbox.notice = Some(event);
            } else if event.failure().is_some() {
                // It is newer than what still waits here.
                mailbox.latest = None;
                mailbox.failure = Some(event);
            } else {
                mailbox.latest = Some(event);
            }

            self.0.1.notify_one();
        }
    }

    pub(crate) fn close(&self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed = true;
        self.0.1.notify_one();
    }

    fn write(&self, mut writer: impl Write) -> Result<()> {
        loop {
            let event = {
                let mut mailbox = self
                    .0
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while mailbox.latest.is_none()
                    && mailbox.notice.is_none()
                    && mailbox.rejection.is_none()
                    && mailbox.failure.is_none()
                    && !mailbox.closed
                {
                    mailbox = self
                        .0
                        .1
                        .wait(mailbox)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }

                match mailbox
                    .rejection
                    .take()
                    .or_else(|| mailbox.notice.take())
                    .or_else(|| mailbox.failure.take())
                    .or_else(|| mailbox.latest.take())
                {
                    Some(event) => event,
                    None => return Ok(()),
                }
            };
            writer.write_all(&super::journal::encode(
                &Frame {
                    version: VERSION,
                    event,
                },
                EVENT_FRAME_BYTES - 1,
            )?)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
}

pub(crate) struct ObservedJournal<J> {
    pub journal: J,
    pub output: Output,
    pub commands: Option<tokio::sync::mpsc::Receiver<super::session::SessionCommand>>,
    pub streaming: Preview,
    pub interactive: bool,
    pub preview_enabled: Arc<std::sync::atomic::AtomicBool>,
    pub why: Option<String>,
}

impl<J: Journal> Journal for ObservedJournal<J> {
    fn append(&mut self, event: SessionEvent, budget: &Budget) -> Result<Record> {
        let record = self.journal.append(event, budget)?;
        if let Some(mut event) = progress(&record) {
            event.explain(self.why.take());
            self.output.publish(event);
        }

        Ok(record)
    }

    fn checkpoint(&mut self) -> Result<()> {
        self.journal.checkpoint()
    }

    fn take_commands(
        &mut self,
    ) -> Option<tokio::sync::mpsc::Receiver<super::session::SessionCommand>> {
        self.commands.take()
    }

    fn interactive(&self) -> bool {
        self.interactive
    }

    fn model_delta(&mut self, turn: u64, text: &str) {
        if self
            .preview_enabled
            .load(std::sync::atomic::Ordering::Relaxed)
            && let Some(event) = self.streaming.update(turn, text)
        {
            self.output.publish(event);
        }
    }

    fn notice(&mut self, code: &str) {
        self.output.publish(Event::Error { code: code.into() });
    }

    fn explain(&mut self, why: String) {
        self.why = Some(why);
    }
}

pub(crate) fn progress(record: &Record) -> Option<Event> {
    let (phase, detail) = match &record.event {
        SessionEvent::Started { .. } => (Phase::Started, None),
        SessionEvent::ModelStarted { turn } => {
            (Phase::Model, Some(ProgressDetail::Model { turn: *turn }))
        }
        SessionEvent::ModelFailed { error, .. } => (
            Phase::ModelFailed,
            Some(ProgressDetail::ModelFailed {
                error: error.clone(),
                why: None,
            }),
        ),
        SessionEvent::ModelCompleted { response, .. }
            if response.finish == super::provider::FinishReason::Length =>
        {
            (Phase::ModelTruncated, None)
        }
        SessionEvent::ToolIntent { call, .. } => (
            Phase::Tool,
            Some(ProgressDetail::Tool {
                name: tool_label(&call.name).into(),
            }),
        ),
        SessionEvent::ToolResult { .. } => (Phase::ToolFinished, None),
        SessionEvent::InputRequested => (Phase::InputRequested, None),
        _ => return None,
    };
    Some(Event::Progress {
        sequence: record.sequence,
        phase,
        detail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn coalesced_streaming_retains_the_response_prefix_and_fits_the_event_budget() {
        let mut preview = Preview::default();
        let beginning = format!("Start\n{}", "a".repeat(2048));
        preview.update(1, &beginning).unwrap();
        // Whether a frame is published here depends on scheduling. Either way,
        // the next cumulative frame must retain all earlier text.
        let _ = preview.update(1, &"b".repeat(FRAME_BYTES));
        preview.published = None;
        let event = preview.update(1, "\nEnd").unwrap();
        let Event::Text { text, .. } = &event else {
            panic!("text expected")
        };
        assert!(text.starts_with(&beginning));
        assert!(text.ends_with("\nEnd"));
        assert!(text.len() > FRAME_BYTES);
        let mut bytes = super::super::journal::encode(
            &Frame {
                version: VERSION,
                event: event.clone(),
            },
            EVENT_FRAME_BYTES - 1,
        )
        .unwrap();
        bytes.push(b'\n');
        assert_eq!(read_event(&mut Cursor::new(bytes)).unwrap(), Some(event));
        preview.published = None;
        let event = preview
            .update(2, &"\u{0001}".repeat(PREVIEW_BYTES + 10))
            .unwrap();
        let Event::Text { text, .. } = &event else {
            panic!("text expected")
        };
        assert_eq!(text.len(), PREVIEW_BYTES);
        assert!(text.starts_with('\u{0001}'));
        assert!(text.ends_with("full response appears when complete]"));
        assert!(
            super::super::journal::encode(
                &Frame {
                    version: VERSION,
                    event
                },
                EVENT_FRAME_BYTES - 1
            )
            .is_ok()
        );
        assert!(read_event(&mut Cursor::new(vec![b' '; EVENT_FRAME_BYTES + 1])).is_err());
    }

    #[test]
    fn command_frames_are_bounded_versioned_and_strict() {
        let mut bytes = Vec::new();
        write_command(&mut bytes, CommandKind::Start).unwrap();
        assert_eq!(
            read_command(&mut Cursor::new(bytes)).unwrap(),
            Some(CommandKind::Start)
        );
        let decide =
            b"{\"version\":1,\"command\":{\"decide\":{\"call_id\":\"call-3\",\"approved\":true}}}\n";
        assert_eq!(
            read_command(&mut Cursor::new(decide)).unwrap(),
            Some(CommandKind::Decide(Decision {
                call_id: "call-3".into(),
                approved: true
            }))
        );
        let choose = b"{\"version\":1,\"command\":{\"choose\":{\"model\":\"local/model\",\"reasoning_effort\":\"high\"}}}\n";
        assert_eq!(
            read_command(&mut Cursor::new(choose)).unwrap(),
            Some(CommandKind::Choose(ModelChoice {
                provider: None,
                model: "local/model".into(),
                reasoning_effort: Some(crate::nano::provider::ReasoningEffort::High),
            }))
        );
        for invalid in [
            b"{\"version\":2,\"command\":\"start\"}\n".to_vec(),
            b"{\"version\":1,\"command\":\"start\",\"task\":\"foreign\"}\n".to_vec(),
            b"{\"version\":1,\"command\":\"start\"}".to_vec(),
            b"not json\n".to_vec(),
            b"{\"version\":1,\"command\":{\"steer\":{\"text\":\"hello\",\"role\":\"supervisor\"}}}\n".to_vec(),
            vec![b' '; FRAME_BYTES + 1],
        ] {
            assert!(read_command(&mut Cursor::new(invalid)).is_err());
        }

        assert!(read_event(&mut Cursor::new(b"command output\n")).is_err());
        assert!(
            read_event(&mut Cursor::new(
                b"{\"version\":2,\"event\":{\"type\":\"ready\"}}\n"
            ))
            .is_err()
        );
    }

    #[test]
    fn progress_reports_safe_activity_without_flooding_hq_with_internal_markers() {
        let mut record = Record {
            version: 1,
            session_id: "run".into(),
            sequence: 7,
            budget: Budget::default(),
            event: SessionEvent::ModelStarted { turn: 3 },
        };
        let event = progress(&record).unwrap();
        assert_eq!(event.summary(), "generating response (turn 3)");
        assert!(!event.show_in_hq());
        for (name, label) in [
            ("read_file", "read_file"),
            ("bad\nname", "[invalid tool name]"),
        ] {
            record.event = SessionEvent::ToolIntent {
                call_id: "call-1".into(),
                call: crate::nano::tools::ToolCall {
                    provider_call_id: "provider-secret".into(),
                    name: name.into(),
                    arguments: "secret arguments and file content".into(),
                },
                effect_plan: None,
                start_recorded: true,
            };
            let event = progress(&record).unwrap();
            assert_eq!(event.summary(), format!("tool request: {label}"));
            assert!(event.show_in_hq());
            let bytes = super::super::journal::encode(
                &Frame {
                    version: VERSION,
                    event: event.clone(),
                },
                FRAME_BYTES - 1,
            )
            .unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("secret"));
            let mut line = bytes;
            line.push(b'\n');
            assert_eq!(read_event(&mut Cursor::new(line)).unwrap(), Some(event));
        }

        record.event = SessionEvent::ModelFailed {
            retryable: true,
            usage: crate::nano::provider::Usage {
                input_tokens: 1,
                output_tokens: 1,
                reported: false,
                ..Default::default()
            },
            error: Some(ProviderErrorKind::Timeout),
            diagnostic: None,
        };
        let event = progress(&record).unwrap();
        assert_eq!(event.summary(), "model request failed: Timeout");
        assert!(event.show_in_hq());
        record.event = SessionEvent::ModelCompleted {
            response: crate::nano::provider::ModelResponse {
                finish: crate::nano::provider::FinishReason::Length,
                text: "secret partial model response".into(),
                calls: Vec::new(),
                continuation: None,
            },
            usage: crate::nano::provider::Usage {
                input_tokens: 1,
                output_tokens: 1,
                reported: true,
                ..Default::default()
            },
        };
        let event = progress(&record).unwrap();
        assert_eq!(event.summary(), "response reached output limit; continuing");
        assert!(event.show_in_hq());
        assert!(!serde_json::to_string(&event).unwrap().contains("secret"));
        let legacy = read_event(&mut Cursor::new(b"{\"version\":1,\"event\":{\"type\":\"progress\",\"sequence\":1,\"phase\":\"model\"}}\n")).unwrap().unwrap();
        assert_eq!(legacy.summary(), "generating response");
        assert!(!legacy.show_in_hq());
    }

    #[tokio::test]
    async fn slow_output_coalesces_without_blocking_producers_and_keeps_terminal() {
        struct Blocked {
            entered: Option<std::sync::mpsc::Sender<()>>,
            release: std::sync::mpsc::Receiver<()>,
            bytes: Arc<Mutex<Vec<u8>>>,
        }

        impl Write for Blocked {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if let Some(entered) = self.entered.take() {
                    entered.send(()).unwrap();
                    self.release.recv().unwrap();
                }

                self.bytes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (output, done) = Output::spawn(Blocked {
            entered: Some(entered),
            release: blocked,
            bytes: bytes.clone(),
        });
        output.publish(Event::Ready);
        observed
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        for sequence in 0..10000 {
            output.publish(Event::Progress {
                sequence,
                phase: Phase::Model,
                detail: None,
            });
        }

        let notice = Event::Error {
            code: "input_queue_full".into(),
        };
        let rejection = Event::Error {
            code: "input_queue_full:input-1".into(),
        };
        output.publish(rejection.clone());
        output.publish(notice.clone());
        let mut failure = Event::Progress {
            sequence: 10000,
            phase: Phase::ModelFailed,
            detail: Some(ProgressDetail::ModelFailed {
                error: Some(ProviderErrorKind::Unsupported),
                why: None,
            }),
        };
        failure.explain(Some("The server says: no".into()));
        assert_eq!(failure.summary(), "model request failed: Unsupported");
        output.publish(failure.clone());
        let end = Event::Ended {
            reason: EndReason::Submitted,
            durable: true,
        };
        output.publish(end.clone());
        output.close();
        assert_eq!(
            output
                .0
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .latest,
            Some(end.clone())
        );
        release.send(()).unwrap();
        done.await.unwrap();
        let mut reader = Cursor::new(
            bytes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        );
        assert_eq!(read_event(&mut reader).unwrap(), Some(Event::Ready));
        assert_eq!(read_event(&mut reader).unwrap(), Some(rejection));
        assert_eq!(read_event(&mut reader).unwrap(), Some(notice));
        assert_eq!(read_event(&mut reader).unwrap(), Some(failure));
        assert_eq!(read_event(&mut reader).unwrap(), Some(end));
        assert_eq!(read_event(&mut reader).unwrap(), None);
    }
}
