//! A folder grants server permission only after loading or persisting approval.
use std::{io, path::PathBuf};
use tempest_project::TrustStore;

pub struct FolderTrust {
    store: TrustStore,
    folder: PathBuf,
    answer: Option<bool>,
}
impl FolderTrust {
    pub fn load(folder: PathBuf, directory: PathBuf) -> Self {
        let store = TrustStore::load(directory);
        let answer = store.is_trusted(&folder).then_some(true);
        Self {
            store,
            folder,
            answer,
        }
    }
    pub fn store(&self) -> &TrustStore {
        &self.store
    }
    pub fn answer(&self) -> Option<bool> {
        self.answer
    }
    pub(crate) fn answer_for(&self, folder: &std::path::Path) -> Option<bool> {
        self.answer.filter(|_| self.folder == folder)
    }
    pub fn dont_trust(&mut self) {
        self.answer = Some(false);
    }
    pub fn persist(mut self) -> (Self, io::Result<()>) {
        let result = self.store.trust(&self.folder);
        self.answer = Some(result.is_ok());
        (self, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dont_trust_answer_is_not_persisted() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Dự án thử");
        std::fs::create_dir(&folder).unwrap();
        let directory = temp.path().join("store");
        let mut trust = FolderTrust::load(folder.clone(), directory.clone());
        assert_eq!(trust.answer(), None);
        trust.dont_trust();
        assert_eq!(trust.answer(), Some(false));
        assert!(!directory.exists());
        assert_eq!(FolderTrust::load(folder, directory).answer(), None);
    }
    #[test]
    fn trust_answer_requires_successful_persistence() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("store");
        let trust = FolderTrust::load(temp.path().into(), directory.clone());
        let (trust, result) = trust.persist();
        result.unwrap();
        assert_eq!(trust.answer(), Some(true));
        assert_eq!(
            FolderTrust::load(temp.path().into(), directory).answer(),
            Some(true)
        );
        let blocked = temp.path().join("not-a-directory");
        std::fs::write(&blocked, "blocked").unwrap();
        let (trust, result) = FolderTrust::load(temp.path().into(), blocked).persist();
        assert!(result.is_err());
        assert_eq!(trust.answer(), Some(false));
    }
}
