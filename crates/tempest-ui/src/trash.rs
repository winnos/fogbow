//! Bridge to the platform Trash without implementing deletion in the UI.
use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
pub(crate) fn move_to_trash(path: &Path) -> io::Result<Option<PathBuf>> {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFileManager, NSURL};
    use std::{
        ffi::{CStr, CString, OsStr},
        os::unix::ffi::OsStrExt,
        ptr::NonNull,
    };

    let is_dir = std::fs::symlink_metadata(path)?.is_dir();
    let path = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
    autoreleasepool(|_| {
        // SAFETY: path is a NUL-terminated filesystem representation valid through this call.
        let url = unsafe {
            NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
                NonNull::new(path.as_ptr().cast_mut()).expect("CString pointer"),
                is_dir,
                None,
            )
        };
        let mut destination = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut destination))
            .map_err(|error| io::Error::other(error.localizedDescription().to_string()))?;
        Ok(destination.map(|url| {
            // SAFETY: the URL holds its NUL-terminated file representation while alive.
            let path = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) };
            PathBuf::from(OsStr::from_bytes(path.to_bytes()))
        }))
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn move_to_trash(_: &Path) -> io::Result<Option<PathBuf>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "The macOS Trash is unavailable",
    ))
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "moves a temporary file to the real macOS Trash"]
fn move_to_trash_removes_the_item_and_reports_where_it_went() {
    let temp = tempfile::tempdir().unwrap();
    let name = format!(
        "tempest-trash-{}",
        temp.path().file_name().unwrap().to_string_lossy()
    );
    let item = temp.path().join(&name);
    std::fs::write(&item, "Tempest Trash test").unwrap();
    let destination = move_to_trash(&item).unwrap().expect("Trash destination");
    if let Err(error) = std::fs::remove_file(&destination) {
        eprintln!(
            "Could not clean up the test item at {}: {error}",
            destination.display()
        );
    }
    assert!(!item.exists());
    assert!(
        destination
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&name)
    );
}
