//! Why a file tool refused a call. A refused patch says which line does not match, and what stands
//! there: a model that only learns that something is wrong guesses again.

use serde::Serialize;

/// How much of a line of the file is repeated.
const LINE_CHARS: usize = 200;
/// How many places of a text are named.
const PLACES: usize = 8;
/// How many places are compared to find the one that was meant.
const CANDIDATES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Code {
    InvalidPath,
    ProtectedPath,
    UnsafeFile,
    NotFound,
    Io,
    Binary,
    FileTooLarge,
    Conflict,
    InvalidPatch,
    OutputLimit,
    Interrupted,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Failure {
    pub code: Code,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_digest: Option<String>,
    /// Fixed guidance. It never quotes the arguments of the call.
    pub message: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mismatches: Vec<Mismatch>,
}

/// Where a patch and the file differ. The text is that of the file, not of the call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Mismatch {
    /// Which hunk of the file, from 1, if it has several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hunk: Option<usize>,
    /// The first line of the file that differs, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// What stands in that line, with its line ending.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    /// The lines where `old_text` does stand.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub old_text_at: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines_in_file: Option<usize>,
}

impl Failure {
    pub(super) fn new(code: Code, path: &str) -> Self {
        Self {
            code,
            path: path.chars().take(256).collect(),
            current_digest: None,
            mismatches: Vec::new(),
            message: match code {
                Code::Conflict => "Base changed; read_file again and rebuild exact hunks.",
                Code::InvalidPatch => {
                    "Use exact hunks that do not overlap, against the expected digest."
                }
                Code::NotFound => {
                    "Path or parent directory is missing; parents must already exist."
                }
                Code::ProtectedPath => {
                    "Git metadata and Ferrus runtime state are not file-tool targets."
                }
                Code::UnsafeFile => {
                    "Symlinks, reparse points, hardlinks, and non-regular files are unsupported."
                }
                Code::Binary => "Only UTF-8 text without NUL bytes is supported.",
                Code::FileTooLarge => "File exceeds the host's content limit.",
                Code::InvalidPath => {
                    "Use a portable relative path inside the authorized workspace."
                }
                Code::OutputLimit => "Narrow the request to fit the host's output limit.",
                Code::Interrupted => {
                    "Operation stopped at a bounded cancellation or deadline checkpoint."
                }
                Code::Io => {
                    "Filesystem operation failed; inspect the reported per-path state before retrying."
                }
            },
        }
    }

    pub(super) fn io(path: &str, error: std::io::Error) -> Self {
        Self::new(
            match error.kind() {
                std::io::ErrorKind::NotFound => Code::NotFound,
                std::io::ErrorKind::InvalidInput => Code::InvalidPath,
                std::io::ErrorKind::Unsupported => Code::UnsafeFile,
                _ => Code::Io,
            },
            path,
        )
    }

    /// A patch that cannot be applied, with guidance for this reason.
    pub(super) fn patch(path: &str, message: &'static str) -> Self {
        Self {
            message,
            ..Self::new(Code::InvalidPatch, path)
        }
    }

    pub(super) fn at(self, mismatch: Mismatch) -> Self {
        Self {
            mismatches: vec![mismatch],
            ..self
        }
    }

    /// Name the hunk that this is about.
    pub(super) fn of_hunk(mut self, number: usize) -> Self {
        if self.mismatches.is_empty() {
            self.mismatches.push(Mismatch::default());
        }

        for mismatch in &mut self.mismatches {
            mismatch.hunk = Some(number);
        }

        self
    }
}

/// One answer for all hunks of a file that do not fit.
pub(super) fn together(failures: Vec<Failure>) -> Option<Failure> {
    let is_one = failures.len() == 1;
    let mut failures = failures.into_iter();
    let mut first = failures.next()?;
    if !is_one {
        first.message = "These hunks do not fit the file as it is, so nothing was changed, also by the others. line is the first that differs, and found is what stands there: copy it exactly, with its indentation and line ending. old_text_at has the lines where old_text stands: one if start_line is wrong, several if it is not unique. A hunk without either was not found at all.";
        let others = failures.flat_map(|failure| failure.mismatches);
        first.mismatches.extend(others);
        first.mismatches.truncate(PLACES);
    }

    Some(first)
}

/// The text does not match the file from its line `start_line` on.
pub(super) fn lines(path: &str, before: &str, start_line: usize, old: &str) -> Failure {
    let lines: Vec<_> = before.split_inclusive('\n').collect();
    let from = start_line - 1;
    let same = old
        .split_inclusive('\n')
        .zip(lines.iter().skip(from))
        .take_while(|(old, line)| old == *line)
        .count();
    let old_text_at = whole_lines(before, old);
    let message = if old_text_at.is_empty() {
        "old_text does not match the file from start_line on. found is what stands in that line: copy it exactly, with its indentation and line ending. No files were changed."
    } else {
        "old_text does not stand at start_line, but at the lines in old_text_at. No files were changed."
    };
    Failure::patch(path, message).at(Mismatch {
        hunk: None,
        line: Some(from + same + 1),
        found: lines.get(from + same).map(|line| clip(line)),
        old_text_at,
        lines_in_file: (from + same >= lines.len()).then_some(lines.len()),
    })
}

/// `old_text` is nowhere in the file. The place that was meant is the one that has most of its lines.
pub(super) fn missing(path: &str, before: &str, old: &str) -> Failure {
    let lines: Vec<_> = before.split_inclusive('\n').collect();
    let wanted: Vec<_> = old.split_inclusive('\n').collect();
    let Some(place) = nearest(&lines, &wanted) else {
        return Failure::patch(
            path,
            "old_text was not found verbatim. Read the target again and copy an exact unique substring, including indentation and line endings.",
        );
    };

    let last = wanted.len() - 1;
    let same = wanted
        .iter()
        .zip(&lines[place..])
        .enumerate()
        .take_while(
            |(index, (wanted, line))| match (*index == 0, *index == last) {
                (true, true) => line.contains(**wanted),
                (true, false) => line.ends_with(**wanted),
                (false, true) => line.starts_with(**wanted),
                (false, false) => wanted == line,
            },
        )
        .count();
    Failure::patch(
        path,
        "old_text was not found verbatim. The nearest place differs from it first in the line named here, and found is what stands there: copy it exactly, with its indentation and line ending. No files were changed.",
    )
    .at(Mismatch {
        line: Some(place + same + 1),
        found: lines.get(place + same).map(|line| clip(line)),
        lines_in_file: (place + same >= lines.len()).then_some(lines.len()),
        ..Mismatch::default()
    })
}

pub(super) fn ambiguous(path: &str, before: &str, old: &str) -> Failure {
    let mut line = 1;
    let mut from = 0;
    let old_text_at = before
        .match_indices(old)
        .take(PLACES)
        .map(|(index, _)| {
            line += before[from..index].matches('\n').count();
            from = index;
            line
        })
        .collect();
    Failure::patch(
        path,
        "old_text occurs more than once, first in the lines in old_text_at. Include more surrounding text to select exactly one, or make it a hunk with start_line; no files were changed.",
    )
    .at(Mismatch {
        old_text_at,
        ..Mismatch::default()
    })
}

/// The lines from which the text stands in the file.
fn whole_lines(before: &str, old: &str) -> Vec<usize> {
    if old.is_empty() {
        return Vec::new();
    }

    let mut offset = 0;
    before
        .split_inclusive('\n')
        .enumerate()
        .filter_map(|(index, line)| {
            let is_here = before[offset..].starts_with(old);
            offset += line.len();
            is_here.then_some(index + 1)
        })
        .take(PLACES)
        .collect()
}

/// Where the text was probably meant to be: the line of the file for its first line.
fn nearest(lines: &[&str], wanted: &[&str]) -> Option<usize> {
    let is_near = |line: &str, wanted: &str| line.trim() == wanted.trim();
    // A line such as "}" stands everywhere and says nothing.
    for (index, anchor) in wanted.iter().enumerate().take(CANDIDATES) {
        let anchor = anchor.trim();
        if anchor.chars().count() < 4 {
            continue;
        }

        let best = lines
            .iter()
            .enumerate()
            .skip(index)
            .filter(|(_, line)| line.contains(anchor))
            .take(CANDIDATES)
            .map(|(line, _)| line - index)
            .map(|place| {
                let same = wanted
                    .iter()
                    .zip(&lines[place..])
                    .filter(|(wanted, line)| is_near(line, wanted))
                    .count();
                (same, std::cmp::Reverse(place))
            })
            .max();
        if let Some((_, std::cmp::Reverse(place))) = best {
            return Some(place);
        }
    }

    None
}

fn clip(line: &str) -> String {
    if line.chars().count() <= LINE_CHARS {
        return line.to_owned();
    }

    let mut text: String = line.chars().take(LINE_CHARS).collect();
    text.push_str("...");
    text
}

#[cfg(test)]
mod tests;
