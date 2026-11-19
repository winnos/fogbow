use crate::DocumentKey;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The caller supplies the per-user app-support directory. An unreadable or
/// corrupt list grants no trust; a Don't Trust answer is never stored here.
pub struct TrustStore {
    directory: PathBuf,
    folders: Vec<DocumentKey>,
}
impl TrustStore {
    pub fn load(directory: impl AsRef<Path>) -> Self {
        let directory = directory.as_ref().to_owned();
        let folders = fs::read(directory.join("trust.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<PathBuf>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|path| path.is_absolute() && path.is_dir())
            .filter_map(|path| {
                let key = DocumentKey::new(&path).ok()?;
                // Stored paths were canonical at approval. Do not redirect a
                // saved approval if that path has since become a symlink.
                (key.path() == path).then_some(key)
            })
            .collect();
        Self { directory, folders }
    }

    pub fn is_trusted(&self, folder: impl AsRef<Path>) -> bool {
        DocumentKey::new(folder).is_ok_and(|key| self.folders.contains(&key))
    }

    pub fn trust(&mut self, folder: impl AsRef<Path>) -> io::Result<()> {
        let key = DocumentKey::new(folder)?;
        if !key.path().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Only folders can be trusted",
            ));
        }
        if self.folders.contains(&key) {
            return Ok(());
        }
        let mut paths: Vec<_> = self
            .folders
            .iter()
            .map(|key| key.path().to_owned())
            .collect();
        paths.push(key.path().to_owned());
        paths.sort();
        let mut bytes = serde_json::to_vec_pretty(&paths)?;
        bytes.push(b'\n');
        fs::create_dir_all(&self.directory)?;
        crate::atomic::write(&self.directory.join("trust.json"), &bytes)?;
        // A failed write must not grant an in-memory approval either.
        self.folders.push(key);
        Ok(())
    }
}
