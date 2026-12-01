use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    ops::Range,
    path::{Component, Path, PathBuf},
};

use tempest_text::{Buffer, LineEnding, ReplaceTemplate, SearchOptions, SearchQuery};

use crate::{FileFingerprint, SearchError, atomic, search::LIMITS};

pub struct ReplaceRequest {
    pub root: PathBuf,
    pub pattern: String,
    pub options: SearchOptions,
    pub replace_with: String,
    pub files: Vec<FileSelection>,
}

pub struct FileSelection {
    pub path: PathBuf,
    pub fingerprint: FileFingerprint,
    pub ranges: Vec<Range<usize>>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ReplaceOutcome {
    Applied { count: usize },
    Stale,
    ReadOnly,
    Failed(String),
}

#[derive(Debug)]
pub struct FileReplaceResult {
    pub path: PathBuf,
    pub outcome: ReplaceOutcome,
}

/// Blocking. Each selected file produces a result in request order and is
/// published independently.
pub fn replace_in_files(request: &ReplaceRequest) -> Result<Vec<FileReplaceResult>, SearchError> {
    replace_in_files_with_publish(request, |write, _| {
        write.publish()?;
        Ok(true)
    })
}

/// Stage each file on the caller's thread and delegate its final rename.
/// The publisher receives the expected destination fingerprint for revalidation
/// at the rename site. A false return reports the target as stale.
pub fn replace_in_files_with_publish(
    request: &ReplaceRequest,
    publish: impl Fn(atomic::StagedWrite, FileFingerprint) -> io::Result<bool>,
) -> Result<Vec<FileReplaceResult>, SearchError> {
    replace_in_files_with_staged_bytes(request, |write, fingerprint, _| publish(write, fingerprint))
}

/// Delegate the final rename with the exact bytes written to the staged file.
pub fn replace_in_files_with_staged_bytes(
    request: &ReplaceRequest,
    publish: impl Fn(atomic::StagedWrite, FileFingerprint, Vec<u8>) -> io::Result<bool>,
) -> Result<Vec<FileReplaceResult>, SearchError> {
    let root = request.root.canonicalize().map_err(SearchError::Root)?;
    fs::read_dir(&root).map_err(SearchError::Root)?;
    let query =
        SearchQuery::new(&request.pattern, request.options).map_err(SearchError::Pattern)?;
    let template = query
        .as_ref()
        .map(|query| ReplaceTemplate::parse(&request.replace_with, query))
        .transpose()
        .map_err(SearchError::Template)?;

    Ok(request
        .files
        .iter()
        .map(|selection| {
            let outcome = match query.as_ref().zip(template.as_ref()) {
                Some((query, template)) => apply_file(&root, selection, query, template, &publish)
                    .unwrap_or_else(|error| ReplaceOutcome::Failed(error.to_string())),
                None if selection.ranges.is_empty() => ReplaceOutcome::Applied { count: 0 },
                None => ReplaceOutcome::Stale,
            };
            FileReplaceResult {
                path: selection.path.clone(),
                outcome,
            }
        })
        .collect())
}

fn apply_file(
    root: &Path,
    selection: &FileSelection,
    query: &SearchQuery,
    template: &ReplaceTemplate,
    publish: &impl Fn(atomic::StagedWrite, FileFingerprint, Vec<u8>) -> io::Result<bool>,
) -> io::Result<ReplaceOutcome> {
    let path = selected_path(root, &selection.path)?;
    let destination = path.canonicalize()?;
    if !destination.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Selected target is outside the project",
        ));
    }
    let file = fs::File::open(&destination)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Selected path is not a file",
        ));
    }
    if metadata.len() > LIMITS.max_file_bytes {
        return Ok(ReplaceOutcome::Stale);
    }
    let bytes = read_replace_source(file)?;
    if FileFingerprint::of(&bytes) != selection.fingerprint {
        return Ok(ReplaceOutcome::Stale);
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(ReplaceOutcome::ReadOnly);
    };
    let selected: HashSet<_> = selection.ranges.iter().collect();
    if selected.is_empty() {
        return Ok(ReplaceOutcome::Applied { count: 0 });
    }
    let buffer = Buffer::new(text);
    let mut matches = query
        .find(&buffer, &[], usize::MAX, &|| false)
        .expect("replace scan is not cancellable")
        .ranges;
    matches.retain(|range| selected.contains(range));
    if matches.len() != selected.len() {
        return Ok(ReplaceOutcome::Stale);
    }

    let mut output = Vec::with_capacity(bytes.len());
    let mut offsets = RawOffsets {
        bytes: &bytes,
        raw: 0,
        normalized: 0,
    };
    let mut previous_end = 0;
    for range in matches {
        let Some(replacement) = query.replacement_for_match(&buffer, range.clone(), template)
        else {
            return Ok(ReplaceOutcome::Stale);
        };
        let raw = offsets.range(range);
        output.extend_from_slice(&bytes[previous_end..raw.start]);
        let normalized = replacement.replace("\r\n", "\n");
        if buffer.line_ending() == LineEnding::Crlf {
            output.extend_from_slice(normalized.replace('\n', "\r\n").as_bytes());
        } else {
            output.extend_from_slice(normalized.as_bytes());
        }
        previous_end = raw.end;
    }
    output.extend_from_slice(&bytes[previous_end..]);

    let staged = atomic::stage(&destination, &output)?;
    if !destination_is_current(&path, &destination, selection.fingerprint)?
        || !publish(staged, selection.fingerprint, output)?
    {
        return Ok(ReplaceOutcome::Stale);
    }
    atomic::sync_parent(&destination)?;
    Ok(ReplaceOutcome::Applied {
        count: selected.len(),
    })
}

fn destination_is_current(
    path: &Path,
    destination: &Path,
    fingerprint: FileFingerprint,
) -> io::Result<bool> {
    if path.canonicalize()? != destination {
        return Ok(false);
    }
    let bytes = read_replace_source(fs::File::open(destination)?)?;
    Ok(FileFingerprint::of(&bytes) == fingerprint)
}

fn read_replace_source(file: fs::File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(LIMITS.max_file_bytes + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn selected_path(root: &Path, path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Selected path must be relative to the project",
        ));
    }
    Ok(root.join(path))
}

struct RawOffsets<'a> {
    bytes: &'a [u8],
    raw: usize,
    normalized: usize,
}

impl RawOffsets<'_> {
    fn range(&mut self, range: Range<usize>) -> Range<usize> {
        self.advance_to(range.start)..self.advance_to(range.end)
    }

    fn advance_to(&mut self, offset: usize) -> usize {
        while self.normalized < offset {
            self.raw += if self.bytes[self.raw..].starts_with(b"\r\n") {
                2
            } else {
                1
            };
            self.normalized += 1;
        }
        self.raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_publish_recheck_rejects_same_mtime_content_change() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.txt");
        fs::write(&path, "old").unwrap();
        let destination = path.canonicalize().unwrap();
        let mtime = destination.metadata().unwrap().modified().unwrap();
        let fingerprint = FileFingerprint::of(&fs::read(&path).unwrap());

        fs::write(&path, "new").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        assert_eq!(destination.metadata().unwrap().modified().unwrap(), mtime);
        assert!(
            !destination_is_current(&path, &destination, fingerprint).unwrap(),
            "same-mtime edit must be treated as stale"
        );
    }

    #[test]
    fn raw_range_mapping_counts_only_crlf_pairs() {
        let mut offsets = RawOffsets {
            bytes: b"a\r\nb\rc\n\r\nd",
            raw: 0,
            normalized: 0,
        };
        assert_eq!(offsets.range(1..2), 1..3);
        assert_eq!(offsets.range(2..6), 3..7);
        assert_eq!(offsets.range(7..8), 9..10);
    }
}
