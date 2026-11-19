//! Navigation owns no I/O: access policy and request freshness are plain state.
use super::documents::{DocumentId, Documents, OpenRequest};
use tempest_project::DocumentKey;
use tempest_text::SelectionSet;

#[derive(Clone)]
pub struct Request {
    cancelled: tokio::sync::watch::Receiver<()>,
    epoch: u64,
    origin: Option<(DocumentId, u64, SelectionSet)>,
    pub generation: u64,
}
impl Request {
    pub async fn cancelled(&self) {
        let mut receiver = self.cancelled.clone();
        let _ = receiver.changed().await;
    }
}
#[derive(Default)]
pub struct Navigation {
    cancel: Option<tokio::sync::watch::Sender<()>>,
    epoch: u64,
}
impl Navigation {
    pub fn invalidate(&mut self) {
        self.cancel.take();
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn request(&mut self, docs: &Documents, generation: u64) -> Option<Request> {
        docs.active()?.buffer.as_ref()?;
        Some(self.checkpoint(docs, generation))
    }
    pub fn checkpoint(&mut self, docs: &Documents, generation: u64) -> Request {
        self.invalidate();
        let (cancel, cancelled) = tokio::sync::watch::channel(());
        self.cancel = Some(cancel);
        Request {
            cancelled,
            epoch: self.epoch,
            generation,
            origin: docs
                .active()
                .map(|doc| (doc.id, doc.version, doc.selections.clone())),
        }
    }
    pub fn origin_current(&self, request: &Request, docs: &Documents) -> bool {
        self.epoch == request.epoch
            && match (&request.origin, docs.active()) {
                (Some((id, version, selections)), Some(doc)) => {
                    doc.id == *id && doc.version == *version && doc.selections == *selections
                }
                (None, None) => true,
                _ => false,
            }
    }
    pub fn current(&self, request: &Request, docs: &Documents, generation: Option<u64>) -> bool {
        self.origin_current(request, docs) && generation == Some(request.generation)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub key: DocumentKey,
    pub byte: usize,
}
impl Location {
    pub fn active(docs: &Documents) -> Option<Self> {
        let doc = docs.active()?;
        Some(Self {
            key: doc.key()?.clone(),
            byte: doc.selections.selections[0].head,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}
#[derive(Default)]
pub struct History {
    locations: Vec<Location>,
    cursor: usize,
}
impl History {
    pub fn edited(
        &mut self,
        key: &DocumentKey,
        old: &std::ops::Range<usize>,
        new: &std::ops::Range<usize>,
    ) {
        for location in self
            .locations
            .iter_mut()
            .filter(|location| &location.key == key)
        {
            location.byte = if location.byte < old.start {
                location.byte
            } else if location.byte >= old.end {
                new.end + (location.byte - old.end)
            } else {
                new.start
            };
        }
    }

    pub fn jumped(&mut self, origin: Location, target: Location) {
        if self.locations.is_empty() {
            self.locations.push(origin);
        } else {
            self.locations.truncate(self.cursor + 1);
            self.locations[self.cursor] = origin;
        }
        self.locations.push(target);
        self.cursor = self.locations.len() - 1;
    }
    fn index(&self, direction: Direction) -> Option<usize> {
        match direction {
            Direction::Back => self.cursor.checked_sub(1),
            Direction::Forward => self
                .cursor
                .checked_add(1)
                .filter(|&index| index < self.locations.len()),
        }
    }
    pub fn target(&self, direction: Direction) -> Option<&Location> {
        self.locations.get(self.index(direction)?)
    }
    pub fn moved(&mut self, direction: Direction, current: Option<Location>) {
        if let Some(index) = self.index(direction) {
            if let Some(current) = current
                && self.locations[self.cursor].key == current.key
            {
                self.locations[self.cursor] = current;
            }
            self.cursor = index;
        }
    }
}
impl Documents {
    pub fn activate_navigation(
        &mut self,
        key: &DocumentKey,
        opened: Option<tempest_project::OpenedFile>,
    ) -> Option<DocumentId> {
        if opened.is_none() && !self.tabs.iter().any(|doc| doc.key() == Some(key)) {
            return None;
        }
        self.request_navigation(key);
        if let Some(opened) = opened
            && let Some(id) = self.active
        {
            self.complete_open(id, Ok(opened));
        }
        self.active
            .filter(|&id| self.get(id).is_some_and(|doc| doc.buffer.is_some()))
    }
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
