use crate::DocumentKey;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The caller supplies the per-user app-support directory. An unreadable or
/// corrupt list grants no trust; a Don't Trust answer is never stored here.
pub struct TrustStore {
    directory: PathBuf,
    folders: Vec<PathBuf>,
}
fn read_folders(directory: &Path) -> Vec<PathBuf> {
    fs::read(directory.join("trust.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<PathBuf>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.is_absolute())
        .collect()
}
impl TrustStore {
    pub fn load(directory: impl AsRef<Path>) -> Self {
        let directory = directory.as_ref().to_owned();
        let folders = read_folders(&directory);
        Self { directory, folders }
    }

    /// Location of the persisted approvals, for callers that need to reload them.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn is_trusted(&self, folder: impl AsRef<Path>) -> bool {
        // Compare the current canonical path with the spelling approved earlier.
        // A stored path becoming a symlink must not transfer its approval.
        DocumentKey::new(folder).is_ok_and(|key| {
            key.path().is_dir() && self.folders.iter().any(|path| path == key.path())
        })
    }

    pub fn trust(&mut self, folder: impl AsRef<Path>) -> io::Result<()> {
        let key = DocumentKey::new(folder)?;
        if !key.path().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Only folders can be trusted",
            ));
        }
        fs::create_dir_all(&self.directory)?;
        // Lock a stable sibling, since atomic publication replaces trust.json's inode.
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.directory.join("trust.lock"))?;
        lock.lock()?;
        let mut paths = read_folders(&self.directory);
        paths.push(key.path().to_owned());
        paths.sort();
        paths.dedup();
        let mut bytes = serde_json::to_vec_pretty(&paths)?;
        bytes.push(b'\n');
        crate::atomic::write(&self.directory.join("trust.json"), &bytes)?;
        // A failed write must not grant an in-memory approval either.
        self.folders = paths;
        Ok(())
    }
}
