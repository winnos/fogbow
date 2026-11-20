//! Filesystem services that can run on a background executor.

mod atomic;
mod directory;
pub mod jsonc;

pub use directory::{DirectoryEntry, DirectoryProfile, list_dir, list_dir_profiled};
mod index;
pub use index::{index_files, index_files_with_skipped};

mod file;

pub use file::{
    DocumentKey, FileState, OpenError, OpenedFile, SaveError, open_file, open_file_with_limit,
};
mod trust;
pub use trust::TrustStore;
