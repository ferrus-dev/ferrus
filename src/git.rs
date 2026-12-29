//! Run Git for its output: without its prompts, its locks, or the input of this process.

use anyhow::{Context, Result};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// Whether Git succeeded, and what it printed.
pub(crate) fn run(root: &Path, arguments: &[&str], input: &[u8]) -> Result<(bool, Vec<u8>)> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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
