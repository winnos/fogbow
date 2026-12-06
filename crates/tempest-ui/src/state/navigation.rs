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
    pub(crate) web_origin: Option<super::completion::WebOrigin>,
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
            web_origin: None,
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
    edit_locations: Vec<Location>,
    edit_cursor: Option<usize>,
    recent: Vec<Recent>,
    recent_dirty: bool,
    observed: Option<Location>,
}
impl History {
    pub(crate) fn keys(&self) -> impl Iterator<Item = &DocumentKey> {
        self.locations
            .iter()
            .chain(&self.edit_locations)
            .chain(self.recent.iter().map(|entry| &entry.location))
            .chain(&self.observed)
            .map(|location| &location.key)
    }

    pub(crate) fn rekey(&mut self, mut map: impl FnMut(&DocumentKey) -> Option<DocumentKey>) {
        for location in self
            .locations
            .iter_mut()
            .chain(&mut self.edit_locations)
            .chain(self.recent.iter_mut().map(|entry| &mut entry.location))
            .chain(&mut self.observed)
        {
            if let Some(new) = map(&location.key) {
                location.key = new;
                self.recent_dirty = true;
            }
        }
    }

    pub(crate) fn forget(&mut self, path: &std::path::Path) {
        self.retain_locations(|location| !location.key.path().starts_with(path));
        self.edit_locations
            .retain(|location| !location.key.path().starts_with(path));
        self.edit_cursor = None;
        self.recent
            .retain(|entry| !entry.location.key.path().starts_with(path));
        if self
            .observed
            .as_ref()
            .is_some_and(|location| location.key.path().starts_with(path))
        {
            self.observed = None;
        }
    }

    fn retain_locations(&mut self, mut keep: impl FnMut(&Location) -> bool) {
        let mut index = 0;
        let mut before = 0;
        self.locations.retain(|location| {
            let keep = keep(location);
            before += usize::from(keep && index < self.cursor);
            index += 1;
            keep
        });
        self.cursor = before.min(self.locations.len().saturating_sub(1));
    }

    pub fn edited(
        &mut self,
        key: &DocumentKey,
        old: &std::ops::Range<usize>,
        new: &std::ops::Range<usize>,
    ) {
        for location in self
            .locations
            .iter_mut()
            .chain(self.edit_locations.iter_mut())
            .chain(self.recent.iter_mut().map(|entry| &mut entry.location))
            .chain(&mut self.observed)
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
        self.recent_dirty = true;
    }

    pub fn record_edit(&mut self, location: Location, buffer: &tempest_text::Buffer) {
        self.push_recent(location.clone(), true);
        if self.edit_locations.last().is_some_and(|last| {
            last.key == location.key
                && buffer
                    .byte_to_line(last.byte)
                    .abs_diff(buffer.byte_to_line(location.byte))
                    <= 5
        }) {
            *self.edit_locations.last_mut().unwrap() = location;
        } else {
            self.edit_locations.push(location);
            if self.edit_locations.len() > 50 {
                self.edit_locations.remove(0);
            }
        }
        self.edit_cursor = None;
    }
    fn edit_index(&self) -> Option<usize> {
        self.edit_cursor
            .map(|i| i.saturating_sub(1))
            .or_else(|| self.edit_locations.len().checked_sub(1))
    }
    pub fn edit_target(&self) -> Option<&Location> {
        self.edit_locations.get(self.edit_index()?)
    }
    pub fn visited_edit(&mut self) {
        self.edit_cursor = self.edit_index();
    }

    pub fn jumped(&mut self, origin: Location, target: Location) {
        self.push_recent(origin.clone(), false);
        self.record_visit(target.clone());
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
            if let Some(current) = current {
                self.push_recent(current.clone(), false);
                if self.locations[self.cursor].key == current.key {
                    self.locations[self.cursor] = current;
                }
            }
            self.cursor = index;
            self.record_visit(self.locations[index].clone());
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

pub const RECENT_VISITED: usize = 25;
pub const RECENT_CHANGED: usize = 25;

#[derive(Clone, Debug)]
pub struct Recent {
    pub location: Location,
    pub changed: bool,
}

impl History {
    pub fn recent(&self) -> &[Recent] {
        &self.recent
    }

    pub fn observe(&mut self, active: Option<Location>) {
        let previous = std::mem::replace(&mut self.observed, active);
        if previous.as_ref().map(|location| &location.key)
            == self.observed.as_ref().map(|location| &location.key)
        {
            return;
        }
        if let Some(previous) = previous {
            self.push_recent(previous, false);
        }
        // The newly active file may now have a buffer for line-based merging.
        self.recent_dirty = true;
    }

    pub(crate) fn record_visit(&mut self, location: Location) {
        // Explicit navigation already recorded the departure.
        self.observed = Some(location.clone());
        self.push_recent(location, false);
    }

    fn push_recent(&mut self, location: Location, changed: bool) {
        self.recent.push(Recent { location, changed });
        self.recent_dirty = true;
    }

    pub fn settle_recent(&mut self, line_of: impl Fn(&Location) -> Option<usize>) {
        if !std::mem::take(&mut self.recent_dirty) {
            return;
        }
        let mut merged: Vec<(Recent, Option<usize>)> = Vec::with_capacity(self.recent.len());
        for mut entry in self.recent.drain(..) {
            let line = line_of(&entry.location);
            merged.retain(|(older, older_line)| {
                let same_place = older.location.key == entry.location.key
                    && (older.location.byte == entry.location.byte
                        || line
                            .zip(*older_line)
                            .is_some_and(|(a, b)| a.abs_diff(b) <= 5));
                entry.changed |= same_place && older.changed;
                !same_place
            });
            merged.push((entry, line));
        }

        let mut remaining = [RECENT_VISITED, RECENT_CHANGED];
        self.recent
            .extend(merged.into_iter().rev().filter_map(|(entry, _)| {
                let count = &mut remaining[usize::from(entry.changed)];
                *count = count.checked_sub(1)?;
                Some(entry)
            }));
        self.recent.reverse();
    }

    pub fn remove_recent(
        &mut self,
        index: usize,
        same_place: impl Fn(&Location) -> bool,
    ) -> Option<Recent> {
        if index >= self.recent.len() {
            return None;
        }
        self.retain_locations(|location| !same_place(location));
        let previous_count = self.edit_locations.len();
        self.edit_locations.retain(|location| !same_place(location));
        if self.edit_locations.len() != previous_count {
            self.edit_cursor = None;
        }
        Some(self.recent.remove(index))
    }
}

#[cfg(test)]
mod tests;
