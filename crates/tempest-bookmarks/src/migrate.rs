use crate::{
    AnchorState, Bookmark, BookmarkId, ListId, Mnemonic, Target,
    anchor::Context,
    store::{Entry, lock},
};
use serde::Deserialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct V1Snapshot {
    version: u32,
    root: PathBuf,
    next_id: u64,
    bookmarks: Vec<V1Entry>,
}

#[derive(Deserialize)]
struct V1Entry {
    id: BookmarkId,
    path: PathBuf,
    target: Target,
    mnemonic: Option<Mnemonic>,
    description: String,
    state: AnchorState,
    anchor: Option<Context>,
}

/// Called under the v2 lock. The v1 snapshot is read-only even on errors.
pub(super) fn load_v1(
    file: &Path,
    root: &Path,
    default_list: ListId,
) -> io::Result<Option<(u64, Vec<Entry>)>> {
    if !is_regular_file(file)? {
        return Ok(None);
    }
    let _lock = lock(file)?;
    // An older build could have quarantined the file while we waited for its lock.
    if !is_regular_file(file)? {
        return Ok(None);
    }
    let Ok(snapshot) = serde_json::from_slice::<V1Snapshot>(&fs::read(file)?) else {
        return Ok(None);
    };
    if snapshot.version != 1 || snapshot.root != root {
        return Ok(None);
    }

    let entries = snapshot
        .bookmarks
        .into_iter()
        .map(|entry| Entry {
            bookmark: Bookmark {
                id: entry.id,
                list: default_list,
                path: entry.path,
                target: entry.target,
                mnemonic: entry.mnemonic,
                description: entry.description,
                state: entry.state,
            },
            anchor: entry.anchor,
        })
        .collect();
    Ok(Some((snapshot.next_id, entries)))
}

fn is_regular_file(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
