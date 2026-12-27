//! Apply the replacements of one file. All of them refer to the file as it was read, so their order
//! does not matter, and either all of them fit or nothing is written.

use super::{
    failure::{self, Mismatch},
    *,
};
use std::ops::Range;

pub(super) const MAX: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Hunk {
    /// With it, `old_text` is whole lines from this one on, counted from 1. Without it, `old_text`
    /// is any text that stands in the file exactly once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    pub old_text: String,
    pub new_text: String,
}

pub(super) fn apply(path: &str, before: &str, hunks: &[Hunk], limit: usize) -> Result<String> {
    if hunks.is_empty() || hunks.len() > MAX {
        return Err(Failure::patch(path, "An update takes 1 to 128 hunks."));
    }

    let mut places = Vec::with_capacity(hunks.len());
    let mut refused = Vec::new();
    for (index, hunk) in hunks.iter().enumerate() {
        match locate(path, before, hunk) {
            Ok(range) => places.push((range, index + 1, hunk.new_text.as_str())),
            Err(failure) if hunks.len() == 1 => return Err(failure),
            Err(failure) => refused.push(failure.of_hunk(index + 1)),
        }
    }
    // All that do not fit, so that the next call can correct them together.
    if let Some(failure) = failure::together(refused) {
        return Err(failure);
    }

    places.sort_by_key(|(range, ..)| (range.start, range.end));
    let mut size = before.len();
    let mut previous: Option<&Range<usize>> = None;
    for (range, number, new) in &places {
        if previous
            .is_some_and(|previous| range.start < previous.end || range.start == previous.start)
        {
            return Err(Failure::patch(
                path,
                "Two hunks change the same text: this one, and the one before it in the file. Put them into one. No files were changed.",
            )
            .at(Mismatch {
                line: Some(before[..range.start].matches('\n').count() + 1),
                ..Mismatch::default()
            })
            .of_hunk(*number));
        }

        size = size - range.len() + new.len();
        previous = Some(range);
    }
    if size > limit {
        return Err(Failure::new(Code::FileTooLarge, path));
    }

    let mut after = String::with_capacity(size);
    let mut consumed = 0;
    for (range, _, new) in places {
        after.push_str(&before[consumed..range.start]);
        after.push_str(new);
        consumed = range.end;
    }
    after.push_str(&before[consumed..]);
    Ok(after)
}

/// Where the hunk stands in the file.
fn locate(path: &str, before: &str, hunk: &Hunk) -> Result<Range<usize>> {
    let old = hunk.old_text.as_str();
    let start = match hunk.start_line {
        Some(line) => lines_from(path, before, line, hunk)?,
        None => once(path, before, old)?,
    };
    Ok(start..start + old.len())
}

fn once(path: &str, before: &str, old: &str) -> Result<usize> {
    let advance = old
        .chars()
        .next()
        .ok_or_else(|| {
            Failure::patch(
                path,
                "old_text must be nonempty. To insert, repeat the text beside the place, or give a hunk with start_line; use create for a new file.",
            )
        })?
        .len_utf8();
    let start = before
        .find(old)
        .ok_or_else(|| failure::missing(path, before, old))?;
    // Include overlapping matches and advance on a UTF-8 boundary.
    if before[start + advance..].contains(old) {
        return Err(failure::ambiguous(path, before, old));
    }

    Ok(start)
}

fn lines_from(path: &str, before: &str, line: usize, hunk: &Hunk) -> Result<usize> {
    let start = match line {
        0 => None,
        1 => Some(0),
        _ => before
            .match_indices('\n')
            .nth(line - 2)
            .map(|(index, _)| index + 1),
    };
    let start = start.ok_or_else(|| {
        Failure::patch(
            path,
            "start_line is not a line of the file. No files were changed.",
        )
        .at(Mismatch {
            lines_in_file: Some(before.lines().count()),
            ..Mismatch::default()
        })
    })?;
    if !before[start..].starts_with(&hunk.old_text) {
        return Err(failure::lines(path, before, line, &hunk.old_text));
    }

    if !are_whole_lines(&before[start + hunk.old_text.len()..], hunk) {
        return Err(Failure::patch(
            path,
            "With start_line, a hunk replaces whole lines: end old_text and new_text both with a line break, or both without it at the end of a line. No files were changed.",
        ));
    }

    Ok(start)
}

/// Whether the hunk ends where a line does. Models often leave out the last line break of both texts,
/// and then the one in the file stays.
fn are_whole_lines(rest: &str, hunk: &Hunk) -> bool {
    let (old, new) = (hunk.old_text.as_str(), hunk.new_text.as_str());
    let is_whole = |text: &str| text.is_empty() || text.ends_with('\n');
    let is_without_break = |text: &str| !text.is_empty() && !text.ends_with('\n');
    rest.is_empty()
        || is_whole(old) && is_whole(new)
        || is_without_break(old)
            && is_without_break(new)
            && (rest.starts_with('\n') || rest.starts_with("\r\n"))
}

#[cfg(test)]
mod tests;
