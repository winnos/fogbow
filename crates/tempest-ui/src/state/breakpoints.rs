//! Workspace line breakpoints in buffer coordinates.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use tempest_dap::protocol::SourceBreakpoint;
use tempest_text::AppliedTransaction;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct BreakpointId(u64);

static NEXT_BREAKPOINT_ID: AtomicU64 = AtomicU64::new(0);
static NEXT_BREAKPOINT_REVISION: AtomicU64 = AtomicU64::new(1);

// Open rows, parked rows, and adapter replies share an ordering. Consumers can
// combine the revisions by taking the newest one.
pub(super) fn next_revision() -> u64 {
    NEXT_BREAKPOINT_REVISION.fetch_add(1, Ordering::Relaxed)
}

pub(crate) type BreakpointRows = Vec<(u32, BreakpointId)>;
pub(crate) type BreakpointRequests = Vec<(SourceBreakpoint, BreakpointId)>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Options {
    pub condition: Option<String>,
    pub hit_condition: Option<String>,
    pub log_message: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BreakpointKind {
    Line,
    Conditional,
    Logpoint,
}

impl Options {
    pub fn kind(&self) -> BreakpointKind {
        if nonempty(&self.log_message).is_some() {
            BreakpointKind::Logpoint
        } else if nonempty(&self.condition).is_some() || nonempty(&self.hit_condition).is_some() {
            BreakpointKind::Conditional
        } else {
            BreakpointKind::Line
        }
    }
}

fn nonempty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|value| !value.is_empty())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineBreakpoint {
    pub row: usize,
    pub enabled: bool,
    pub options: Options,
    pub(crate) id: BreakpointId,
}

#[derive(Clone, Default)]
pub struct Lines {
    rows: Vec<LineBreakpoint>,
    revision: u64,
}

impl Lines {
    fn index(&self, row: usize) -> Result<usize, usize> {
        self.rows.binary_search_by_key(&row, |line| line.row)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn toggle(&mut self, row: usize) {
        self.toggle_with_options(row, Options::default());
    }

    pub(crate) fn toggle_with_options(&mut self, row: usize, options: Options) {
        match self.index(row) {
            Ok(index) => {
                self.rows.remove(index);
            }
            Err(index) => self.rows.insert(
                index,
                LineBreakpoint {
                    row,
                    enabled: true,
                    options,
                    id: BreakpointId(NEXT_BREAKPOINT_ID.fetch_add(1, Ordering::Relaxed)),
                },
            ),
        }
        self.revision = next_revision();
    }

    pub fn toggle_enabled(&mut self, row: usize) {
        if let Ok(index) = self.index(row) {
            self.rows[index].enabled = !self.rows[index].enabled;
            self.revision = next_revision();
        }
    }

    pub fn set_options(&mut self, row: usize, options: Options) {
        if let Ok(index) = self.index(row)
            && self.rows[index].options != options
        {
            self.rows[index].options = options;
            self.revision = next_revision();
        }
    }

    pub fn requests(&self) -> impl Iterator<Item = SourceBreakpoint> + '_ {
        self.enabled_requests().map(|(request, _)| request)
    }

    pub(crate) fn enabled_requests(
        &self,
    ) -> impl Iterator<Item = (SourceBreakpoint, BreakpointId)> + '_ {
        self.enabled_rows().map(|(line, breakpoint)| {
            let options = &breakpoint.options;
            (
                SourceBreakpoint {
                    line,
                    condition: nonempty(&options.condition).map(str::to_owned),
                    hit_condition: nonempty(&options.hit_condition).map(str::to_owned),
                    log_message: nonempty(&options.log_message).map(str::to_owned),
                },
                breakpoint.id,
            )
        })
    }

    pub fn at(&self, row: usize) -> Option<&LineBreakpoint> {
        self.index(row).ok().map(|index| &self.rows[index])
    }

    pub fn rows(&self) -> &[LineBreakpoint] {
        &self.rows
    }

    pub fn clamp(&mut self, line_count: usize) {
        let retained = self.rows.partition_point(|line| line.row < line_count);
        if retained != self.rows.len() {
            self.rows.truncate(retained);
            self.revision = next_revision();
        }
    }

    pub fn enabled_lines(&self) -> Vec<u32> {
        self.enabled().map(|(line, _)| line).collect()
    }

    pub(crate) fn enabled(&self) -> impl Iterator<Item = (u32, BreakpointId)> + '_ {
        self.enabled_rows()
            .map(|(line, breakpoint)| (line, breakpoint.id))
    }

    fn enabled_rows(&self) -> impl Iterator<Item = (u32, &LineBreakpoint)> {
        self.rows
            .iter()
            .filter(|line| line.enabled)
            .filter_map(|line| Some((u32::try_from(line.row).ok()?.checked_add(1)?, line)))
    }

    pub fn edited(&mut self, records: &[AppliedTransaction]) {
        if self.rows.is_empty() {
            return;
        }
        let mut changed = false;
        for edit in records.iter().flat_map(|record| &record.edits) {
            let start = edit.start_position;
            let old_end = edit.old_end_position.row;
            let new_end = edit.new_end_position.row;
            if start.row == old_end && start.row == new_end {
                continue;
            }
            let first = self.rows.partition_point(|line| line.row < start.row);
            if old_end > start.row {
                let whole_start = start.row + usize::from(start.column != 0);
                let first_removed = self.rows.partition_point(|line| line.row < whole_start);
                let past_removed = self.rows.partition_point(|line| line.row < old_end);
                changed |= first_removed != past_removed;
                self.rows.drain(first_removed..past_removed);
            }
            for line in &mut self.rows[first..] {
                if line.row >= old_end && (line.row > start.row || start.column == 0) {
                    let row = new_end + (line.row - old_end);
                    changed |= row != line.row;
                    line.row = row;
                }
            }
            // Joining lines can bring two breakpoints onto the same row.
            self.rows.dedup_by_key(|line| line.row);
        }
        if changed {
            self.revision = next_revision();
        }
    }
}

#[derive(Default)]
pub struct Breakpoints {
    by_path: BTreeMap<PathBuf, Lines>,
    revision: u64,
}

impl Breakpoints {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn park(&mut self, path: PathBuf, lines: Lines) {
        if !lines.rows().is_empty() {
            self.by_path.insert(path, lines);
            self.revision = next_revision();
        } else if self.by_path.remove(&path).is_some() {
            self.revision = next_revision();
        }
    }

    pub fn adopt(&mut self, path: &Path) -> Lines {
        let lines = self.by_path.remove(path);
        if lines.is_some() {
            self.revision = next_revision();
        }
        lines.unwrap_or_default()
    }

    pub fn parked(&self) -> impl Iterator<Item = (&Path, &Lines)> {
        self.by_path
            .iter()
            .map(|(path, lines)| (path.as_path(), lines))
    }

    pub(crate) fn forget(&mut self, removed: &Path) {
        self.by_path.retain(|path, _| !path.starts_with(removed));
        // The file operation can also discard rows owned by open documents.
        self.revision = next_revision();
    }

    pub(crate) fn rekey(&mut self, old: &Path, new: &Path) {
        let moved: Vec<_> = self
            .by_path
            .keys()
            .filter_map(|path| {
                let target = super::file_ops::renamed_path(path, old, new)?;
                Some((path.clone(), target))
            })
            .collect();
        for (path, target) in moved {
            let lines = self.adopt(&path);
            self.park(target, lines);
        }
        // Open documents change their source path in the same operation.
        self.revision = next_revision();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BreakpointLook {
    Solid,
    Ring,
    Muted,
}

pub fn breakpoint_look(enabled: bool, verified: Option<bool>) -> BreakpointLook {
    match (enabled, verified) {
        (false, _) => BreakpointLook::Muted,
        (true, Some(false)) => BreakpointLook::Ring,
        (true, _) => BreakpointLook::Solid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::documents::{DocumentEdit, Documents};
    use std::time::Duration;
    use tempest_text::{Buffer, Change, EditKind, SelectionSet, Transaction};

    fn lines(rows: &[usize]) -> Lines {
        let mut lines = Lines::default();
        for &row in rows {
            lines.toggle(row);
        }
        lines
    }

    fn edited_rows(range: std::ops::Range<usize>, text: &str, rows: &[usize]) -> Vec<u32> {
        let mut buffer = Buffer::new("alpha\nbeta\ngamma\ndelta\n");
        let mut selections = SelectionSet::caret(0);
        let tx = Transaction::new(
            vec![Change::new(range, text)],
            selections.clone(),
            selections.clone(),
        );
        let record = tx.apply(&mut buffer, &mut selections).unwrap();
        let mut lines = lines(rows);
        lines.edited(&[record]);
        lines.enabled_lines()
    }

    #[test]
    fn toggle_adds_and_removes_a_row_in_order() {
        let mut lines = lines(&[4, 0, 2]);
        assert_eq!(lines.enabled_lines(), [1, 3, 5]);
        lines.toggle(2);
        assert_eq!(lines.enabled_lines(), [1, 5]);
        assert_eq!(lines.at(2), None);
    }

    #[test]
    fn toggle_enabled_keeps_the_row() {
        let mut lines = lines(&[2]);
        lines.toggle_enabled(2);
        lines.toggle_enabled(8);
        assert_eq!(
            lines
                .rows()
                .iter()
                .map(|line| (line.row, line.enabled))
                .collect::<Vec<_>>(),
            [(2, false)]
        );
        lines.toggle_enabled(2);
        assert!(lines.at(2).unwrap().enabled);
    }

    #[test]
    fn an_insert_above_shifts_rows_down() {
        assert_eq!(edited_rows(6..6, "new\n", &[0, 1, 2]), [1, 3, 4]);
    }

    #[test]
    fn a_delete_above_shifts_rows_up() {
        assert_eq!(edited_rows(0..6, "", &[1, 2]), [1, 2]);
    }

    #[test]
    fn deleting_the_whole_line_removes_its_breakpoint() {
        assert_eq!(edited_rows(6..11, "", &[0, 1, 2]), [1, 2]);
    }

    #[test]
    fn an_edit_inside_the_line_keeps_it() {
        assert_eq!(edited_rows(7..8, "n", &[1]), [2]);
        assert_eq!(edited_rows(7..7, "\n", &[1, 2]), [2, 4]);
    }

    #[test]
    fn joining_lines_keeps_at_most_one_breakpoint_on_the_joined_line() {
        assert_eq!(edited_rows(5..6, "", &[0, 1, 2]), [1, 2]);
    }

    #[test]
    fn undo_and_redo_of_an_insert_above_restore_the_row() {
        let mut docs = Documents::default();
        let id = docs.request_open("main.js".into(), None).unwrap().id;
        let doc = docs.get_mut(id).unwrap();
        doc.buffer = Some(Buffer::new("alpha\nbeta\n"));
        doc.breakpoints.toggle(1);
        let tx = Transaction::new(
            vec![Change::new(0..0, "new\n")],
            doc.selections.clone(),
            doc.selections.clone(),
        );
        doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
        assert_eq!(doc.breakpoints.enabled_lines(), [3]);
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.breakpoints.enabled_lines(), [2]);
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.breakpoints.enabled_lines(), [3]);
    }

    #[test]
    fn a_reload_drops_rows_past_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.js");
        let mut docs = Documents::default();
        let id = docs.request_open(path.clone(), None).unwrap().id;
        std::fs::write(&path, "alpha\nbeta\ngamma").unwrap();
        docs.complete_open(
            id,
            tempest_project::open_file(&path).map_err(|e| e.to_string()),
        );
        docs.get_mut(id).unwrap().breakpoints = lines(&[0, 1, 2]);
        std::fs::write(&path, "changed\nsecond").unwrap();
        let opened = tempest_project::open_file(&path).unwrap();
        docs.complete_reload(id, 0, opened).unwrap();
        assert_eq!(docs.get(id).unwrap().breakpoints.enabled_lines(), [1, 2]);
    }

    #[test]
    fn enabled_lines_skip_disabled_rows_and_are_one_based() {
        let mut lines = lines(&[5, 0, 2]);
        lines.toggle_enabled(2);
        assert_eq!(lines.enabled_lines(), [1, 6]);
    }

    #[test]
    fn park_and_adopt_round_trip_by_path() {
        let mut workspace = Breakpoints::default();
        let path = Path::new("/workspace/main.js");
        let mut lines = lines(&[1, 2]);
        lines.toggle_enabled(2);
        workspace.park(path.to_owned(), lines);
        let (parked_path, parked_lines) = workspace.parked().next().unwrap();
        assert_eq!(parked_path, path);
        assert_eq!(parked_lines.enabled_lines(), [2]);
        assert!(
            workspace
                .adopt(Path::new("/elsewhere/main.js"))
                .rows()
                .is_empty()
        );
        let adopted = workspace.adopt(path);
        assert_eq!(adopted.enabled_lines(), [2]);
        assert!(!adopted.at(2).unwrap().enabled);
        assert_eq!(workspace.parked().count(), 0);
    }

    #[test]
    fn the_four_looks_follow_enabled_and_verified() {
        assert_eq!(breakpoint_look(true, None), BreakpointLook::Solid);
        assert_eq!(breakpoint_look(true, Some(false)), BreakpointLook::Ring);
        assert_eq!(breakpoint_look(true, Some(true)), BreakpointLook::Solid);
        for verified in [None, Some(false), Some(true)] {
            assert_eq!(breakpoint_look(false, verified), BreakpointLook::Muted);
        }
    }

    fn undo_rows(
        text: &str,
        range: std::ops::Range<usize>,
        rows: &[usize],
    ) -> (Vec<u32>, Vec<u32>) {
        let mut docs = Documents::default();
        let id = docs.request_open("main.js".into(), None).unwrap().id;
        let doc = docs.get_mut(id).unwrap();
        doc.buffer = Some(Buffer::new(text));
        for &row in rows {
            doc.breakpoints.toggle(row);
        }
        let tx = Transaction::new(
            vec![Change::new(range, "")],
            doc.selections.clone(),
            doc.selections.clone(),
        );
        doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
        let edited = doc.breakpoints.enabled_lines();
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), text);
        (edited, doc.breakpoints.enabled_lines())
    }

    #[test]
    fn a_multi_caret_transaction_shifts_each_row_by_the_lines_inserted_above_it() {
        let mut buffer = Buffer::new("alpha\nbeta\ngamma\ndelta\n");
        let mut selections = SelectionSet::caret(0);
        let tx = Transaction::new(
            vec![Change::new(0..0, "x\n"), Change::new(11..11, "y\n")],
            selections.clone(),
            selections.clone(),
        );
        let record = tx.apply(&mut buffer, &mut selections).unwrap();
        let mut lines = lines(&[1, 2, 3]);
        lines.edited(&[record]);
        assert_eq!(lines.enabled_lines(), [3, 5, 6]);
    }

    #[test]
    fn undoing_a_whole_line_delete_restores_the_rows_below_but_not_the_deleted_breakpoint() {
        let (edited, undone) = undo_rows("alpha\nbeta\ngamma\n", 6..11, &[0, 1, 2]);
        assert_eq!(edited, [1, 2]);
        assert_eq!(undone, [1, 3]);
    }

    #[test]
    #[ignore = "known limitation: shift-only rows (follow-up)"]
    fn undoing_a_line_join_returns_the_breakpoint_to_its_own_line() {
        let (edited, undone) = undo_rows("alpha\nbeta\n", 5..6, &[1]);
        assert_eq!(edited, [1]);
        assert_eq!(undone, [2]);
    }
    #[test]
    fn options_ride_with_the_row_through_edits_park_and_adopt() {
        let mut model = lines(&[1]);
        let options = Options {
            condition: Some("ready".into()),
            hit_condition: Some("3".into()),
            log_message: Some("hit {value}".into()),
        };
        model.set_options(1, options.clone());
        model.toggle_enabled(1);
        let mut buffer = Buffer::new("alpha\nbeta\n");
        let mut selections = SelectionSet::caret(0);
        let tx = Transaction::new(
            vec![Change::new(0..0, "new\n")],
            selections.clone(),
            selections.clone(),
        );
        model.edited(&[tx.apply(&mut buffer, &mut selections).unwrap()]);
        let mut workspace = Breakpoints::default();
        let path = PathBuf::from("/project/app.js");
        workspace.park(path.clone(), model);
        let adopted = workspace.adopt(&path);
        let row = adopted.at(2).unwrap();
        assert_eq!(row.options, options);
        assert!(!row.enabled);
    }

    #[test]
    fn requests_lower_options_and_drop_empty_strings() {
        let mut model = lines(&[0, 1, 3]);
        model.set_options(
            0,
            Options {
                condition: Some("ready".into()),
                hit_condition: Some("2".into()),
                log_message: Some("hit {name}".into()),
            },
        );
        model.set_options(
            1,
            Options {
                condition: Some(String::new()),
                hit_condition: Some(String::new()),
                log_message: Some(String::new()),
            },
        );
        model.set_options(
            3,
            Options {
                log_message: Some("disabled".into()),
                ..Options::default()
            },
        );
        model.toggle_enabled(3);
        assert_eq!(
            model.requests().collect::<Vec<_>>(),
            [
                SourceBreakpoint {
                    line: 1,
                    condition: Some("ready".into()),
                    hit_condition: Some("2".into()),
                    log_message: Some("hit {name}".into()),
                },
                SourceBreakpoint::line(2),
            ]
        );
    }

    #[test]
    fn kind_follows_the_log_message_then_the_condition_or_hit_count() {
        let mut options = Options::default();
        assert_eq!(options.kind(), BreakpointKind::Line);
        options.log_message = Some(String::new());
        assert_eq!(options.kind(), BreakpointKind::Line);
        options.hit_condition = Some("3".into());
        assert_eq!(options.kind(), BreakpointKind::Conditional);
        options.hit_condition = None;
        options.condition = Some("ready".into());
        assert_eq!(options.kind(), BreakpointKind::Conditional);
        options.log_message = Some("hit".into());
        assert_eq!(options.kind(), BreakpointKind::Logpoint);
    }

    #[test]
    fn joining_lines_keeps_the_surviving_rows_options() {
        let mut model = lines(&[0, 1]);
        let surviving = Options {
            condition: Some("first".into()),
            ..Options::default()
        };
        model.set_options(0, surviving.clone());
        model.set_options(
            1,
            Options {
                log_message: Some("second".into()),
                ..Options::default()
            },
        );
        let mut buffer = Buffer::new("alpha\nbeta\n");
        let mut selections = SelectionSet::caret(0);
        let tx = Transaction::new(
            vec![Change::new(5..6, "")],
            selections.clone(),
            selections.clone(),
        );
        model.edited(&[tx.apply(&mut buffer, &mut selections).unwrap()]);
        assert_eq!(model.rows().len(), 1);
        assert_eq!(model.at(0).unwrap().options, surviving);
    }
}
