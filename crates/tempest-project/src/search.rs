use std::{
    borrow::Cow,
    fmt, fs, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use ignore::{
    WalkState,
    overrides::{Override, OverrideBuilder},
};
use tempest_text::{Buffer, SearchOptions, SearchQuery};

const MAX_MATCHES_PER_FILE: usize = 20_000;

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
    pub replacement: Option<String>,
}

#[derive(Debug)]
pub struct FileMatches {
    pub path: PathBuf,
    pub read_only: bool,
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
    Glob { glob: String, message: String },
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(error) => error.fmt(f),
            Self::Pattern(error) => error.fmt(f),
            Self::Glob { glob, message } => write!(f, "Invalid glob {glob:?}: {message}"),
        }
    }
}

impl std::error::Error for SearchError {}

/// Search disk on the calling thread and stream one event per matching file.
/// Run on a background executor. Walker threads call `sink` concurrently.
pub fn search_project(
    request: &SearchRequest,
    _cancelled: &AtomicBool,
    sink: &(dyn Fn(FileMatches) + Sync),
) -> Result<SearchSummary, SearchError> {
    let Some(query) =
        SearchQuery::new(&request.pattern, request.options).map_err(SearchError::Pattern)?
    else {
        return Ok(SearchSummary::default());
    };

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
    fs::read_dir(root).map_err(SearchError::Root)?;

    let includes = globs(root, &request.include, "")?;
    let excludes = globs(root, &request.exclude, "!")?;
    let mut walker = crate::walk::builder(root, request.include_node_modules);
    walker.overrides(excludes);

    let files_searched = AtomicUsize::new(0);
    let matches = AtomicUsize::new(0);
    let skipped_unreadable = AtomicUsize::new(0);
    walker.build_parallel().run(|| {
        Box::new(|entry| {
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
            // Filter here so an include cannot override an earlier gitignore decision.
            if !includes.is_empty() && !includes.matched(path, false).is_whitelist() {
                return WalkState::Continue;
            }
            let Ok(bytes) = fs::read(entry.path()) else {
                skipped_unreadable.fetch_add(1, Ordering::Relaxed);
                return WalkState::Continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let read_only = matches!(text, Cow::Owned(_));
            let buffer = Buffer::new(&text);
            files_searched.fetch_add(1, Ordering::Relaxed);

            let found = query
                .find(&buffer, &[], MAX_MATCHES_PER_FILE, &|| false)
                .expect("the search cannot be cancelled");
            if !found.ranges.is_empty() {
                matches.fetch_add(found.ranges.len(), Ordering::Relaxed);
                sink(FileMatches {
                    path: path.to_owned(),
                    read_only,
                    matches: found
                        .ranges
                        .into_iter()
                        .map(|range| describe_match(&buffer, range))
                        .collect(),
                });
            }
            WalkState::Continue
        })
    });
    Ok(SearchSummary {
        files_searched: files_searched.into_inner(),
        matches: matches.into_inner(),
        skipped_unreadable: skipped_unreadable.into_inner(),
        ..SearchSummary::default()
    })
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

fn describe_match(buffer: &Buffer, range: Range<usize>) -> SearchMatch {
    let line = buffer.byte_to_line(range.start);
    let line_start = buffer.line_to_byte(line);
    let column = range.start - line_start;
    let line_text = buffer.line(line).unwrap().to_string();
    let preview = line_text.trim_end_matches('\n').to_owned();
    let preview_end = (range.end - line_start).min(preview.len());
    let matched = buffer.slice(range.clone()).unwrap().to_string();
    SearchMatch {
        range,
        line,
        column,
        preview,
        preview_match: column..preview_end,
        matched,
        replacement: None,
    }
}
