use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use tempest_lsp::lifecycle::ServerId;
use tempest_project::DocumentKey;

use super::documents::DocumentId;

pub(crate) const ESLINT_SERVER: ServerId = ServerId(u64::MAX);

const DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(crate) struct Scheduler {
    documents: HashMap<DocumentId, Document>,
    running: bool,
}

struct Document {
    key: DocumentKey,
    observed_version: u64,
    last_linted_version: Option<u64>,
    due: Option<Instant>,
    configured: bool,
    gated: bool,
}

impl Scheduler {
    pub(crate) fn retain(&mut self, keep: impl Fn(DocumentId, &DocumentKey) -> bool) {
        self.documents.retain(|&id, doc| keep(id, &doc.key));
    }

    pub(crate) fn observe(
        &mut self,
        id: DocumentId,
        key: &DocumentKey,
        version: u64,
        now: Instant,
    ) {
        let doc = self.documents.entry(id).or_insert_with(|| Document {
            key: key.clone(),
            observed_version: version,
            last_linted_version: None,
            due: Some(now),
            configured: false,
            gated: false,
        });
        if std::mem::take(&mut doc.gated) {
            doc.observed_version = version;
            doc.due = Some(now);
        } else if doc.observed_version != version {
            doc.observed_version = version;
            doc.due = (doc.last_linted_version != Some(version)).then_some(now + DEBOUNCE);
        }
    }

    pub(crate) fn gate(&mut self, id: DocumentId) {
        if let Some(doc) = self.documents.get_mut(&id) {
            doc.gated = true;
            doc.due = None;
        }
    }

    pub(crate) fn saved(&mut self, id: DocumentId, now: Instant) {
        if let Some(doc) = self.documents.get_mut(&id) {
            doc.due = Some(now);
        }
    }

    pub(crate) fn config_saved(&mut self, now: Instant) {
        for doc in self.documents.values_mut() {
            doc.due = Some(now);
        }
    }

    pub(crate) fn next(&self) -> Option<(Instant, DocumentId)> {
        if self.running {
            return None;
        }
        self.documents
            .iter()
            .filter_map(|(&id, doc)| Some((doc.due?, id)))
            .min()
    }

    pub(crate) fn start(&mut self, id: DocumentId) {
        self.running = true;
        self.documents.get_mut(&id).unwrap().due = None;
    }

    pub(crate) fn finish(
        &mut self,
        id: DocumentId,
        key: &DocumentKey,
        linted: Option<u64>,
        configured: bool,
    ) {
        self.running = false;
        if let Some(doc) = self.documents.get_mut(&id).filter(|doc| doc.key == *key) {
            doc.configured = configured;
            if linted.is_some() {
                doc.last_linted_version = linted;
            }
        }
    }

    pub(crate) fn configured(&self, id: DocumentId, key: &DocumentKey) -> bool {
        self.documents
            .get(&id)
            .is_some_and(|doc| doc.key == *key && doc.configured)
    }

    pub(crate) fn settled(&self, id: DocumentId, key: &DocumentKey, version: u64) -> bool {
        !self.running
            && self.documents.get(&id).is_some_and(|doc| {
                doc.key == *key && doc.last_linted_version == Some(version) && doc.due.is_none()
            })
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_lint_waits_for_the_current_request_and_latest_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        std::fs::write(&path, "").unwrap();
        let key = DocumentKey::new(path).unwrap();
        let mut scheduler = Scheduler::default();
        let start = Instant::now();
        let edit = start + Duration::from_millis(200);
        scheduler.observe(1, &key, 0, start);
        assert_eq!(scheduler.next(), Some((start, 1)));
        scheduler.start(1);
        scheduler.observe(1, &key, 1, start + Duration::from_millis(100));
        scheduler.observe(1, &key, 2, edit);
        assert!(scheduler.next().is_none());
        scheduler.finish(1, &key, None, true);
        assert_eq!(
            scheduler.next(),
            Some((edit + Duration::from_millis(400), 1))
        );
        scheduler.saved(1, edit);
        assert_eq!(scheduler.next(), Some((edit, 1)));
    }

    #[test]
    fn closing_a_document_while_it_lints_frees_the_slot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        std::fs::write(&path, "").unwrap();
        let key = DocumentKey::new(path).unwrap();
        let mut scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.observe(1, &key, 0, now);
        scheduler.observe(2, &key, 0, now);
        scheduler.start(1);
        scheduler.retain(|id, _| id != 1);
        scheduler.finish(1, &key, Some(0), true);
        assert!(!scheduler.is_running());
        assert!(!scheduler.configured(1, &key));
        assert_eq!(scheduler.next(), Some((now, 2)));
    }

    #[test]
    fn a_lint_of_the_current_version_is_not_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        std::fs::write(&path, "").unwrap();
        let key = DocumentKey::new(path).unwrap();
        let mut scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.observe(1, &key, 3, now);
        scheduler.start(1);
        scheduler.finish(1, &key, Some(3), true);
        scheduler.observe(1, &key, 3, now + Duration::from_secs(1));
        assert_eq!(scheduler.next(), None);
        assert!(scheduler.configured(1, &key));
    }
}
