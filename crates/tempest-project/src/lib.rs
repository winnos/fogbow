//! Filesystem services that can run on a background executor.

mod directory;

pub use directory::{DirectoryEntry, list_dir};
mod file;

pub use file::{
    DocumentKey, FileState, OpenError, OpenedFile, SaveError, open_file, open_file_with_limit,
};
