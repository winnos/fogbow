use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    mode: u32,
    modified: SystemTime,
    content: Content,
}

#[derive(Debug, PartialEq, Eq)]
enum Content {
    Directory,
    File(Vec<u8>),
    Link(PathBuf),
    Unreadable,
    Special,
}

pub fn snapshot(root: &Path) -> BTreeMap<PathBuf, Entry> {
    fn visit(root: &Path, path: &Path, entries: &mut BTreeMap<PathBuf, Entry>) {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if path == root && error.kind() == ErrorKind::NotFound => return,
            Err(error) => panic!("{}: {error}", path.display()),
        };
        let content = if metadata.is_dir() {
            match fs::read_dir(path) {
                Ok(children) => {
                    for child in children {
                        visit(root, &child.unwrap().path(), entries);
                    }
                    Content::Directory
                }
                Err(error) if error.kind() == ErrorKind::PermissionDenied => Content::Unreadable,
                Err(error) => panic!("{error}"),
            }
        } else if metadata.is_symlink() {
            Content::Link(fs::read_link(path).unwrap())
        } else if metadata.is_file() {
            match fs::read(path) {
                Ok(bytes) => Content::File(bytes),
                Err(error) if error.kind() == ErrorKind::PermissionDenied => Content::Unreadable,
                Err(error) => panic!("{error}"),
            }
        } else {
            Content::Special
        };
        entries.insert(
            path.strip_prefix(root).unwrap().to_owned(),
            Entry {
                mode: metadata.permissions().mode(),
                modified: metadata.modified().unwrap(),
                content,
            },
        );
    }

    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}
