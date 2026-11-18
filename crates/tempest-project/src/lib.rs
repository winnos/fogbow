//! Filesystem services that can run on a background executor.

mod directory;

pub use directory::{DirectoryEntry, list_dir};
mod file;

pub use file::{DocumentKey, FileState, OpenedFile, SaveError, open_file};
