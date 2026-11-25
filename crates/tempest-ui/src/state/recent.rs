//! Session-only canonical file recency, independent of disk completion order.
use tempest_project::DocumentKey;

const LIMIT: usize = 100;
#[derive(Default)]
pub struct Recent {
    entries: Vec<(DocumentKey, u64)>,
}
impl Recent {
    pub fn record(&mut self, key: DocumentKey, activation: u64) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|(existing, _)| *existing == key)
        {
            entry.1 = entry.1.max(activation);
        } else {
            self.entries.push((key, activation));
        }
        self.entries
            .sort_by_key(|(_, activation)| std::cmp::Reverse(*activation));
        self.entries.truncate(LIMIT);
    }
    pub(crate) fn rekey(&mut self, mut map: impl FnMut(&DocumentKey) -> Option<DocumentKey>) {
        for (key, _) in &mut self.entries {
            if let Some(new) = map(key) {
                *key = new;
            }
        }
        let mut seen = std::collections::HashSet::new();
        self.entries.retain(|(key, _)| seen.insert(key.clone()));
    }

    pub(crate) fn forget(&mut self, path: &std::path::Path) {
        self.entries
            .retain(|(key, _)| !key.path().starts_with(path));
    }

    pub fn keys(&self) -> impl Iterator<Item = &DocumentKey> {
        self.entries.iter().map(|(key, _)| key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_is_unique_capped_and_uses_activation_order() {
        let temp = tempfile::tempdir().unwrap();
        let mut recent = Recent::default();
        let mut keys = Vec::new();
        for i in 0..=LIMIT {
            let path = temp.path().join(format!("{i}.ts"));
            std::fs::write(&path, "").unwrap();
            keys.push(DocumentKey::new(path).unwrap());
        }
        for (i, key) in keys.iter().enumerate().rev() {
            recent.record(key.clone(), i as u64);
        }
        assert_eq!(recent.keys().count(), LIMIT);
        assert_eq!(recent.keys().next(), keys.last());
        assert!(!recent.keys().any(|key| *key == keys[0]));
        recent.record(keys[1].clone(), LIMIT as u64 + 1);
        recent.record(keys[1].clone(), 1);
        assert_eq!(recent.keys().next(), Some(&keys[1]));
        assert_eq!(recent.keys().count(), LIMIT);
    }
}

#[cfg(test)]
mod document_tests {
    use super::*;
    use crate::state::documents::Documents;
    #[test]
    fn recent_lists_newest_first_and_keeps_closed_files() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a.ts");
        let b = temp.path().join("b.ts");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let mut docs = Documents::default();
        let first = docs.request_open(a.clone(), None).unwrap();
        let second = docs.request_open(b.clone(), None).unwrap();
        // Reads may finish in the opposite order from activation.
        docs.complete_open(second.id, Ok(tempest_project::open_file(&b).unwrap()));
        docs.complete_open(first.id, Ok(tempest_project::open_file(&a).unwrap()));
        let keys = [DocumentKey::new(&b).unwrap(), DocumentKey::new(&a).unwrap()];
        assert_eq!(docs.recent.keys().cloned().collect::<Vec<_>>(), keys);
        docs.switch(first.id);
        assert_eq!(docs.recent.keys().next(), Some(&keys[1]));
        assert!(docs.request_open(keys[1].path().to_owned(), None).is_none());
        assert_eq!(docs.recent.keys().count(), 2);
        docs.close(first.id);
        docs.close(second.id);
        assert!(docs.tabs.is_empty());
        assert_eq!(docs.recent.keys().cloned().collect::<Vec<_>>(), keys);
    }
    #[test]
    fn recent_alias_open_keeps_one_canonical_entry() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file.ts");
        let alias = temp.path().join("alias.ts");
        std::fs::write(&path, "export {};").unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        let key = DocumentKey::new(&path).unwrap();
        let mut docs = Documents::default();
        let first = docs.request_open(alias.clone(), None).unwrap();
        docs.complete_open(first.id, Ok(tempest_project::open_file(&alias).unwrap()));
        assert_eq!(
            docs.recent.keys().cloned().collect::<Vec<_>>(),
            [key.clone()]
        );
        let duplicate = docs.request_open(alias.clone(), None).unwrap();
        docs.complete_open(
            duplicate.id,
            Ok(tempest_project::open_file(&alias).unwrap()),
        );
        assert_eq!(docs.active, Some(first.id));
        assert_eq!(docs.tabs.len(), 1);
        assert_eq!(docs.recent.keys().cloned().collect::<Vec<_>>(), [key]);
    }
}
