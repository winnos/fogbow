//! Names and disk primitives for operations initiated by the Project tree.
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io,
    ops::Range,
    path::{Path, PathBuf},
};
use tempest_project::{DirectoryEntry, DocumentKey};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    NewFile,
    NewFolder,
    Rename,
}

pub(crate) const NAME_COLLISION: &str = "An item with this name already exists";

pub(crate) fn validate_name<'a>(
    text: &'a str,
    original: Option<&OsStr>,
    entries: &[DirectoryEntry],
    case_insensitive: bool,
) -> Result<Option<&'a str>, &'static str> {
    if original.is_some_and(|original| original.to_string_lossy() == text) {
        return Ok(None);
    }
    let name = text.trim();
    if name.is_empty() || matches!(name, "." | "..") {
        return Err("Enter a name");
    }
    if name.contains(['/', '\0']) {
        return Err("Names cannot contain a slash or NUL");
    }
    if name.len() > 255 {
        return Err("Names must be at most 255 bytes");
    }
    if original == Some(OsStr::new(name)) {
        return Ok(None);
    }
    let folded = case_insensitive.then(|| fold_name(name));
    if entries.iter().any(|entry| {
        entry.path.file_name().is_some_and(|existing| {
            Some(existing) != original
                && (existing == name
                    || folded.as_ref().is_some_and(|folded| {
                        existing
                            .to_str()
                            .is_some_and(|existing| fold_name(existing) == *folded)
                    }))
        })
    }) {
        return Err(NAME_COLLISION);
    }
    Ok(Some(name))
}

fn fold_name(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).nfc().collect()
}

pub(crate) fn stem_selection(name: &str) -> Range<usize> {
    0..Path::new(name).file_stem().map_or(name.len(), OsStr::len)
}

pub(crate) fn renamed_path(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let suffix = path.strip_prefix(old).ok()?;
    Some(if suffix.as_os_str().is_empty() {
        new.to_owned()
    } else {
        new.join(suffix)
    })
}

pub(crate) fn rekey(key: &DocumentKey, old: &Path, new: &Path) -> Option<DocumentKey> {
    DocumentKey::new(renamed_path(key.path(), old, new)?).ok()
}

pub(crate) fn create(path: &Path, directory: bool) -> io::Result<()> {
    if directory {
        fs::create_dir(path)
    } else {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map(drop)
    }
}

#[cfg(target_os = "macos")]
fn path_string(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}

pub(crate) fn case_insensitive(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    if let Ok(path) = path_string(path) {
        // SAFETY: path is a NUL-terminated string owned for the duration of the call.
        return unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) == 0 };
    }
    let _ = path;
    false
}

#[cfg(target_os = "macos")]
pub(crate) fn exclusive_rename(old: &Path, new: &Path) -> io::Result<()> {
    let old = path_string(old)?;
    let new = path_string(new)?;
    // SAFETY: both paths are NUL-terminated and live through the call.
    if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn exclusive_rename(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Exclusive rename is unavailable",
    ))
}

/// Encode the leaf separately so an absent destination keeps its requested spelling.
pub(crate) fn rename_uri(path: &Path) -> Result<String, tempest_lsp::rpc::Error> {
    use std::fmt::Write as _;
    use tempest_lsp::rpc::Error;

    let parent = path
        .parent()
        .ok_or_else(|| Error::Protocol("Missing rename parent".into()))?;
    let name = path
        .file_name()
        .ok_or_else(|| Error::Protocol("Missing rename name".into()))?;
    let mut uri = tempest_lsp::sync::path_to_uri(parent)?;
    if !uri.ends_with('/') {
        uri.push('/');
    }
    for &byte in name.as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    Ok(uri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_syntax_job_cannot_restore_the_parser_from_before_rename() {
        use crate::state::syntax::DocumentSyntax;
        use tempest_syntax::language_for_path;
        use tempest_text::Buffer;

        let buffer = Buffer::new("const view = <View />;");
        let mut syntax = DocumentSyntax::default();
        let typescript = language_for_path("view.ts").unwrap();
        let tsx = language_for_path("view.tsx").unwrap();
        let initial = syntax
            .request(typescript, buffer.snapshot(), 0, Vec::new())
            .unwrap();
        syntax.finish(initial.run(), 0);
        let old_parser = syntax.worker_lifetime();
        let pending = syntax
            .request(
                typescript,
                buffer.snapshot(),
                0,
                vec![0..buffer.len_bytes()],
            )
            .unwrap();

        // Renaming keeps the document version and installs syntax for the new path.
        syntax = DocumentSyntax::default();
        let fresh = syntax.request(tsx, buffer, 0, Vec::new()).unwrap();
        syntax.finish(fresh.run(), 0);
        let new_parser = syntax.worker_lifetime();
        assert_eq!(new_parser.strong_count(), 1);

        // Completion still resolves the same document ID, but the job no longer owns its syntax.
        assert!(!syntax.finish(pending.run(), 0));
        assert_eq!(
            old_parser.strong_count(),
            0,
            "the old TypeScript parser was installed in the renamed TSX document"
        );
        assert_eq!(new_parser.strong_count(), 1);
    }

    #[test]
    fn names_are_trimmed_and_reject_empty_dots_separators_nul_and_overlong() {
        for name in [" ", ".", "..", "a/b", "a\0b", &"é".repeat(128)] {
            assert!(validate_name(name, None, &[], false).is_err(), "{name:?}");
        }
        assert_eq!(
            validate_name("  new.ts ", None, &[], false),
            Ok(Some("new.ts"))
        );
        assert!(validate_name(&"a".repeat(255), None, &[], false).is_ok());
    }

    #[test]
    fn an_unchanged_name_cancels_and_a_case_only_change_is_a_rename() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("foo.ts"), "").unwrap();
        let entries = tempest_project::list_dir(temp.path()).unwrap();
        let original = Some(OsStr::new("foo.ts"));
        assert_eq!(validate_name("foo.ts", original, &entries, true), Ok(None));
        assert_eq!(
            validate_name(" foo.ts ", Some(OsStr::new(" foo.ts ")), &entries, true),
            Ok(None)
        );
        assert_eq!(
            validate_name("Foo.ts", original, &entries, true),
            Ok(Some("Foo.ts"))
        );
    }

    #[test]
    fn existing_names_fold_case_and_nfc_only_on_a_case_insensitive_volume() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("A\u{0308}.ts"), "").unwrap();
        let entries = tempest_project::list_dir(temp.path()).unwrap();
        for name in ["ä.ts", "Ä.ts"] {
            assert!(validate_name(name, None, &entries, true).is_err());
            assert_eq!(
                validate_name(name, None, &entries, false),
                Ok(Some(name)),
                "{entries:?}"
            );
        }
    }

    #[test]
    fn rename_preselects_the_stem() {
        for (name, stem) in [
            ("archive.tar.gz", "archive.tar"),
            (".gitignore", ".gitignore"),
            ("Makefile", "Makefile"),
        ] {
            assert_eq!(&name[stem_selection(name)], stem);
        }
    }

    #[test]
    fn a_folder_rename_maps_open_and_closed_keys_by_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir(&old).unwrap();
        let names = ["open.ts", "closed.ts"];
        let keys = names.map(|name| {
            let path = old.join(name);
            fs::write(&path, "").unwrap();
            DocumentKey::new(path).unwrap()
        });
        let old_key = DocumentKey::new(&old).unwrap();
        fs::rename(old, &new).unwrap();
        for (key, name) in keys.iter().zip(names) {
            assert_eq!(
                rekey(key, old_key.path(), &new),
                Some(DocumentKey::new(new.join(name)).unwrap())
            );
        }
        assert!(
            rekey(
                &DocumentKey::new(temp.path()).unwrap(),
                old_key.path(),
                &new
            )
            .is_none()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn case_only_rename_changes_the_spelling_on_disk() {
        let temp = tempfile::tempdir().unwrap();
        if !case_insensitive(temp.path()) {
            eprintln!("Case-only rename spike requires a case-insensitive volume");
            return;
        }
        for rename in [
            |old: &Path, new: &Path| fs::rename(old, new),
            exclusive_rename,
        ] {
            let old = temp.path().join("foo.ts");
            let new = temp.path().join("Foo.ts");
            fs::write(&old, "").unwrap();
            rename(&old, &new).unwrap();
            assert_eq!(
                fs::read_dir(temp.path())
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .file_name(),
                "Foo.ts"
            );
            assert!(fs::canonicalize(&new).unwrap().ends_with("Foo.ts"));
            assert!(DocumentKey::new(&new).unwrap().path().ends_with("Foo.ts"));
            fs::remove_file(new).unwrap();
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn exclusive_rename_refuses_an_existing_target() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old.ts");
        let new = temp.path().join("new.ts");
        fs::write(&old, "source").unwrap();
        fs::write(&new, "target").unwrap();
        assert_eq!(
            exclusive_rename(&old, &new).unwrap_err().raw_os_error(),
            Some(libc::EEXIST)
        );
        assert_eq!(fs::read_to_string(new).unwrap(), "target");
        assert_eq!(fs::read_to_string(old).unwrap(), "source");
    }

    #[test]
    fn create_refuses_an_existing_name() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("exists");
        fs::write(&path, "original").unwrap();
        for directory in [false, true] {
            assert_eq!(
                create(&path, directory).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        }
    }

    #[test]
    fn a_rename_uri_encodes_an_absent_leaf_without_changing_its_spelling() {
        let directory = tempfile::tempdir().unwrap();
        let from = tempest_lsp::sync::path_to_uri(directory.path()).unwrap();
        let target = directory.path().join("Tiếng #%.ts");
        assert!(!target.exists());
        assert_eq!(
            rename_uri(&target).unwrap(),
            format!("{from}/Ti%E1%BA%BFng%20%23%25.ts")
        );
    }
}

pub(crate) fn checked_project_item(root: Option<&Path>, path: &Path) -> io::Result<PathBuf> {
    let root = root.ok_or_else(|| io::Error::other("Project folder is unavailable"))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("The item has no parent folder"))?
        .canonicalize()?;
    if !parent.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The item's parent is outside the project folder",
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("The item has no name"))?;
    Ok(parent.join(name))
}
