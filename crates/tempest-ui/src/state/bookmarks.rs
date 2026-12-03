use std::path::{Path, PathBuf};
use tempest_bookmarks::{Bookmark, BookmarkId, BookmarkStore, Target};
use tempest_text::{AppliedEdit, Buffer};

pub(crate) struct ClosedDocument {
    pub path: PathBuf,
    pub clean: Option<Buffer>,
    pub edits: Vec<AppliedEdit>,
}

pub(crate) type Positions = Vec<(BookmarkId, usize)>;

pub(crate) fn lines<'a>(
    store: &'a BookmarkStore,
    relative: &'a Path,
) -> impl Iterator<Item = &'a Bookmark> {
    store.bookmarks().iter().filter(move |bookmark| {
        bookmark.path == relative && matches!(bookmark.target, Target::Line(_))
    })
}
