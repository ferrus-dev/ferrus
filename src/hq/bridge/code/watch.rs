//! The files of the project that something else has changed: a task, Git, or another editor. Most
//! language servers wait to be told.

use crate::{hq::bridge::changes, lsp::Change};
use ferrus::bridge::Answer;
use std::{collections::HashMap, path::Path, path::PathBuf, sync::Arc, time::SystemTime};
use tokio::sync::Mutex;

/// When each file was written last, and how long it is.
type Files = HashMap<String, (Option<SystemTime>, u64)>;

#[derive(Clone, Default)]
pub(super) struct Watch(Arc<Mutex<Option<Files>>>);

impl Watch {
    /// What has changed since the last look. The first one only remembers the files.
    pub(super) async fn look(&self, root: PathBuf) -> Vec<(String, Change)> {
        let mut last = self.0.lock().await;
        let now = tokio::task::spawn_blocking(move || list(&root)).await;
        let Ok(Some(now)) = now else {
            return Vec::new();
        };
        let changes = match &*last {
            Some(last) => compare(last, &now),
            None => Vec::new(),
        };
        *last = Some(now);
        changes
    }
}

/// `None` without a repository: there is no list of the files.
fn list(root: &Path) -> Option<Files> {
    let Ok(Answer::Files { files, .. }) = changes::files(root) else {
        return None;
    };
    let files = files.into_iter().filter_map(|path| {
        let file = root.join(&path).symlink_metadata().ok()?;
        Some((path, (file.modified().ok(), file.len())))
    });
    Some(files.collect())
}

fn compare(last: &Files, now: &Files) -> Vec<(String, Change)> {
    let there = now.iter().filter_map(|(path, state)| match last.get(path) {
        None => Some((path.clone(), Change::Created)),
        Some(last) if last != state => Some((path.clone(), Change::Written)),
        Some(_) => None,
    });
    let gone = last.keys().filter(|path| !now.contains_key(*path));
    let gone = gone.map(|path| (path.clone(), Change::Deleted));
    let mut changes: Vec<_> = there.chain(gone).collect();
    changes.sort_by(|(a, _), (b, _)| a.cmp(b));
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_that_came_changed_or_went_are_found() {
        let files = |files: &[(&str, u64)]| -> Files {
            let files = files.iter();
            let time = Some(SystemTime::UNIX_EPOCH);
            files
                .map(|(path, size)| ((*path).into(), (time, *size)))
                .collect()
        };
        let last = files(&[("a", 1), ("b", 1), ("c", 1)]);
        let now = files(&[("b", 1), ("c", 2), ("d", 1)]);
        let expected = [
            ("a", Change::Deleted),
            ("c", Change::Written),
            ("d", Change::Created),
        ];
        let expected = expected.map(|(path, change)| (path.to_owned(), change));
        assert_eq!(compare(&last, &now), expected);
        assert!(compare(&now, &now).is_empty());
    }
}
