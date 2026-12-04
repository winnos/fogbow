use std::{
    borrow::Cow,
    fmt, fs,
    hash::{DefaultHasher, Hasher},
    io,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use ignore::{
    WalkState,
    overrides::{Override, OverrideBuilder},
};
use tempest_text::{Buffer, Matches, ReplaceTemplate, SearchOptions, SearchQuery};

pub(crate) struct Limits {
    pub max_matches: usize,
    pub max_file_bytes: u64,
    pub preview_bytes: usize,
}

pub const PROJECT_MATCH_LIMIT: usize = 20_000;

pub(crate) const LIMITS: Limits = Limits {
    max_matches: PROJECT_MATCH_LIMIT,
    max_file_bytes: 16 * 1024 * 1024,
    preview_bytes: 256,
};

const BINARY_SAMPLE_BYTES: usize = 8 * 1024;

struct MatchBudget(AtomicUsize);

impl MatchBudget {
    fn remaining(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }

    fn scan(
        &self,
        query: &SearchQuery,
        buffer: &Buffer,
        stopped: &dyn Fn() -> bool,
    ) -> Option<Matches> {
        query.find(buffer, &[], self.remaining(), stopped)
    }

    fn reserve(&self, count: usize) -> usize {
        let mut before = self.0.load(Ordering::Relaxed);
        while let Err(actual) = self.0.compare_exchange_weak(
            before,
            before.saturating_sub(count),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            before = actual;
        }
        count.min(before)
    }
}

#[derive(Clone, Debug)]
pub struct SearchRequest {
    pub root: PathBuf,
    pub pattern: String,
    pub options: SearchOptions,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub include_node_modules: bool,
    pub replace_with: Option<String>,
}

#[derive(Debug)]
pub struct SearchMatch {
    pub range: Range<usize>,
    pub line: usize,
    pub column: usize,
    pub preview: String,
    pub preview_match: Range<usize>,
    pub matched: String,
    pub truncated: bool,
    pub replacement: Option<String>,
    pub replacement_truncated: bool,
    /// Identifies the complete trimmed first line within the current process.
    pub line_hash: u64,
}

/// Identifies the raw bytes observed by this process or marks a buffer overlay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileFingerprint {
    length: usize,
    hash: u64,
}

impl FileFingerprint {
    // The length lies outside the range of any byte slice.
    const OVERLAY: Self = Self {
        length: usize::MAX,
        hash: 0,
    };

    pub(crate) fn of(bytes: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write(bytes);
        Self {
            length: bytes.len(),
            hash: hasher.finish(),
        }
    }

    /// Compare with fresh raw bytes from a disk file.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        self.length == bytes.len() && self.hash == Self::of(bytes).hash
    }
}

#[derive(Debug)]
pub struct FileMatches {
    pub path: PathBuf,
    pub read_only: bool,
    pub fingerprint: FileFingerprint,
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct SearchSummary {
    pub files_searched: usize,
    pub matches: usize,
    pub skipped_unreadable: usize,
    pub skipped_binary: usize,
    pub skipped_too_large: usize,
    pub capped: bool,
    pub cancelled: bool,
}

#[derive(Debug)]
pub enum SearchError {
    Root(io::Error),
    Pattern(tempest_text::SearchError),
    Template(tempest_text::SearchError),
    Glob { glob: String, message: String },
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(error) => error.fmt(f),
            Self::Pattern(error) | Self::Template(error) => error.fmt(f),
            Self::Glob { glob, message } => write!(f, "Invalid glob {glob:?}: {message}"),
        }
    }
}

impl std::error::Error for SearchError {}

/// Search disk on the calling thread and stream one event per matching file.
/// Run on a background executor. Walker threads call `sink` concurrently.
pub fn search_project(
    request: &SearchRequest,
    cancelled: &AtomicBool,
    sink: &(dyn Fn(FileMatches) + Sync),
) -> Result<SearchSummary, SearchError> {
    search_project_with_overlay(request, &|_| None, cancelled, sink)
}

/// Search visited files, using a buffer snapshot when the overlay provides one.
/// Walker threads call the overlay and sink concurrently with root-relative paths.
pub fn search_project_with_overlay(
    request: &SearchRequest,
    overlay: &(dyn Fn(&Path) -> Option<Buffer> + Sync),
    cancelled: &AtomicBool,
    sink: &(dyn Fn(FileMatches) + Sync),
) -> Result<SearchSummary, SearchError> {
    search_project_within(request, None, &|_| true, overlay, cancelled, sink)
}

/// Search with an optional root-relative directory and a root-relative path filter.
/// Walker threads call the filter concurrently, after the request's masks.
/// Keep the walk rooted at the project so its ignore rules still apply.
pub fn search_project_within(
    request: &SearchRequest,
    directory: Option<&Path>,
    path_filter: &(dyn Fn(&Path) -> bool + Sync),
    overlay: &(dyn Fn(&Path) -> Option<Buffer> + Sync),
    cancelled: &AtomicBool,
    sink: &(dyn Fn(FileMatches) + Sync),
) -> Result<SearchSummary, SearchError> {
    search_with_limits(
        request,
        &LIMITS,
        directory,
        path_filter,
        overlay,
        cancelled,
        sink,
        &|_| {},
    )
}

/// As with the overlay search, but also reports files skipped while reading.
/// Both callbacks receive root-relative paths and may run concurrently.
pub fn search_project_with_skipped_paths(
    request: &SearchRequest,
    overlay: &(dyn Fn(&Path) -> Option<Buffer> + Sync),
    cancelled: &AtomicBool,
    sink: &(dyn Fn(FileMatches) + Sync),
    skipped: &(dyn Fn(&Path) + Sync),
) -> Result<SearchSummary, SearchError> {
    search_with_limits(
        request,
        &LIMITS,
        None,
        &|_| true,
        overlay,
        cancelled,
        sink,
        skipped,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn search_with_limits(
    request: &SearchRequest,
    limits: &Limits,
    directory: Option<&Path>,
    path_filter: &(dyn Fn(&Path) -> bool + Sync),
    overlay: &(dyn Fn(&Path) -> Option<Buffer> + Sync),
    cancelled: &AtomicBool,
    sink: &(dyn Fn(FileMatches) + Sync),
    skipped: &(dyn Fn(&Path) + Sync),
) -> Result<SearchSummary, SearchError> {
    let Some(query) =
        SearchQuery::new(&request.pattern, request.options).map_err(SearchError::Pattern)?
    else {
        return Ok(SearchSummary::default());
    };
    let template = request
        .replace_with
        .as_deref()
        .map(|text| ReplaceTemplate::parse(text, &query))
        .transpose()
        .map_err(SearchError::Template)?;

    let root = &request.root;
    if !fs::symlink_metadata(root)
        .map_err(SearchError::Root)?
        .is_dir()
    {
        return Err(SearchError::Root(io::Error::new(
            io::ErrorKind::InvalidInput,
            "project root must be a directory, not a symlink",
        )));
    }
    let root = &root.canonicalize().map_err(SearchError::Root)?;
    fs::read_dir(root).map_err(SearchError::Root)?;

    let includes = globs(root, &request.include, "")?;
    let excludes = globs(root, &request.exclude, "!")?;
    let mut walker = crate::walk::builder(root, request.include_node_modules);
    walker.overrides(excludes);

    let files_searched = AtomicUsize::new(0);
    let budget = MatchBudget(AtomicUsize::new(limits.max_matches));
    let capped = AtomicBool::new(false);
    let stopped = || cancelled.load(Ordering::Relaxed) || capped.load(Ordering::Relaxed);
    let skipped_unreadable = AtomicUsize::new(0);
    let skipped_binary = AtomicUsize::new(0);
    let skipped_too_large = AtomicUsize::new(0);
    walker.build_parallel().run(|| {
        Box::new(|entry| {
            if stopped() {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                skipped_unreadable.fetch_add(1, Ordering::Relaxed);
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return WalkState::Continue;
            }
            let path = entry
                .path()
                .strip_prefix(root)
                .expect("walked path is under root");
            if directory.is_some_and(|directory| !path.starts_with(directory)) {
                return WalkState::Continue;
            }
            // Filter here so an include cannot override an earlier gitignore decision.
            if !includes.is_empty() && !includes.matched(path, false).is_whitelist() {
                return WalkState::Continue;
            }
            if !path_filter(path) {
                return WalkState::Continue;
            }
            let (buffer, read_only, fingerprint) = if let Some(buffer) = overlay(path) {
                (buffer, false, FileFingerprint::OVERLAY)
            } else {
                let bytes = match read_source(entry.path(), limits.max_file_bytes) {
                    Ok(bytes) => bytes,
                    Err(skip) => {
                        match skip {
                            FileSkip::Unreadable => &skipped_unreadable,
                            FileSkip::Binary => &skipped_binary,
                            FileSkip::TooLarge => &skipped_too_large,
                        }
                        .fetch_add(1, Ordering::Relaxed);
                        skipped(path);
                        return WalkState::Continue;
                    }
                };
                let text = String::from_utf8_lossy(&bytes);
                let read_only = matches!(text, Cow::Owned(_));
                (Buffer::new(&text), read_only, FileFingerprint::of(&bytes))
            };
            files_searched.fetch_add(1, Ordering::Relaxed);

            let Some(found) = budget.scan(&query, &buffer, &stopped) else {
                return WalkState::Quit;
            };
            if cancelled.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let granted = budget.reserve(found.ranges.len());
            if found.capped || granted < found.ranges.len() {
                capped.store(true, Ordering::Relaxed);
            }
            if granted > 0 {
                let mut last_line = None;
                let mut line_hash = 0;
                sink(FileMatches {
                    path: path.to_owned(),
                    read_only,
                    fingerprint,
                    matches: found
                        .ranges
                        .into_iter()
                        .take(granted)
                        .map(|range| {
                            let replacement = template.as_ref().and_then(|template| {
                                query.replacement_for_match(&buffer, range.clone(), template)
                            });
                            let line = buffer.byte_to_line(range.start);
                            if last_line != Some(line) {
                                last_line = Some(line);
                                let mut hasher = DefaultHasher::new();
                                let text = buffer.line(line).expect("matched line").to_string();
                                hasher.write(text.trim().as_bytes());
                                line_hash = hasher.finish();
                            }
                            describe_match(
                                &buffer,
                                range,
                                limits.preview_bytes,
                                replacement,
                                line,
                                line_hash,
                            )
                        })
                        .collect(),
                });
            }
            if stopped() {
                WalkState::Quit
            } else {
                WalkState::Continue
            }
        })
    });
    let remaining = budget.remaining();
    Ok(SearchSummary {
        files_searched: files_searched.into_inner(),
        matches: limits.max_matches - remaining,
        skipped_unreadable: skipped_unreadable.into_inner(),
        skipped_binary: skipped_binary.into_inner(),
        skipped_too_large: skipped_too_large.into_inner(),
        capped: capped.into_inner(),
        cancelled: cancelled.load(Ordering::Relaxed),
    })
}

#[derive(Debug)]
enum FileSkip {
    Unreadable,
    Binary,
    TooLarge,
}

impl From<io::Error> for FileSkip {
    fn from(_: io::Error) -> Self {
        Self::Unreadable
    }
}

fn read_source(path: &Path, limit: u64) -> Result<Vec<u8>, FileSkip> {
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > limit {
        return Err(FileSkip::TooLarge);
    }
    let bytes = read_bounded(file, limit)?;
    if bytes[..bytes.len().min(BINARY_SAMPLE_BYTES)].contains(&0) {
        return Err(FileSkip::Binary);
    }
    Ok(bytes)
}

fn read_bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>, FileSkip> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(FileSkip::TooLarge);
    }
    Ok(bytes)
}

fn globs(root: &Path, patterns: &[String], prefix: &str) -> Result<Override, SearchError> {
    let mut builder = OverrideBuilder::new(root);
    for pattern in patterns {
        builder
            .add(&format!("{prefix}{pattern}"))
            .map_err(|error| SearchError::Glob {
                glob: pattern.clone(),
                message: error.to_string(),
            })?;
    }
    builder.build().map_err(|error| SearchError::Glob {
        glob: patterns.join(", "),
        message: error.to_string(),
    })
}

fn describe_match(
    buffer: &Buffer,
    range: Range<usize>,
    limit: usize,
    mut replacement: Option<String>,
    line: usize,
    line_hash: u64,
) -> SearchMatch {
    let line_start = buffer.line_to_byte(line);
    let column = range.start - line_start;
    let line_end = buffer.line_to_byte(line + 1) - usize::from(line + 1 < buffer.line_count());
    let match_end_on_line = range.end.min(line_end);
    let leading = limit.saturating_sub(match_end_on_line - range.start) / 2;
    let mut preview_start = range
        .start
        .saturating_sub(leading)
        .min(line_end.saturating_sub(limit))
        .max(line_start);
    while !buffer.is_char_boundary(preview_start) {
        preview_start += 1;
    }
    let preview_end = floor_boundary(buffer, (preview_start + limit).min(line_end));
    let matched_end = floor_boundary(buffer, (range.start + limit).min(range.end));
    let preview_match =
        range.start - preview_start..match_end_on_line.min(preview_end) - preview_start;
    let preview = buffer
        .slice(preview_start..preview_end)
        .unwrap()
        .to_string();
    let matched = buffer.slice(range.start..matched_end).unwrap().to_string();
    let truncated = matched_end < range.end;
    let replacement_truncated = replacement.as_mut().is_some_and(|text| {
        if text.len() <= limit {
            return false;
        }
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        *text = text[..end].to_owned();
        true
    });
    SearchMatch {
        range,
        line,
        column,
        preview,
        preview_match,
        matched,
        truncated,
        replacement,
        replacement_truncated,
        line_hash,
    }
}

fn floor_boundary(buffer: &Buffer, mut byte: usize) -> usize {
    while !buffer.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_lands_inside_one_large_file() {
        use std::cell::Cell;
        let buffer = Buffer::new(&"x ".repeat(12_000));
        let query = SearchQuery::new("x", SearchOptions::default())
            .unwrap()
            .unwrap();
        let budget = MatchBudget(AtomicUsize::new(20_000));
        let cancelled = AtomicBool::new(false);
        let checkpoints = Cell::new(0);
        let stop = || {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 3 {
                cancelled.store(true, Ordering::Relaxed);
            }
            cancelled.load(Ordering::Relaxed)
        };
        assert!(budget.scan(&query, &buffer, &stop).is_none());
        assert!(cancelled.load(Ordering::Relaxed));
    }

    #[test]
    fn match_cap_is_never_exceeded_and_is_reported() {
        let limits = Limits {
            max_matches: 10,
            ..LIMITS
        };
        for files in [9, 10, 48] {
            let root = tempfile::tempdir().unwrap();
            for i in 0..files {
                fs::write(root.path().join(i.to_string()), "needle").unwrap();
            }
            let request = SearchRequest {
                root: root.path().to_owned(),
                pattern: "needle".into(),
                options: SearchOptions::default(),
                include: vec![],
                exclude: vec![],
                include_node_modules: false,
                replace_with: None,
            };
            let delivered = AtomicUsize::new(0);
            let summary = search_with_limits(
                &request,
                &limits,
                None,
                &|_| true,
                &|_| None,
                &AtomicBool::new(false),
                &|event| {
                    delivered.fetch_add(event.matches.len(), Ordering::Relaxed);
                },
                &|_| {},
            )
            .unwrap();
            assert_eq!(delivered.into_inner(), files.min(10));
            assert_eq!(summary.matches, files.min(10));
            assert_eq!(
                summary.capped,
                files > 10,
                "searched {files} matching files"
            );
        }
    }

    #[test]
    fn per_file_scan_stops_at_the_remaining_match_budget() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("dense.txt");
        fs::write(&path, "x ".repeat(100_000)).unwrap();
        let buffer = Buffer::new(&fs::read_to_string(path).unwrap());
        let query = SearchQuery::new("x", SearchOptions::default())
            .unwrap()
            .unwrap();
        let budget = MatchBudget(AtomicUsize::new(10));
        assert_eq!(budget.reserve(4), 4);
        let found = budget.scan(&query, &buffer, &|| false).unwrap();
        assert_eq!(found.ranges.len(), 6);
        assert!(found.capped);
    }

    #[test]
    fn file_over_the_size_limit_is_skipped_and_counted() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("small.txt"), "needle").unwrap();
        fs::write(root.path().join("big.txt"), "needle needle").unwrap();
        let request = SearchRequest {
            root: root.path().to_owned(),
            pattern: "needle".into(),
            options: SearchOptions::default(),
            include: vec![],
            exclude: vec![],
            include_node_modules: false,
            replace_with: None,
        };
        let limits = Limits {
            max_file_bytes: 6,
            ..LIMITS
        };
        let summary = search_with_limits(
            &request,
            &limits,
            None,
            &|_| true,
            &|_| None,
            &AtomicBool::new(false),
            &|event| {
                assert_eq!(event.path, Path::new("small.txt"));
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(summary.skipped_too_large, 1);
        assert_eq!(summary.files_searched, 1);
    }

    #[test]
    fn file_growing_past_the_limit_during_the_read_is_skipped() {
        struct GrowingFile {
            file: fs::File,
            path: PathBuf,
            read: usize,
        }
        impl Read for GrowingFile {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if self.read == 0 {
                    use std::io::Write;
                    fs::OpenOptions::new()
                        .append(true)
                        .open(&self.path)?
                        .write_all(&[b'x'; 32])?;
                }
                let count = self.file.read(out)?;
                self.read += count;
                Ok(count)
            }
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("growing.txt");
        fs::write(&path, "x").unwrap();
        let file = fs::File::open(&path).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 1);
        let mut growing = GrowingFile {
            file,
            path,
            read: 0,
        };
        assert!(matches!(
            read_bounded(&mut growing, 4),
            Err(FileSkip::TooLarge)
        ));
        assert_eq!(growing.read, 5);
    }
}
