use std::{
    ops::{Range, RangeInclusive},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tempest_syntax::{
    TreeSnapshot,
    color::{Literal, scan},
};
use tempest_text::{AppliedTransaction, Buffer};

#[derive(Clone, Debug, Default)]
pub(crate) struct Swatches(Arc<Vec<Literal>>);

impl Swatches {
    pub(crate) fn scan(
        tree: &TreeSnapshot,
        buffer: &Buffer,
        language: &str,
        windows: &[Range<usize>],
    ) -> Self {
        let hits = windows
            .iter()
            .flat_map(|window| scan(tree, buffer, language, window.clone()))
            .collect();
        Self(Arc::new(hits))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn on_row(&self, bytes: RangeInclusive<usize>) -> &[Literal] {
        let start = self
            .0
            .partition_point(|item| item.range.start < *bytes.start());
        let count = self.0[start..].partition_point(|item| item.range.start <= *bytes.end());
        &self.0[start..start + count]
    }

    pub(crate) fn shifted(&self, record: &AppliedTransaction) -> Self {
        if record
            .edits
            .first()
            .zip(self.0.last())
            .is_none_or(|(edit, last)| edit.old_range.start >= last.range.end)
        {
            return self.clone();
        }
        Self(Arc::new(
            self.0
                .iter()
                .filter_map(|literal| {
                    let mut range = literal.range.clone();
                    for edit in &record.edits {
                        if edit.old_range.start >= range.end {
                            continue;
                        }
                        if edit.old_range.end > range.start {
                            return None;
                        }
                        let start = edit.new_range.end + (range.start - edit.old_range.end);
                        range = start..start + range.len();
                    }
                    Some(Literal {
                        range,
                        rgba: literal.rgba,
                    })
                })
                .collect(),
        ))
    }
}

pub(crate) fn stylesheet(language: &str) -> bool {
    matches!(language, "css" | "scss" | "less")
}

pub(crate) fn script(language: &str) -> bool {
    matches!(language, "typescript" | "tsx" | "javascript")
}

#[derive(Default)]
pub(crate) struct SwatchState {
    pub(crate) snapshot: Swatches,
    pending: Option<u64>,
    completed: Option<(u64, Vec<Range<usize>>)>,
}

pub(crate) struct ScanJob {
    id: u64,
    version: u64,
    windows: Vec<Range<usize>>,
    language: &'static str,
    tree: TreeSnapshot,
    buffer: Buffer,
}

pub(crate) struct ScanResult {
    id: u64,
    version: u64,
    windows: Vec<Range<usize>>,
    swatches: Swatches,
}

static NEXT_SCAN: AtomicU64 = AtomicU64::new(0);

impl SwatchState {
    pub(crate) fn settled(&self, language: &str, version: u64, windows: &[Range<usize>]) -> bool {
        (!stylesheet(language) && !script(language))
            || windows.is_empty()
            || self
                .completed
                .as_ref()
                .is_some_and(|(v, ranges)| *v == version && ranges == windows)
    }

    pub(crate) fn request(
        &mut self,
        language: &'static str,
        version: u64,
        windows: &[Range<usize>],
        tree: &TreeSnapshot,
        buffer: &Buffer,
    ) -> Option<ScanJob> {
        if !stylesheet(language)
            || self.pending.is_some()
            || self.settled(language, version, windows)
        {
            return None;
        }
        let id = NEXT_SCAN.fetch_add(1, Ordering::Relaxed);
        self.pending = Some(id);
        Some(ScanJob {
            id,
            version,
            windows: windows.to_vec(),
            language,
            tree: tree.clone(),
            buffer: buffer.snapshot(),
        })
    }

    pub(crate) fn finish(&mut self, result: ScanResult, version: u64) -> bool {
        if self.pending != Some(result.id) {
            return false;
        }
        self.pending = None;
        if result.version != version {
            return false;
        }
        // A window that moved while the scan was running can still have visible swatches.
        self.publish(result.version, result.windows, result.swatches)
    }

    pub(crate) fn publish(
        &mut self,
        version: u64,
        windows: Vec<Range<usize>>,
        swatches: Swatches,
    ) -> bool {
        let changed = self.snapshot.0 != swatches.0;
        self.completed = Some((version, windows));
        self.snapshot = swatches;
        changed
    }
}

impl ScanJob {
    pub(crate) fn run(self) -> ScanResult {
        let swatches = Swatches::scan(&self.tree, &self.buffer, self.language, &self.windows);
        ScanResult {
            id: self.id,
            version: self.version,
            windows: self.windows,
            swatches,
        }
    }
}
