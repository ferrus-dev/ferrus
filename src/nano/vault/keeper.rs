//! Ask the keeper of the key. It is a small program next to `ferrus` in a release, see `desktop/keeper`.

use super::mach::{self, Answer, Request};
use std::{
    ffi::CString,
    io::{self, BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
};

/// Start the keeper, and ask it. It may have to ask the user first.
pub fn ask(program: &Path, request: &Request) -> io::Result<Answer> {
    const NAME_BYTES: u64 = 128;

    let mut keeper = Command::new(program)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut name = String::new();
    if let Some(output) = keeper.stdout.take() {
        BufReader::new(output.take(NAME_BYTES)).read_line(&mut name)?;
    }

    let answer = CString::new(name.trim_end())
        .map_err(io::Error::other)
        .and_then(|name| mach::ask(&name, request));
    if answer.is_err() {
        // It may still wait for a question.
        let _ = keeper.kill();
    }
    let ended = keeper.wait_with_output()?;
    answer.map_err(|error| {
        let said = String::from_utf8_lossy(&ended.stderr);
        io::Error::other(format!("{error}. {}", said.trim()))
    })
}
