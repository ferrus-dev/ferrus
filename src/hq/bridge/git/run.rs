//! Git for what can take long, asks a server, or starts programs of the user. It says how far it is,
//! and ends when it is told to.

use crate::{checks::runner::Family, git, nano::tools::Cancellation, platform};
use anyhow::{Context, Result};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    time::{Instant, sleep_until},
};

/// How long Git may tidy up after it was told to end.
const GRACE: Duration = Duration::from_secs(5);
/// Git is done, but something that it has started keeps the output open.
const REST: Duration = Duration::from_millis(300);
/// The end of what Git says, in bytes.
const SAID: usize = 8 * 1024;
/// How the lines begin that only say how far Git is.
const PROGRESS: [&str; 10] = [
    "Enumerating objects",
    "Counting objects",
    "Compressing objects",
    "Delta compression",
    "Writing objects",
    "Receiving objects",
    "Resolving deltas",
    "Unpacking objects",
    "Updating files",
    "Total ",
];

/// The user has stopped it.
#[derive(Debug, thiserror::Error)]
#[error("Git was stopped")]
pub(super) struct Stopped;

/// Git did not do it, and said why.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct Refusal(pub(super) String);

/// `tell` gets each line that says how far Git is.
pub(super) async fn run(
    root: &Path,
    arguments: &[&str],
    input: Vec<u8>,
    stop: &Cancellation,
    tell: impl Fn(&str),
) -> Result<()> {
    let mut command = git::command(root, arguments);
    command.stdin(Stdio::piped()).stderr(Stdio::piped());
    // Nobody could answer a question of `ssh` in the terminal that Ferrus was started from.
    platform::configure_silent_command(&mut command);
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .context("Cannot run Git")?;
    let family = Family::of(&child);
    if let Some(mut stdin) = child.stdin.take() {
        // Git may end without reading it.
        tokio::spawn(async move { stdin.write_all(&input).await });
    }

    let (mut output, mut errors) = (child.stdout.take(), child.stderr.take());
    let (mut one, mut two) = ([0; 4096], [0; 4096]);
    let mut talk = Talk::default();
    let (mut status, mut is_stopped, mut until) = (None, false, None);
    while status.is_none() || output.is_some() || errors.is_some() {
        let later = until.unwrap_or_else(Instant::now);
        tokio::select! {
            count = read(&mut output, &mut one) => talk.push(&one[..count]),
            count = read(&mut errors, &mut two) => {
                talk.push(&two[..count]);
                if let Some(line) = talk.progress.take() {
                    tell(&line);
                }
            }
            ended = child.wait(), if status.is_none() => {
                status = Some(ended.context("Cannot run Git")?);
                until = Some(Instant::now() + REST);
            }
            () = stop.cancelled(), if !is_stopped && status.is_none() => {
                is_stopped = true;
                until = Some(Instant::now() + GRACE);
                family.iter().for_each(Family::terminate);
            }
            () = sleep_until(later), if until.is_some() => {
                if status.is_some() {
                    break;
                }
                until = None;
                family.iter().for_each(Family::kill);
            }
        }
    }

    // It may have been done before it was told.
    let succeeded = status.is_some_and(|status| status.success());
    anyhow::ensure!(succeeded || !is_stopped, Stopped);
    anyhow::ensure!(succeeded, Refusal(talk.said()));
    Ok(())
}

async fn read(from: &mut Option<impl AsyncRead + Unpin>, buffer: &mut [u8]) -> usize {
    let Some(stream) = from else {
        return std::future::pending().await;
    };
    let count = stream.read(buffer).await.unwrap_or(0);
    if count == 0 {
        *from = None;
    }
    count
}

/// What Git says, line by line. A line that ends with a carriage return is written over by the next.
#[derive(Default)]
struct Talk {
    line: Vec<u8>,
    lines: Vec<String>,
    /// The last line that said how far Git is, until somebody was told.
    progress: Option<String>,
}

impl Talk {
    fn push(&mut self, bytes: &[u8]) {
        for byte in bytes {
            match byte {
                b'\n' | b'\r' => self.end(*byte == b'\n'),
                // An endless line has nothing to say.
                byte if self.line.len() < SAID => self.line.push(*byte),
                _ => {}
            }
        }
    }

    fn end(&mut self, is_kept: bool) {
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
        let own = line.strip_prefix("remote: ").unwrap_or(&line);
        if PROGRESS.iter().any(|begin| own.starts_with(begin)) {
            self.progress = Some(own.trim_end().to_owned());
        } else if is_kept {
            self.lines.push(without_credentials(line.trim_end()));
            // Hooks can say much. The reason comes at the end.
            let size = |lines: &[String]| lines.iter().map(|line| line.len() + 1).sum::<usize>();
            while self.lines.len() > 1 && size(&self.lines) > SAID {
                self.lines.remove(0);
            }
        }
    }

    fn said(mut self) -> String {
        self.end(true);
        self.lines.join("\n").trim().to_owned()
    }
}

/// Addresses of servers can have a password in them, and Git repeats them in its errors.
fn without_credentials(line: &str) -> String {
    let mut text = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("://") {
        let (before, address) = rest.split_at(at + 3);
        text.push_str(before);
        let end = address.find(|sign: char| sign == '/' || sign == '\'' || sign.is_whitespace());
        let host = &address[..end.unwrap_or(address.len())];
        rest = &address[host.rfind('@').map_or(0, |at| at + 1)..];
    }
    text + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_told_and_the_rest_is_said() {
        let mut talk = Talk::default();
        talk.push(b"remote: Counting objects:  50% (1/2)\rremote: Counting objects: 1");
        let progress = talk.progress.take();
        assert_eq!(progress.as_deref(), Some("Counting objects:  50% (1/2)"));
        talk.push(b"00% (2/2), done.\nTo server\n ! [rejected] main -> main\nerror: failed");
        assert!(talk.progress.is_some());
        assert_eq!(
            talk.said(),
            "To server\n ! [rejected] main -> main\nerror: failed"
        );

        let mut talk = Talk::default();
        for number in 0..5_000 {
            talk.push(format!("line {number}\n").as_bytes());
        }
        let said = talk.said();
        assert!(said.len() <= SAID && said.ends_with("\nline 4999"));
    }

    #[test]
    fn a_password_in_an_address_is_not_repeated() {
        let hidden = [
            (
                "fatal: unable to access 'https://ada:se@cret@example.invalid/a.git/': no",
                "fatal: unable to access 'https://example.invalid/a.git/': no",
            ),
            (
                "from https://token@a.invalid to ssh://git@b.invalid/x@y",
                "from https://a.invalid to ssh://b.invalid/x@y",
            ),
            ("nothing here: a@b", "nothing here: a@b"),
        ];
        for (line, shown) in hidden {
            assert_eq!(without_credentials(line), shown);
        }
    }
}
