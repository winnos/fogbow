use std::path::{Path, PathBuf};
use tempest_bookmarks::{BookmarkStore, NewBookmark, Target};
use tempfile::TempDir;

#[path = "bookmarks/anchor.rs"]
mod anchor;
#[path = "bookmarks/branch.rs"]
mod branch;
#[cfg(unix)]
#[path = "bookmarks/git_branch.rs"]
mod git_branch;
#[path = "bookmarks/lifecycle.rs"]
mod lifecycle;
#[path = "bookmarks/lists.rs"]
mod lists;
#[path = "bookmarks/migrate.rs"]
mod migrate;
#[path = "bookmarks/mnemonic.rs"]
mod mnemonic;
#[path = "bookmarks/move_path.rs"]
mod move_path;
#[path = "bookmarks/order.rs"]
mod order;
#[path = "bookmarks/store.rs"]
mod store;
#[cfg(unix)]
mod support;
#[path = "bookmarks/track.rs"]
mod track;
#[path = "bookmarks/views.rs"]
mod views;

struct Project {
    _directory: TempDir,
    support: PathBuf,
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        let support = directory.path().join("app-support");
        std::fs::create_dir(&root).unwrap();
        Self {
            _directory: directory,
            support,
            root,
        }
    }

    fn open(&self) -> BookmarkStore {
        BookmarkStore::open(&self.support, &self.root).unwrap()
    }

    fn store_file(&self) -> PathBuf {
        let mut files = self
            .support
            .join("bookmarks/v2")
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            });
        let file = files.next().unwrap();
        assert!(files.next().is_none());
        file
    }
}

fn line<'a>(path: &'a str, row: usize, text: &'a str) -> NewBookmark<'a> {
    NewBookmark {
        target: Target::Line(row),
        text: Some(text),
        ..file(path)
    }
}

fn file(path: &str) -> NewBookmark<'_> {
    NewBookmark {
        path: Path::new(path),
        target: Target::File,
        text: None,
        mnemonic: None,
        description: "",
        replace: false,
    }
}
