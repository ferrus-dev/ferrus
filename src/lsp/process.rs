//! The process of a language server, and the messages to and from it.

use super::{
    known::Server,
    wire::{self, Message},
};
use crate::platform::{self, HeadlessProcessGuard, ShutdownSignal};
use anyhow::{Context, Error, Result};
use serde_json::Value;
use std::{
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    process::Child,
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

/// Messages on their way. A server that takes no more of them is stuck.
const QUEUE: usize = 256;
const ERROR_BYTES: usize = 4 * 1024;
const REASON_CHARS: usize = 300;
/// For the server to end by itself.
const FAREWELL: Duration = Duration::from_millis(1500);

pub(super) struct Connection {
    child: Child,
    pid: u32,
    _job: HeadlessProcessGuard,
    input: Option<mpsc::Sender<Vec<u8>>>,
    messages: mpsc::Receiver<Result<Message>>,
    errors: JoinHandle<String>,
    last_id: u64,
}

impl Connection {
    pub(super) fn open(server: &Server, root: &Path) -> Result<Self> {
        let mut command = server.start(root).map_err(Error::msg)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // The server has children of its own, which end with it.
        platform::configure_headless_command(command.as_std_mut());
        let mut child = command
            .spawn()
            .with_context(|| format!("Cannot start {}", server.name))?;
        let pid = child.id().context("The server has no process")?;
        let _job = platform::attach_headless_process(pid)?;
        let mut stdin = child.stdin.take().context("The server has no input")?;
        let stdout = child.stdout.take().context("The server has no output")?;
        let mut stderr = child.stderr.take().context("The server has no errors")?;

        let (input, mut queue) = mpsc::channel::<Vec<u8>>(QUEUE);
        tokio::spawn(async move {
            // Ends, and closes the input of the server, when the connection does.
            while let Some(message) = queue.recv().await {
                if stdin.write_all(&message).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let (sender, messages) = mpsc::channel(QUEUE);
        tokio::spawn(async move {
            let mut output = BufReader::new(stdout);
            while let Some(message) = wire::read(&mut output).await.transpose() {
                let is_broken = message.is_err();
                if sender.send(message).await.is_err() || is_broken {
                    break;
                }
            }
        });
        let errors = tokio::spawn(async move {
            let mut kept = Vec::new();
            let mut buffer = [0; 1024];
            while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
                kept.extend_from_slice(&buffer[..read]);
                let excess = kept.len().saturating_sub(ERROR_BYTES);
                kept.drain(..excess);
            }
            String::from_utf8_lossy(&kept).into_owned()
        });
        Ok(Self {
            child,
            pid,
            _job,
            input: Some(input),
            messages,
            errors,
            last_id: 0,
        })
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.last_id += 1;
        self.send(wire::request(self.last_id, method, params))?;
        Ok(self.last_id)
    }

    pub(super) fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(wire::notification(method, params))
    }

    /// `None` for what we cannot do.
    pub(super) fn answer(&self, id: Value, result: Option<Value>) -> Result<()> {
        self.send(wire::answer(id, result))
    }

    fn send(&self, message: Vec<u8>) -> Result<()> {
        let input = self.input.as_ref().context("The server is closed")?;
        input
            .try_send(message)
            .ok()
            .context("The server does not take messages")
    }

    /// `None` when the server ended.
    pub(super) async fn next(&mut self) -> Option<Result<Message>> {
        self.messages.recv().await
    }

    /// Ask the server to end, and see to it that it did.
    pub(super) async fn close(mut self) {
        let end = async {
            let id = self.request("shutdown", Value::Null).ok()?;
            while let Some(Ok(message)) = self.next().await {
                if matches!(message, Message::Answer { id: answered, .. } if answered == id) {
                    break;
                }
            }
            self.notify("exit", Value::Null).ok()?;
            self.input = None;
            while self.next().await.is_some() {}
            Some(())
        };
        let _ = timeout(FAREWELL, end).await;
        self.finish().await;
    }

    /// How the server ended, and what it wrote last. That may be about something else.
    pub(super) async fn reason(mut self) -> String {
        let status = self.finish().await;
        let status = status.map_or("it still runs".into(), |status| status.to_string());
        let errors = timeout(FAREWELL, &mut self.errors).await;
        let errors = errors.ok().and_then(Result::ok).unwrap_or_default();
        let mut lines = errors.lines().rev().map(str::trim);
        let last = lines.find(|line| !line.is_empty());
        let last = last.map(|line| line.chars().take(REASON_CHARS).collect::<String>());
        last.map_or(status.clone(), |last| {
            format!("{status}. The last line of its log: {last}")
        })
    }

    async fn finish(&mut self) -> Option<ExitStatus> {
        // Before the server is waited for its number belongs to nobody else.
        self.stop();
        timeout(FAREWELL, self.child.wait()).await.ok()?.ok()
    }

    fn stop(&self) {
        if self.child.id().is_some() {
            #[cfg(unix)]
            platform::signal_process_group(self.pid, ShutdownSignal::Kill);
            // The job ends the children of the server with the connection.
            #[cfg(windows)]
            platform::signal_process(self.pid, ShutdownSignal::Kill);
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop();
    }
}
