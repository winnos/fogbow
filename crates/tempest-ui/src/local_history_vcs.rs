//! Local History hooks for serialized Git worktree operations.

use std::{collections::HashSet, error::Error, fs, path::Path};

use gpui::Context;
use tempest_git::{Cancel, Entry, Progress, Repository};
use tempest_history::{Capture, EventKind, ProjectHistory, Revision};

use crate::{foundation::Foundation, local_history::Recorder};

const MAX_FILES: usize = 500;
pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;

impl Foundation {
    pub(crate) fn git_mutation<T, E>(
        &mut self,
        operation: &'static str,
        cancellable: bool,
        job: impl FnOnce(&Repository, &mut dyn FnMut(Progress), &Cancel) -> Result<T, E>
        + Send
        + 'static,
        on_done: impl FnOnce(&mut Self, Result<T, E>, &mut Context<Self>) + Send + 'static,
    ) -> bool
    where
        T: Send + 'static,
        E: Error + Send + 'static,
    {
        let Some(recorder) = self.history_recorder() else {
            return self.git_write(operation, cancellable, job, on_done);
        };
        self.git_write(
            operation,
            cancellable,
            move |repo, progress, cancel| {
                let label = format!("Before {operation}");
                if let Err(error) = snapshot(repo, &recorder, &label) {
                    log::warn!("Could not record Local History ({label}): {error}");
                }
                job(repo, progress, cancel)
            },
            on_done,
        )
    }
}

pub(crate) fn snapshot(
    repo: &Repository,
    recorder: &Recorder,
    label: &str,
) -> Result<(), Box<dyn Error>> {
    let history = recorder.history();
    let mut entries = repo.status()?.entries;
    entries.sort_by_key(|entry| matches!(entry, Entry::Untracked { .. }));

    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let mut remaining = MAX_BYTES;
    let mut omitted = 0;
    for entry in entries {
        let path = match entry {
            Entry::Tracked { path, .. }
            | Entry::Conflicted { path, .. }
            | Entry::Untracked { path } => path,
        };
        let absolute = repo.worktree().join(&path);
        // A staged deletion can leave an untracked file at the same path.
        if !seen.insert(path) {
            continue;
        }
        let Ok(relative) = absolute.strip_prefix(history.root()) else {
            continue;
        };
        let Ok(metadata) = fs::symlink_metadata(&absolute) else {
            continue;
        };
        if !metadata.is_file() || !ProjectHistory::storable_len(metadata.len()) {
            continue;
        }
        if files.len() >= MAX_FILES || metadata.len() > remaining {
            omitted += 1;
            continue;
        }
        let Some(bytes) = recorder.read_before(&absolute) else {
            continue;
        };
        let len = bytes.len() as u64;
        if len > remaining {
            omitted += 1;
            continue;
        }
        remaining -= len;
        files.push((relative.to_owned(), bytes));
    }

    if !files.is_empty() {
        let captures: Vec<_> = files
            .iter()
            .map(|(path, bytes)| Capture::Content { path, bytes })
            .collect();
        history.record(EventKind::Vcs, Some(label), &captures)?;
    }
    if omitted != 0 {
        let label = format!("{label} ({omitted} files not stored)");
        history.record(EventKind::Label, Some(&label), &[])?;
    }
    Ok(())
}

pub(crate) fn expect_git_write(
    recorder: Option<&Recorder>,
    path: &Path,
    bytes: &[u8],
    before: Revision,
    label: &'static str,
) -> impl FnOnce() + use<> {
    let receipt = recorder.and_then(|recorder| {
        let history = recorder.history();
        let relative = path.strip_prefix(history.root()).ok()?.to_owned();
        let after = ProjectHistory::storable_len(bytes.len() as u64).then(|| bytes.to_vec());
        Some(recorder.on_publication(move |history, expected| {
            let path = relative.as_path();
            let mut captures = vec![Capture::Existing {
                path,
                id: before.id,
            }];
            if let Some(bytes) = &after {
                expected.expect(path, bytes);
                captures.push(Capture::Content { path, bytes });
            }
            if let Err(error) = history.record(EventKind::Vcs, Some(label), &captures) {
                log::warn!("Could not record Local History ({label}): {error}");
            }
        }))
    });
    move || {
        if let Some(receipt) = receipt {
            receipt.saved();
        }
    }
}
