//! Navigation owns no I/O: access policy and request freshness are plain state.
use super::documents::{DocumentId, Documents, OpenRequest};
use tempest_project::DocumentKey;
use tempest_text::SelectionSet;

#[derive(Clone)]
pub struct Request {
    epoch: u64,
    pub document: DocumentId,
    version: u64,
    selections: SelectionSet,
    pub generation: u64,
}
#[derive(Default)]
pub struct Navigation {
    epoch: u64,
}
impl Navigation {
    pub fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn request(&mut self, docs: &Documents, generation: u64) -> Option<Request> {
        let doc = docs.active()?;
        doc.buffer.as_ref()?;
        self.invalidate();
        Some(Request {
            epoch: self.epoch,
            document: doc.id,
            version: doc.version,
            selections: doc.selections.clone(),
            generation,
        })
    }
    pub fn current(&self, request: &Request, docs: &Documents, generation: Option<u64>) -> bool {
        self.epoch == request.epoch
            && generation == Some(request.generation)
            && docs.active().is_some_and(|doc| {
                doc.id == request.document
                    && doc.version == request.version
                    && doc.selections == request.selections
            })
    }
}
impl Documents {
    pub fn request_navigation(&mut self, key: &DocumentKey) -> Option<OpenRequest> {
        let reason = key
            .path()
            .components()
            .any(|component| component.as_os_str() == "node_modules")
            .then(|| "Read-only definition in node_modules".into());
        self.request_open(key.path().to_owned(), reason)
    }
}

#[cfg(test)]
mod tests;
