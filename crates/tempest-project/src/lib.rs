//! Filesystem services that can run on a background executor.

mod atomic;
mod directory;
pub mod editorconfig;
pub mod jsonc;
pub mod watch;

pub use directory::{DirectoryEntry, DirectoryProfile, list_dir, list_dir_profiled};
mod index;
pub use index::{index_files, index_files_with_skipped};

mod file;

pub use file::{
    DocumentKey, FileState, OpenError, OpenedFile, SaveError, open_file, open_file_with_limit,
};
mod trust;
pub use trust::TrustStore;

/// Create a configuration file with the shared atomic writer, preserving existing files.
pub fn create_config_file(path: &std::path::Path, defaults: &[u8]) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic::write(path, defaults)
}
