//! Filesystem services that can run on a background executor.

pub mod atomic;
mod directory;
pub mod editorconfig;
mod ignore_matcher;
pub mod jsonc;
pub mod legacy;
pub mod migration;
mod project_key;
mod project_watch;
mod walk;
pub mod watch;

pub use directory::{DirectoryEntry, DirectoryProfile, list_dir, list_dir_profiled};
pub use ignore_matcher::IgnoreMatcher;
pub use project_key::{ProjectKeyError, path_key, project_key};
pub use project_watch::{ChangeKind, ProjectChange, ProjectEvent, ProjectWatcher};
pub use watch::WatchError;
mod index;
pub use index::{index_files, index_files_with_skipped};

mod paths;
pub use paths::{read_bounded, resolve_path};

mod file;
mod replace;
mod search;

pub use replace::{
    FileReplaceResult, FileSelection, ReplaceOutcome, ReplaceRequest, replace_in_files,
    replace_in_files_with_publish, replace_in_files_with_staged_bytes,
};
pub use search::{
    FileFingerprint, FileMatches, PROJECT_MATCH_LIMIT, SearchError, SearchMatch, SearchRequest,
    SearchSummary, search_project, search_project_with_overlay, search_project_with_skipped_paths,
    search_project_within,
};

pub use file::{
    DocumentKey, FileState, OpenError, OpenedFile, SaveError, open_file, open_file_with_limit,
};
mod trust;
pub use trust::TrustStore;

/// Stage a complete configuration and publish only if the destination is still missing.
pub fn create_config_file(path: &std::path::Path, defaults: &[u8]) -> std::io::Result<()> {
    create_config_file_before_publish(path, defaults, || {})
}

fn create_config_file_before_publish(
    path: &std::path::Path,
    defaults: &[u8],
    before_publish: impl FnOnce(),
) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    use std::io::Write;
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing parent directory"))?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(defaults)?;
    staged.as_file().sync_all()?;
    before_publish();
    match staged.persist_noclobber(path) {
        Ok(_) => std::fs::File::open(parent)?.sync_all(),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn config_creation_preserves_a_file_published_after_the_missing_check() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let user = b"{\"editor.fontSize\":18}";
        create_config_file_before_publish(&path, b"{}", || {
            assert!(!path.exists());
            std::fs::write(&path, user).unwrap();
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), user);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn config_creation_preserves_a_symlink_published_after_the_missing_check() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let target = directory.path().join("user.json");
        let user = b"{\"theme\":\"dark\"}";
        std::fs::write(&target, user).unwrap();
        create_config_file_before_publish(&path, b"{}", || {
            assert!(!path.exists());
            std::os::unix::fs::symlink(&target, &path).unwrap();
        })
        .unwrap();
        assert!(path.is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), user);
    }
}

/// Run the calling worker thread at utility quality of service on macOS.
pub fn set_current_thread_utility_qos() {
    #[cfg(target_os = "macos")]
    // SAFETY: the class and relative priority are valid for the calling thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// Run the calling thread at user-interactive quality of service on macOS.
pub fn set_current_thread_user_interactive_qos() {
    #[cfg(target_os = "macos")]
    // SAFETY: the class and relative priority are valid for the calling thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod qos_tests {
    #[test]
    fn worker_threads_run_at_utility_qos() {
        let class = std::thread::spawn(|| {
            super::set_current_thread_utility_qos();
            let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
            let mut relative = 0;
            // SAFETY: both out-pointers are valid for the current thread's query.
            let result = unsafe {
                libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
            };
            assert_eq!(result, 0);
            (class as u32, relative)
        })
        .join()
        .unwrap();
        assert_eq!(class, (libc::qos_class_t::QOS_CLASS_UTILITY as u32, 0));
    }

    #[test]
    fn calling_thread_runs_at_user_interactive_qos() {
        super::set_current_thread_user_interactive_qos();
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut relative = 0;
        // SAFETY: both out-pointers are valid for the current thread's query.
        let result = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
        };
        assert_eq!(result, 0);
        assert_eq!(
            (class as u32, relative),
            (libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE as u32, 0)
        );
    }
}

pub use index::visit_project_files;
