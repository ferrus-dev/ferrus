//! Run Git for its output: without its prompts, its locks, or the input of this process.

use anyhow::{Context, Result};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn command(root: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Whether Git succeeded, and what it printed.
pub(crate) fn run(root: &Path, arguments: &[&str], input: &[u8]) -> Result<(bool, Vec<u8>)> {
    let mut child = command(root, arguments)
        .stdin(Stdio::piped())
        .spawn()
        .context("Cannot run Git")?;
    let stdin = child.stdin.take();
    let output = std::thread::scope(|scope| {
        // Git answers while it reads, so one side must not wait for the other.
        scope.spawn(move || stdin.map(|mut stdin| stdin.write_all(input)));
        child.wait_with_output()
    })
    .context("Cannot run Git")?;
    Ok((output.status.success(), output.stdout))
}

/// What Git printed, when it succeeded.
pub(crate) fn output(root: &Path, arguments: &[&str]) -> Result<Vec<u8>> {
    let (succeeded, output) = run(root, arguments, &[])?;
    anyhow::ensure!(succeeded, "git {} failed", arguments.join(" "));
    Ok(output)
}

/// Up to `limit` bytes of what Git prints. It is stopped when it prints more.
#[cfg(feature = "bridge")]
pub(crate) fn beginning(root: &Path, arguments: &[&str], limit: usize) -> Result<Vec<u8>> {
    use std::io::Read;

    let mut child = command(root, arguments).spawn().context("Cannot run Git")?;
    let mut output = Vec::new();
    let read = match child.stdout.take() {
        Some(stdout) => stdout.take(limit as u64).read_to_end(&mut output),
        None => Ok(0),
    };
    let is_whole = read.is_ok() && output.len() < limit;
    if !is_whole {
        // It may have ended meanwhile.
        let _ = child.kill();
    }
    let status = child.wait().context("Cannot run Git")?;
    read.context("Cannot run Git")?;
    anyhow::ensure!(
        !is_whole || status.success(),
        "git {} failed",
        arguments.join(" ")
    );
    Ok(output)
}
