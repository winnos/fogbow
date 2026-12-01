//! Commit rows, line selections and message drafts shared by the Commit window.

use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

use tempest_diff::{FileChange, FileDiff};
use tempest_git::{Change, Entry, Sequence};

use super::{
    diff_view::{HunkRows, from_hunks},
    line_input::LineInput,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Group {
    Staged,
    Unstaged,
    Unversioned,
    Conflicted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileRow {
    pub path: PathBuf,
    pub orig_path: Option<PathBuf>,
    pub group: Group,
    pub change: Option<Change>,
}

impl FileRow {
    fn key(&self) -> (Group, PathBuf) {
        (self.group, self.path.clone())
    }
}

pub struct Preview {
    pub row: FileRow,
    pub file: FileDiff,
    pub rows: HunkRows,
    pub items: Vec<PreviewItem>,
}

#[derive(Clone, Copy)]
pub enum PreviewItem {
    Hunk(usize),
    Line { hunk: usize, line: usize },
}

impl PreviewItem {
    pub fn hunk(self) -> usize {
        match self {
            Self::Hunk(hunk) | Self::Line { hunk, .. } => hunk,
        }
    }
}

impl Preview {
    pub fn new(row: FileRow, file: FileDiff) -> Self {
        let rows = from_hunks(&file.hunks);
        let items = rows
            .iter()
            .enumerate()
            .flat_map(|(hunk, rows)| {
                std::iter::once(PreviewItem::Hunk(hunk)).chain(rows.iter().map(move |row| {
                    PreviewItem::Line {
                        hunk,
                        line: row.hunk_line,
                    }
                }))
            })
            .collect();
        Self {
            row,
            file,
            rows,
            items,
        }
    }

    pub fn can_stage_hunks(&self) -> bool {
        self.row.change == Some(Change::Modified) && can_stage_hunks(&self.file)
    }
}

pub(crate) fn can_stage_hunks(file: &FileDiff) -> bool {
    file.change == FileChange::Modified && !file.binary && !file.mode_changed
}

#[derive(Default)]
struct CheckedFile {
    preview: Option<Arc<Preview>>,
    hunks: HashMap<usize, BTreeSet<usize>>,
}

pub struct CommitModel {
    pub rows: Vec<FileRow>,
    pub selected: Option<(Group, PathBuf)>,
    pub message: LineInput,
    pub amend: bool,
    draft: Option<LineInput>,
    pub preview: Option<Arc<Preview>>,
    checked_files: HashMap<(Group, PathBuf), CheckedFile>,
    pub busy: bool,
    pub error: Option<String>,
    merge_head: Option<String>,
    merge_prefill_revision: Option<u64>,
    last_merge_prefill: Option<(String, u64)>,
}

impl CommitModel {
    pub fn from_status(entries: &[Entry]) -> Self {
        let rows = file_rows(entries);
        Self {
            selected: rows.first().map(FileRow::key),
            rows,
            message: LineInput::multiline(""),
            amend: false,
            draft: None,
            preview: None,
            checked_files: HashMap::new(),
            busy: false,
            error: None,
            merge_head: None,
            merge_prefill_revision: None,
            last_merge_prefill: None,
        }
    }

    pub fn refresh(&mut self, entries: &[Entry]) {
        let rows = file_rows(entries);
        if self.rows == rows {
            return;
        }
        self.rows = rows;
        self.selected = self
            .selected
            .as_ref()
            .and_then(|(group, path)| {
                self.rows
                    .iter()
                    .find(|row| row.group == *group && row.path == *path)
                    .or_else(|| self.rows.iter().find(|row| row.path == *path))
            })
            .or_else(|| self.rows.first())
            .map(FileRow::key);
        self.preview = None;
        self.checked_files.clear();
    }

    pub fn set_preview(&mut self, preview: Option<Arc<Preview>>) {
        if let (Some(current), Some(next)) = (&self.preview, &preview)
            && current.row == next.row
            && current.file == next.file
        {
            return;
        }
        // Preserve a file's checks when switching away and back to the same
        // patch. Porcelain can remain identical even when the patch changes.
        if let Some(key) = &self.selected
            && let Some(checked) = self.checked_files.get(key)
            && !checked
                .preview
                .as_ref()
                .zip(preview.as_ref())
                .is_some_and(|(previous, next)| previous.file == next.file)
        {
            self.checked_files.remove(key);
        }
        self.preview = preview;
    }

    pub fn select(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            let key = row.key();
            if self.selected.as_ref() != Some(&key) {
                self.selected = Some(key);
                self.preview = None;
            }
        }
    }

    pub fn toggle_amend(&mut self, head_message: Option<&str>) {
        if let Some(draft) = self.draft.take() {
            self.message = draft;
            self.amend = false;
        } else if self.merge_head.is_none()
            && let Some(head_message) = head_message
        {
            self.draft = Some(std::mem::replace(
                &mut self.message,
                LineInput::multiline(head_message),
            ));
            self.amend = true;
        }
    }

    /// Supply the snapshot's sequence and, when available, its MERGE_MSG.
    /// An empty draft or untouched prefill can receive the next merge message.
    pub fn update_sequence(&mut self, sequence: &Sequence, merge_message: Option<&str>) {
        let Sequence::Merge { head } = sequence else {
            self.merge_head = None;
            self.merge_prefill_revision = None;
            return;
        };
        if self.merge_head.as_ref() != Some(head) {
            if self.amend {
                self.toggle_amend(None);
            }
            self.merge_head = Some(head.clone());
            let draft = self.message.buffer.serialize();
            self.merge_prefill_revision = (draft.trim().is_empty()
                || self
                    .last_merge_prefill
                    .as_ref()
                    .is_some_and(|(text, revision)| {
                        draft == *text && self.message.revision == *revision
                    }))
            .then_some(self.message.revision);
        }
        if let Some(message) = merge_message
            && self.can_prefill_merge_message()
            && self.message.buffer.serialize() != message
        {
            self.message = LineInput::multiline(message);
            self.merge_prefill_revision = Some(self.message.revision);
            self.last_merge_prefill =
                Some((self.message.buffer.serialize(), self.message.revision));
        }
    }

    pub(crate) fn can_prefill_merge_message(&self) -> bool {
        self.merge_prefill_revision == Some(self.message.revision)
            && self.message.composition().is_none()
    }

    pub fn can_commit(&self) -> bool {
        !self.busy
            && !self.message.buffer.serialize().trim().is_empty()
            && !self.rows.iter().any(|row| row.group == Group::Conflicted)
            && (self.amend
                || self.merge_head.is_some()
                || self.rows.iter().any(|row| row.group == Group::Staged))
    }

    pub fn toggle_line(&mut self, hunk: usize, line: usize) {
        if let Some(key) = &self.selected {
            let checked = self
                .checked_files
                .entry(key.clone())
                .or_insert_with(|| CheckedFile {
                    preview: self.preview.clone(),
                    ..CheckedFile::default()
                });
            let lines = checked.hunks.entry(hunk).or_default();
            if !lines.remove(&line) {
                lines.insert(line);
            }
        }
    }

    pub fn selected_lines(&self, hunk: usize) -> Vec<usize> {
        self.selected
            .as_ref()
            .and_then(|key| self.checked_files.get(key))
            .and_then(|checked| checked.hunks.get(&hunk))
            .map(|lines| lines.iter().copied().collect())
            .unwrap_or_default()
    }
}

fn file_rows(entries: &[Entry]) -> Vec<FileRow> {
    let mut rows = Vec::new();
    for entry in entries {
        match entry {
            Entry::Tracked {
                path,
                orig_path,
                index,
                worktree,
            } => {
                for (group, change) in [(Group::Staged, *index), (Group::Unstaged, *worktree)] {
                    if change != Change::Unmodified {
                        rows.push(FileRow {
                            path: path.clone(),
                            orig_path: orig_path.clone(),
                            group,
                            change: Some(change),
                        });
                    }
                }
            }
            Entry::Untracked { path } => rows.push(FileRow {
                path: path.clone(),
                orig_path: None,
                group: Group::Unversioned,
                change: None,
            }),
            Entry::Conflicted { path, .. } => rows.push(FileRow {
                path: path.clone(),
                orig_path: None,
                group: Group::Conflicted,
                change: None,
            }),
        }
    }
    rows.sort_by_key(|row| row.group);
    rows
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tempest_git::ConflictKind;

    use super::*;
    use crate::git_test_support::Fixture;

    fn tracked(path: &str, index: Change, worktree: Change) -> Entry {
        Entry::Tracked {
            path: path.into(),
            orig_path: None,
            index,
            worktree,
        }
    }

    fn untracked(path: &str) -> Entry {
        Entry::Untracked { path: path.into() }
    }

    fn conflict(path: &str) -> Entry {
        Entry::Conflicted {
            path: path.into(),
            kind: ConflictKind::BothModified,
            stages: [None, None, None],
        }
    }

    #[test]
    fn entries_are_grouped() {
        let model = CommitModel::from_status(&[
            conflict("conflict"),
            untracked("new"),
            tracked("unmodified", Change::Unmodified, Change::Unmodified),
            tracked("unstaged", Change::Unmodified, Change::Deleted),
            tracked("staged", Change::Modified, Change::Unmodified),
        ]);
        let groups: Vec<_> = model.rows.iter().map(|row| row.group).collect();
        assert_eq!(
            groups,
            [
                Group::Staged,
                Group::Unstaged,
                Group::Unversioned,
                Group::Conflicted
            ]
        );
        assert_eq!(model.rows[0].change, Some(Change::Modified));
        assert_eq!(model.rows[1].change, Some(Change::Deleted));
        assert!(model.message.multiline);
    }

    #[test]
    fn a_partly_staged_file_is_in_both_groups() {
        let model = CommitModel::from_status(&[tracked("f", Change::Added, Change::Modified)]);
        assert_eq!(model.rows.len(), 2);
        assert_eq!(model.rows[0].path, model.rows[1].path);
        assert_eq!(
            (model.rows[0].group, model.rows[0].change),
            (Group::Staged, Some(Change::Added))
        );
        assert_eq!(
            (model.rows[1].group, model.rows[1].change),
            (Group::Unstaged, Some(Change::Modified))
        );
    }

    #[test]
    fn a_rename_keeps_both_paths() {
        let model = CommitModel::from_status(&[Entry::Tracked {
            path: "renamed".into(),
            orig_path: Some("original".into()),
            index: Change::Renamed,
            worktree: Change::Unmodified,
        }]);
        assert_eq!(model.rows[0].path, Path::new("renamed"));
        assert_eq!(
            model.rows[0].orig_path.as_deref(),
            Some(Path::new("original"))
        );
        assert_eq!(model.rows[0].change, Some(Change::Renamed));
    }

    #[test]
    fn the_selection_survives_a_refresh() {
        let edited = tracked("edited", Change::Unmodified, Change::Modified);
        let mut model = CommitModel::from_status(&[edited.clone(), untracked("selected")]);
        model.select(1);
        model.toggle_line(0, 2);
        model.refresh(&[
            untracked("inserted"),
            untracked("selected"),
            tracked("staged", Change::Modified, Change::Unmodified),
            edited,
        ]);
        assert_eq!(
            model.selected,
            Some((Group::Unversioned, "selected".into()))
        );
        assert!(model.selected_lines(0).is_empty());
        model.refresh(&[
            tracked("selected", Change::Added, Change::Unmodified),
            untracked("inserted"),
        ]);
        assert_eq!(model.selected, Some((Group::Staged, "selected".into())));
    }

    #[test]
    fn amend_loads_the_head_message_and_restores_the_draft() {
        let mut model = CommitModel::from_status(&[]);
        model.message = LineInput::multiline("draft\nmessage");
        model.toggle_amend(None);
        assert!(!model.amend);
        model.toggle_amend(Some("HEAD\nbody"));
        assert!(model.amend);
        assert_eq!(model.message.text(), "HEAD\nbody");
        model.message = LineInput::multiline("edited amend");
        model.toggle_amend(None);
        assert!(!model.amend);
        assert_eq!(model.message.text(), "draft\nmessage");
        assert!(model.message.multiline);
    }

    #[test]
    fn can_commit_rules() {
        let staged = tracked("f", Change::Added, Change::Unmodified);
        let mut model = CommitModel::from_status(&[staged.clone()]);
        model.message = LineInput::multiline(" \n ");
        assert!(!model.can_commit());
        model.message = LineInput::multiline("message");
        assert!(model.can_commit());
        model.busy = true;
        assert!(!model.can_commit());
        model.busy = false;
        model.refresh(&[staged.clone(), conflict("unresolved")]);
        assert!(!model.can_commit());
        model.refresh(&[untracked("only-new")]);
        assert!(!model.can_commit());
        model.toggle_amend(Some("existing HEAD"));
        assert!(model.can_commit());
        model.refresh(&[conflict("unresolved")]);
        assert!(!model.can_commit());
    }

    #[test]
    fn checked_lines_are_per_file_and_hunk() {
        let mut model = CommitModel::from_status(&[
            tracked("a", Change::Modified, Change::Modified),
            tracked("b", Change::Modified, Change::Unmodified),
        ]);
        model.toggle_line(0, 5);
        model.toggle_line(0, 1);
        model.toggle_line(1, 3);
        model.select(1);
        model.toggle_line(0, 9);
        model.select(2);
        assert!(model.selected_lines(0).is_empty());
        model.select(0);
        assert_eq!(model.selected_lines(0), [1, 5]);
        assert_eq!(model.selected_lines(1), [3]);
        model.toggle_line(0, 1);
        assert_eq!(model.selected_lines(0), [5]);
        model.select(1);
        assert_eq!(model.selected_lines(0), [9]);
    }

    #[test]
    fn checked_lines_survive_reselecting_the_same_patch_until_it_changes() {
        let fixture = Fixture::new();
        fixture.commit_file("a", "before\n");
        fixture.commit_file("b", "before\n");
        for file in ["a", "b"] {
            std::fs::write(fixture.root.join(file), "after\n").unwrap();
        }
        let repo = fixture.open();
        let entries = repo.status().unwrap().entries;
        let mut model = CommitModel::from_status(&entries);
        let preview = |row: &FileRow| {
            let file = repo
                .diff(tempest_git::DiffTarget::WorktreeVsIndex, Some(&row.path))
                .unwrap()
                .remove(0);
            Arc::new(Preview::new(row.clone(), file))
        };
        model.set_preview(Some(preview(&model.rows[0])));
        model.toggle_line(0, 1);
        model.select(1);
        model.set_preview(Some(preview(&model.rows[1])));
        model.select(0);
        model.set_preview(Some(preview(&model.rows[0])));
        assert_eq!(model.selected_lines(0), [1]);
        std::fs::write(fixture.root.join(&model.rows[0].path), "different\n").unwrap();
        assert_eq!(repo.status().unwrap().entries, entries);
        model.refresh(&entries);
        model.set_preview(Some(preview(&model.rows[0])));
        assert!(model.selected_lines(0).is_empty());
    }

    #[test]
    fn a_merge_with_nothing_new_can_still_be_committed() {
        let fixture = Fixture::new();
        fixture.commit_file("f", "base\n");
        fixture.git(&["checkout", "-b", "side"]);
        let theirs = fixture.commit_file("f", "theirs\n");
        fixture.git(&["checkout", "main"]);
        let ours = fixture.commit_file("f", "ours\n");
        assert!(tempest_git::fixture::git(&fixture.root, &["merge", "side"]).is_err());
        fixture.git(&["checkout", "--ours", "--", "f"]);
        fixture.git(&["add", "--", "f"]);

        let repo = fixture.open();
        let status = repo.status().unwrap();
        assert!(status.entries.is_empty());
        let sequence = repo.sequence().unwrap();
        assert!(matches!(sequence, Sequence::Merge { .. }));
        let message = repo.merge_message().unwrap().unwrap();
        assert!(message.starts_with("Merge branch 'side'"));
        let mut model = CommitModel::from_status(&status.entries);
        assert!(!model.can_commit());
        model.update_sequence(&sequence, Some(&message));
        assert_eq!(model.message.text(), message);
        assert!(model.can_commit());

        repo.commit(&model.message.text()).unwrap();
        assert_eq!(
            fixture.git(&["show", "-s", "--format=%P", "HEAD"]),
            format!("{ours} {theirs}")
        );
        assert_eq!(repo.sequence().unwrap(), Sequence::None);
        assert_eq!(repo.merge_message().unwrap(), None);
    }

    #[test]
    fn a_merge_message_keeps_a_draft_written_before_the_merge() {
        use std::time::Duration;
        use tempest_text::{EditCommand, EditKind};

        let mut model = CommitModel::from_status(&[]);
        model.message.edit(
            EditCommand::Insert("my message"),
            EditKind::Typing,
            Duration::ZERO,
        );
        let sequence = Sequence::Merge {
            head: "merge-head".into(),
        };
        model.update_sequence(&sequence, None);
        model.update_sequence(&sequence, Some("automatic message"));
        assert_eq!(model.message.text(), "my message");
    }

    #[test]
    fn a_new_merge_replaces_the_previous_untouched_prefill() {
        let mut model = CommitModel::from_status(&[]);
        let first = Sequence::Merge {
            head: "first".into(),
        };
        model.update_sequence(&first, None);
        model.update_sequence(&first, Some("Merge first"));
        assert_eq!(model.message.text(), "Merge first");
        model.update_sequence(&Sequence::None, None);
        let second = Sequence::Merge {
            head: "second".into(),
        };
        model.update_sequence(&second, None);
        model.update_sequence(&second, Some("Merge second"));
        assert_eq!(model.message.text(), "Merge second");
    }

    #[test]
    fn a_delayed_merge_message_does_not_replace_user_edits() {
        use std::time::Duration;
        use tempest_text::{EditCommand, EditKind};

        let mut model = CommitModel::from_status(&[]);
        let sequence = Sequence::Merge {
            head: "merge-head".into(),
        };
        model.update_sequence(&sequence, None);
        model.message.edit(
            EditCommand::Insert("my message"),
            EditKind::Typing,
            Duration::ZERO,
        );
        model.update_sequence(&sequence, Some("automatic message"));
        assert_eq!(model.message.text(), "my message");
        assert!(model.can_commit());
        model.update_sequence(&Sequence::None, None);
        assert!(!model.can_commit());
    }
}
