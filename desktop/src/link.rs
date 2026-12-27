//! The connection to one `ferrus bridge` process.
//!
//! Closing the link closes the process's stdin, and the bridge then stops its agents and exits.

use crate::locate::{Ferrus, OUTDATED, is_outdated, last_line};
use anyhow::{Context, Result, bail};
use ferrus::bridge::{Answer, Command, EVENT_BYTES, Event, REQUEST_BYTES, Request, VERSION};
use futures::channel::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    oneshot,
};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Stdio},
    sync::mpsc,
};

const STDERR_BYTES: usize = 8 * 1024;

pub type Reply = Result<Answer, String>;

pub enum Incoming {
    Event(Box<Event>),
    /// The process ended. Nothing follows.
    Closed(String),
}

pub struct Link {
    requests: mpsc::Sender<Vec<u8>>,
    next_id: u64,
    waiting: HashMap<u64, oneshot::Sender<Reply>>,
}

impl Link {
    pub fn open(ferrus: &Ferrus, workspace: &Path) -> Result<(Self, UnboundedReceiver<Incoming>)> {
        let mut child = ferrus
            .command(workspace)
            .arg("bridge")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Cannot run {}", ferrus.program.display()))?;
        let (Some(mut input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            bail!("Cannot talk to ferrus");
        };
        let (requests, queue) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            // Ends, and closes stdin, when the link is dropped.
            for line in queue {
                if input.write_all(&line).and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
        });

        let errors = std::thread::spawn(move || tail(errors));
        let (sender, events) = unbounded();
        std::thread::spawn(move || {
            let problem = forward(BufReader::new(output), &sender);
            let _ = sender.unbounded_send(Incoming::Closed(farewell(child, problem, errors)));
        });
        Ok((
            Self {
                requests,
                next_id: 0,
                waiting: HashMap::new(),
            },
            events,
        ))
    }

    pub fn send(&mut self, command: Command) -> oneshot::Receiver<Reply> {
        let (sender, receiver) = oneshot::channel();
        self.next_id += 1;
        let request = Request {
            id: self.next_id,
            command,
        };
        match line_of(&request) {
            // A closed queue drops the sender, and the receiver reports it.
            Ok(line) => {
                if self.requests.send(line).is_ok() {
                    self.waiting.insert(self.next_id, sender);
                }
            }
            Err(problem) => {
                let _ = sender.send(Err(problem));
            }
        }
        receiver
    }

    pub fn settle(&mut self, id: u64, result: Reply) {
        if let Some(sender) = self.waiting.remove(&id) {
            let _ = sender.send(result);
        }
    }
}

/// The bridge takes a longer line for garbage, and ends.
fn line_of(request: &Request) -> Result<Vec<u8>, String> {
    let mut line = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    line.push(b'\n');
    if line.len() > REQUEST_BYTES {
        return Err("The text is too long for ferrus".into());
    }
    Ok(line)
}

/// Pass events on until the process stops writing or stops making sense.
fn forward(mut output: impl BufRead, events: &UnboundedSender<Incoming>) -> Option<String> {
    let mut greeted = false;
    loop {
        let mut line = Vec::new();
        let read = (&mut output)
            .take(EVENT_BYTES as u64)
            .read_until(b'\n', &mut line);
        match read {
            Ok(0) => return None,
            Ok(_) if line.last() == Some(&b'\n') => {}
            Ok(_) => return Some("ferrus sent an incomplete message".into()),
            Err(error) => return Some(format!("Cannot read from ferrus: {error}")),
        }

        let event = match serde_json::from_slice(&line) {
            Ok(event) => event,
            Err(_) if greeted => return Some("ferrus sent something unexpected".into()),
            Err(_) => return Some(OUTDATED.into()),
        };
        match &event {
            Event::Hello { protocol, .. } if *protocol == VERSION => greeted = true,
            Event::Hello { .. } => {
                return Some(
                    "This ferrus and the desktop application are different versions. Update both."
                        .into(),
                );
            }
            _ => {}
        }

        if events
            .unbounded_send(Incoming::Event(Box::new(event)))
            .is_err()
        {
            return None;
        }
    }
}

fn farewell(
    mut child: Child,
    problem: Option<String>,
    errors: std::thread::JoinHandle<String>,
) -> String {
    if let Some(problem) = problem {
        let _ = child.kill();
        let _ = child.wait();
        return problem;
    }

    let status = child.wait();
    let errors = errors.join().unwrap_or_default();
    if is_outdated(&errors) {
        return OUTDATED.into();
    }
    last_line(&errors).unwrap_or_else(|| match status {
        Ok(status) => format!("ferrus ended with {status}"),
        Err(error) => format!("ferrus ended: {error}"),
    })
}

/// The end of what a process writes, without letting it block on a full pipe.
fn tail(mut source: impl Read) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0; 4096];
    while let Ok(read @ 1..) = source.read(&mut buffer) {
        kept.extend_from_slice(&buffer[..read]);
        let excess = kept.len().saturating_sub(STDERR_BYTES);
        kept.drain(..excess);
    }

    String::from_utf8_lossy(&kept).into_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn hello(protocol: u32) -> String {
        let hello = Event::Hello {
            protocol,
            version: "1".into(),
            project_id: "p".into(),
            workspace: "/p".into(),
        };
        serde_json::to_string(&hello).unwrap() + "\n"
    }

    fn run(output: &str) -> (Option<String>, usize) {
        let (sender, mut events) = unbounded();
        let problem = forward(output.as_bytes(), &sender);
        let mut count = 0;
        while events.try_recv().is_ok() {
            count += 1;
        }
        (problem, count)
    }

    #[test]
    fn events_flow_until_the_end_of_a_matching_version() {
        let reply = r#"{"type":"reply","id":1,"result":{"Ok":{"type":"done"}}}"#;
        assert_eq!(run(&format!("{}{reply}\n", hello(VERSION))), (None, 2));

        let (problem, count) = run(&hello(VERSION + 1));
        assert!(problem.unwrap().contains("different versions"));
        assert_eq!(count, 0);
    }

    #[test]
    fn garbage_ends_the_connection() {
        assert_eq!(run("Usage: ferrus\n").0.as_deref(), Some(OUTDATED));
        let (problem, count) = run(&format!("{}oops\n", hello(VERSION)));
        assert!(problem.unwrap().contains("unexpected"));
        assert_eq!(count, 1);
        assert!(run("{\"type\"").0.unwrap().contains("incomplete"));
    }

    #[test]
    fn the_largest_file_can_be_saved_and_more_is_refused_here() {
        let save = |text: String| {
            let command = Command::SaveFile {
                path: "a".into(),
                text,
                digest: "0".repeat(64),
            };
            line_of(&Request { id: 1, command })
        };
        assert!(save("\u{1}".repeat(1024 * 1024)).is_ok());
        assert!(save("a".repeat(REQUEST_BYTES)).is_err());
    }

    #[test]
    fn only_the_end_of_the_errors_is_kept() {
        let text = format!("{}end", "x".repeat(3 * STDERR_BYTES));
        let kept = tail(text.as_bytes());
        assert_eq!(kept.len(), STDERR_BYTES);
        assert!(kept.ends_with("end"));
    }
}
