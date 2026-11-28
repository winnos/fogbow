use super::plan::{Conflict, EditPlan, FilePlan, FsOp, apply_to_buffer};
use crate::state::diff_view::{self, HunkRows};
use tempest_diff::{Hunk, diff_lines};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    File(usize),
    Edit { file: usize, change: usize },
    Operation(usize),
    Conflict(usize),
}

pub struct PreviewDiff {
    pub hunks: Vec<Hunk>,
    pub rows: HunkRows,
}

pub struct Preview {
    plan: EditPlan,
    rows: Vec<Row>,
    included: Vec<Vec<bool>>,
    selected_count: Vec<usize>,
    diffs: Vec<Option<PreviewDiff>>,
    #[cfg(test)]
    pub(super) diff_count: usize,
    #[cfg(test)]
    pub(super) row_reads: std::cell::Cell<usize>,
}

impl Preview {
    pub fn new(plan: EditPlan) -> Self {
        let mut rows = Vec::new();
        let mut included = Vec::with_capacity(plan.files.len());
        let mut selected_count = Vec::with_capacity(plan.files.len());
        for (file, changes) in plan.files.iter().enumerate() {
            let count = changes.changes.len();
            rows.push(Row::File(file));
            rows.extend((0..count).map(|change| Row::Edit { file, change }));
            included.push(vec![true; count]);
            selected_count.push(count);
        }
        rows.extend((0..plan.ops.len()).map(Row::Operation));
        rows.extend((0..plan.conflicts.len()).map(Row::Conflict));
        let diffs = (0..plan.files.len()).map(|_| None).collect();
        Self {
            plan,
            rows,
            included,
            selected_count,
            diffs,
            #[cfg(test)]
            diff_count: 0,
            #[cfg(test)]
            row_reads: std::cell::Cell::new(0),
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(crate) fn baseline(&self) -> &EditPlan {
        &self.plan
    }

    pub(crate) fn refresh_snapshots(&mut self, refreshed: EditPlan) {
        // Snapshot refresh keeps source bytes, file order and edit ranges.
        self.plan = refreshed;
    }

    #[cfg(test)]
    pub(crate) fn diff_cached(&self, file: usize) -> bool {
        self.diffs[file].is_some()
    }

    pub fn row(&self, index: usize) -> Option<Row> {
        #[cfg(test)]
        self.row_reads.set(self.row_reads.get() + 1);
        self.rows.get(index).copied()
    }

    pub fn file(&self, index: usize) -> Option<&FilePlan> {
        self.plan.files.get(index)
    }

    pub fn operation(&self, index: usize) -> Option<&FsOp> {
        self.plan.ops.get(index)
    }

    pub fn conflict(&self, index: usize) -> Option<&Conflict> {
        self.plan.conflicts.get(index)
    }

    pub fn included(&self, row: Row) -> Option<bool> {
        match row {
            Row::File(file) => self.selected_count.get(file).map(|count| *count > 0),
            Row::Edit { file, change } => self.included.get(file)?.get(change).copied(),
            Row::Operation(_) | Row::Conflict(_) => None,
        }
    }

    pub(crate) fn file_has_exclusions(&self, file: usize) -> bool {
        self.selected_count[file] < self.included[file].len()
    }

    pub fn toggle(&mut self, index: usize) -> bool {
        let Some(row) = self.row(index) else {
            return false;
        };
        let file = match row {
            Row::File(file) => {
                let count = self.included[file].len();
                let include = self.selected_count[file] != count;
                self.included[file].fill(include);
                self.selected_count[file] = if include { count } else { 0 };
                file
            }
            Row::Edit { file, change } => {
                let include = &mut self.included[file][change];
                *include = !*include;
                if *include {
                    self.selected_count[file] += 1;
                } else {
                    self.selected_count[file] -= 1;
                }
                file
            }
            Row::Operation(_) | Row::Conflict(_) => return false,
        };
        self.diffs[file] = None;
        true
    }

    pub fn diff(&mut self, file: usize) -> Option<&PreviewDiff> {
        let diff = self.diffs.get_mut(file)?;
        if diff.is_none() {
            let plan = &self.plan.files[file];
            let mut after = plan.before.snapshot();
            apply_to_buffer(&mut after, self.changes(file)).ok()?;
            let hunks = diff_lines(
                plan.before.to_string().as_bytes(),
                after.to_string().as_bytes(),
            );
            let rows = diff_view::from_hunks(&hunks);
            self.diffs[file] = Some(PreviewDiff { hunks, rows });
            #[cfg(test)]
            {
                self.diff_count += 1;
            }
        }
        self.diffs[file].as_ref()
    }

    /// Return the selected plan after the caller has obtained explicit confirmation.
    pub fn confirm_resource_changes(&self) -> EditPlan {
        let mut plan = self.plan();
        plan.resource_confirmations.clear();
        plan
    }

    pub fn plan(&self) -> EditPlan {
        let mut plan = self.plan.clone();
        for (index, file) in plan.files.iter_mut().enumerate() {
            file.changes = self.changes(index);
            let mut flags = self.included[index].iter();
            file.annotations.retain(|_| *flags.next().unwrap());
            file.annotation = file.annotations.iter().find_map(Clone::clone);
        }
        plan.files.retain(|file| !file.changes.is_empty());
        plan
    }

    fn changes(&self, file: usize) -> Vec<tempest_text::Change> {
        self.plan.files[file]
            .changes
            .iter()
            .zip(&self.included[file])
            .filter(|(_, included)| **included)
            .map(|(change, _)| change.clone())
            .collect()
    }
}
