//! Per-document blame state and edit mapping for the annotation strip.
use std::{collections::HashMap, path::PathBuf, rc::Rc};

use tempest_git::{Blame, BlameCommit, Cancel, CommitDetails};
use tempest_text::AppliedTransaction;
use unicode_segmentation::UnicodeSegmentation;

use super::{git_dates, tooltip::Rect};

pub(crate) const UNCOMMITTED: usize = usize::MAX;
pub(crate) const UNCOMMITTED_TEXT: &str = "Not Committed Yet";
pub(crate) const PAUSED_TEXT: &str = "Annotations paused (Power Save)";

#[derive(Clone)]
pub struct Annotations {
    pub version: u64,
    pub lines: Vec<usize>,
    pub commits: Vec<BlameCommit>,
    pub ages: Vec<u8>,
}

impl Annotations {
    pub(crate) fn commit(&self, row: usize) -> Option<(&BlameCommit, u8)> {
        let index = *self.lines.get(row)?;
        Some((self.commits.get(index)?, self.ages[index]))
    }
}

#[derive(Default)]
pub enum Lane {
    #[default]
    Off,
    Loading,
    Ready(Rc<Annotations>),
    Paused,
    Failed(String),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub path: PathBuf,
    pub head: Option<String>,
    pub marker_epoch: u64,
    pub save: u64,
}

pub(crate) struct Read {
    pub cancel: Cancel,
    pub explicit: bool,
    /// Maps the current rows to the snapshot passed to Git.
    pub lines: Vec<usize>,
}

#[derive(Default)]
pub struct AnnotateState {
    pub lane: Lane,
    pub on: bool,
    pub(crate) hover: Option<(usize, Rect)>,
    pub(crate) details: HashMap<String, CommitDetails>,
    pub(crate) detail_read: Option<(String, Cancel)>,
    pub(crate) detail_error: Option<String>,
    pub(crate) read: Option<Read>,
    pub(crate) generation: u64,
    pub(crate) source: Option<Source>,
    pub(crate) saves: u64,
    pub(crate) edited_since_blame: bool,
    pub(crate) retry: bool,
    pub(crate) explicit: bool,
}

impl Drop for AnnotateState {
    fn drop(&mut self) {
        self.cancel_read();
        self.clear_hover();
    }
}

impl AnnotateState {
    pub fn ready(&self) -> Option<&Annotations> {
        match &self.lane {
            Lane::Ready(annotations) => Some(annotations),
            _ => None,
        }
    }

    pub(crate) fn cancel_read(&mut self) {
        if let Some(read) = self.read.take() {
            read.cancel.cancel();
        }
    }

    pub(crate) fn cancel_detail(&mut self) {
        if let Some((_, read)) = self.detail_read.take() {
            read.cancel();
        }
    }

    pub(crate) fn clear_hover(&mut self) {
        self.hover = None;
        self.detail_error = None;
        self.cancel_detail();
    }

    pub(crate) fn pause_after_edit(&mut self) {
        self.cancel_read();
        self.clear_hover();
        self.lane = Lane::Paused;
        self.explicit = false;
        self.retry = true;
    }

    pub(crate) fn wants_blame(&self, source: &Source, allowed: bool) -> bool {
        self.explicit || (allowed && (self.retry || self.source.as_ref() != Some(source)))
    }

    pub(crate) fn edited(&mut self, records: &[AppliedTransaction], version: u64) {
        if self.source.is_none() {
            return;
        }
        self.clear_hover();
        self.edited_since_blame = true;
        if let Lane::Ready(rows) = &mut self.lane {
            let rows = Rc::make_mut(rows);
            carry_rows(&mut rows.lines, records);
            rows.version = version;
        }
        if let Some(read) = &mut self.read {
            carry_rows(&mut read.lines, records);
        }
    }

    pub(crate) fn adopt(&mut self, live_version: u64, rows: Annotations) -> bool {
        if rows.version != live_version {
            return false;
        }
        self.lane = Lane::Ready(Rc::new(rows));
        true
    }
}

pub(crate) fn carry_rows(lines: &mut Vec<usize>, records: &[AppliedTransaction]) {
    for edit in records.iter().flat_map(|record| &record.edits) {
        let start = edit.start_position.row;
        // The old suffix keeps its attribution when it still starts a full line.
        let preserve_suffix =
            edit.old_end_position.column == 0 && edit.new_end_position.column == 0;
        let end = edit.old_end_position.row + usize::from(!preserve_suffix);
        let inserted = edit.new_end_position.row - start + usize::from(!preserve_suffix);
        lines.splice(start..end, std::iter::repeat_n(UNCOMMITTED, inserted));
    }
}

pub(crate) fn mapped_blame(version: u64, blame: Blame, rows: Vec<usize>) -> Annotations {
    let mut indices = vec![UNCOMMITTED; blame.lines.len()];
    for line in blame.lines {
        if let Some(index) = indices.get_mut(line.final_line.saturating_sub(1) as usize) {
            *index = line.commit;
        }
    }
    Annotations {
        version,
        lines: rows
            .into_iter()
            .map(|row| indices.get(row).copied().unwrap_or(UNCOMMITTED))
            .collect(),
        ages: age_buckets(&blame.commits),
        commits: blame.commits,
    }
}

pub fn age_buckets(commits: &[BlameCommit]) -> Vec<u8> {
    let mut times: Vec<_> = commits
        .iter()
        .filter(|commit| !commit.uncommitted)
        .map(|commit| commit.author_time)
        .collect();
    times.sort_unstable();
    times.dedup();
    commits
        .iter()
        .map(|commit| {
            if commit.uncommitted {
                0
            } else {
                let newer = times.len() - times.partition_point(|&time| time <= commit.author_time);
                1 + (newer * 5 / times.len()) as u8
            }
        })
        .collect()
}

pub fn lane_width(cell: f32, author_chars: usize, pad: f32) -> f32 {
    cell * (11 + author_chars) as f32 + 2. * pad
}

pub(crate) fn date(commit: &BlameCommit) -> String {
    git_dates::ymd(
        commit.author_time,
        git_dates::parse_tz(&commit.author_tz).unwrap_or_default(),
    )
}

pub fn row_text(commit: &BlameCommit, author_chars: usize) -> String {
    if commit.uncommitted {
        return UNCOMMITTED_TEXT.into();
    }
    let author = super::label::single_line(&commit.author_name);
    let mut letters = author.grapheme_indices(true);
    let mut author_end = author.len();
    let mut ellipsis = "";
    if author_chars == 0 {
        author_end = 0;
    } else if let Some((end, _)) = letters.nth(author_chars - 1)
        && letters.next().is_some()
    {
        author_end = end;
        ellipsis = "…";
    }
    format!("{} {}{ellipsis}", date(commit), &author[..author_end])
}

pub fn inline_hint(
    annotations: &Annotations,
    line: usize,
    version: u64,
    has_selection: bool,
    power_save: bool,
) -> Option<String> {
    if has_selection || power_save || annotations.version != version {
        return None;
    }
    let (commit, _) = annotations.commit(line)?;
    if commit.uncommitted {
        return None;
    }
    let author = super::label::single_line(&commit.author_name);
    let subject = super::label::single_line(&commit.summary);
    Some(format!("{author} · {} · {subject}", date(commit)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_buckets_rank_distinct_commit_times_into_five_quantiles() {
        let mut commits = [-100, -900, 0, -9000, -1, -900]
            .map(|author_time| BlameCommit {
                author_time,
                ..Default::default()
            })
            .to_vec();
        commits.push(BlameCommit {
            author_time: 100,
            uncommitted: true,
            ..Default::default()
        });
        assert_eq!(age_buckets(&commits), [3, 4, 1, 5, 2, 4, 0]);
    }

    #[test]
    fn uncommitted_lines_have_no_bucket_and_read_not_committed_yet() {
        let commit = BlameCommit {
            uncommitted: true,
            author_name: "Someone".into(),
            ..Default::default()
        };
        assert_eq!(row_text(&commit, 12), UNCOMMITTED_TEXT);
        assert_eq!(age_buckets(&[commit]), [0]);
    }

    #[test]
    fn lane_width_is_date_plus_author_chars_plus_padding() {
        assert_eq!(lane_width(8., 12, 4.), 192.);
    }

    #[test]
    fn author_names_are_ellipsized_to_the_token_width() {
        let mut commit = BlameCommit {
            author_name: "Việt Nam".into(),
            ..Default::default()
        };
        assert_eq!(row_text(&commit, 4), "1970-01-01 Việ…");
        commit.author_name = "Ana".into();
        assert_eq!(row_text(&commit, 3), "1970-01-01 Ana");
    }

    #[test]
    fn a_result_for_an_older_document_version_is_not_adopted() {
        let mut state = AnnotateState::default();
        state.on = true;
        let rows = || Annotations {
            version: 2,
            lines: vec![],
            commits: vec![],
            ages: vec![],
        };
        assert!(!state.adopt(3, rows()));
        assert!(state.ready().is_none());
        assert!(state.adopt(2, rows()));
    }

    #[test]
    fn edit_mapping_preserves_an_untouched_suffix_at_a_line_start() {
        use tempest_text::{Buffer, Change, SelectionSet, Transaction};

        let mut buffer = Buffer::new("first\nsecond\nthird");
        let mut selection = SelectionSet::caret(0);
        let transaction = Transaction::new(
            vec![Change::new(2..buffer.line_to_byte(2), "ne\n")],
            selection.clone(),
            selection.clone(),
        );
        let record = transaction.apply(&mut buffer, &mut selection).unwrap();
        let mut lines = vec![1, 2, 3];
        carry_rows(&mut lines, &[record]);
        assert_eq!(buffer.to_string(), "fine\nthird");
        assert_eq!(lines, [UNCOMMITTED, 3]);
    }

    fn inline_rows() -> Annotations {
        Annotations {
            version: 4,
            lines: vec![0, 1, UNCOMMITTED],
            commits: vec![
                BlameCommit {
                    author_name: "An Nguyen".into(),
                    author_tz: "+0700".into(),
                    summary: "Configure the cache".into(),
                    ..Default::default()
                },
                BlameCommit {
                    uncommitted: true,
                    ..Default::default()
                },
            ],
            ages: vec![1, 0],
        }
    }

    #[test]
    fn the_inline_hint_shows_on_the_caret_line_only_without_a_selection() {
        let rows = inline_rows();
        assert_eq!(
            inline_hint(&rows, 0, 4, false, false).as_deref(),
            Some("An Nguyen · 1970-01-01 · Configure the cache")
        );
        assert!(inline_hint(&rows, 0, 4, true, false).is_none());
        assert!(inline_hint(&rows, 3, 4, false, false).is_none());
    }

    #[test]
    fn the_inline_hint_is_hidden_in_power_save_on_uncommitted_lines_and_when_blame_is_stale() {
        let rows = inline_rows();
        assert!(inline_hint(&rows, 0, 4, false, true).is_none());
        assert!(inline_hint(&rows, 1, 4, false, false).is_none());
        assert!(inline_hint(&rows, 2, 4, false, false).is_none());
        assert!(inline_hint(&rows, 0, 5, false, false).is_none());
    }
}
