//! Convert reference locations into the same indexed rows used by text search.
use super::{
    find_results::{Anchor, FileNode, GroupKind, Occurrence, UsageValidity},
    lsp::{UsageTarget, byte_ranges},
};
use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hasher},
    ops::Range,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempest_project::{DocumentKey, read_bounded};
use tempest_syntax::{UsageKind, usage_kinds};
use tempest_text::Buffer;

pub const USAGE_PAGE: usize = 100;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const PREVIEW_BYTES: usize = 256;

#[derive(Clone, Debug)]
pub struct UsageQuery {
    pub symbol: String,
    pub origin: DocumentKey,
    pub byte: usize,
    pub scope: Scope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Project,
    AllPlaces,
}

impl Scope {
    pub(crate) fn cycle(self) -> Self {
        match self {
            Self::Project => Self::AllPlaces,
            Self::AllPlaces => Self::Project,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Project => "Project files",
            Self::AllPlaces => "All places",
        }
    }
}

pub struct UsageFile {
    pub path: Arc<Path>,
    pub label: Arc<str>,
    pub in_project: bool,
    pub usages: Vec<Occurrence>,
}

pub fn classify(
    targets: Vec<UsageTarget>,
    symbol: &str,
    open: &HashMap<DocumentKey, Buffer>,
    root: &Path,
    cancelled: &AtomicBool,
) -> Vec<UsageFile> {
    classify_with_spellings(targets, symbol, open, root, cancelled, &HashMap::new())
}

pub(crate) type AliasUsageSpellings =
    HashMap<std::path::PathBuf, HashMap<tempest_lsp::sync::Range, Arc<str>>>;

pub(crate) fn classify_with_spellings(
    targets: Vec<UsageTarget>,
    symbol: &str,
    open: &HashMap<DocumentKey, Buffer>,
    root: &Path,
    cancelled: &AtomicBool,
    spellings: &AliasUsageSpellings,
) -> Vec<UsageFile> {
    let mut files = BTreeMap::new();
    for target in targets {
        files
            .entry(target.key.path().to_owned())
            .or_insert_with(Vec::new)
            .push(target);
    }
    files
        .into_iter()
        .take_while(|_| !cancelled.load(Ordering::Relaxed))
        .map(|(path, mut targets)| {
            let relative = path.strip_prefix(root).ok();
            let in_project = relative.is_some_and(|path| {
                !path
                    .components()
                    .any(|part| part.as_os_str() == "node_modules")
            });
            let label = Arc::from(relative.unwrap_or(&path).to_string_lossy().as_ref());
            let buffer = open.get(&targets[0].key).map(Buffer::snapshot).or_else(|| {
                let bytes = read_bounded(&path, MAX_FILE_BYTES).ok()?;
                Some(Buffer::new(std::str::from_utf8(&bytes).ok()?))
            });
            let alias_rows = spellings.get(&path).and_then(|expected| {
                Some((expected, buffer.as_ref()?.snapshot(), targets[0].encoding))
            });
            let usages = if let Some(buffer) = buffer {
                classify_file(&path, &buffer, &targets, symbol)
            } else {
                targets.sort_unstable_by_key(|target| {
                    let range = target.range;
                    (
                        range.start.line,
                        range.start.character,
                        range.end.line,
                        range.end.character,
                    )
                });
                targets.dedup_by_key(|target| target.range);
                targets
                    .into_iter()
                    .enumerate()
                    .map(|(ordinal, target)| Occurrence {
                        range: ordinal..ordinal,
                        line: target.range.start.line,
                        column: target.range.start.character,
                        preview: Arc::from(""),
                        preview_match: 0..0,
                        matched: Arc::from(""),
                        replacement: None,
                        truncated: false,
                        kind: None,
                        anchor: Anchor {
                            line_hash: 0,
                            ordinal,
                        },
                        usage_validity: UsageValidity::Unreadable,
                    })
                    .collect()
            };
            let mut usages = usages;
            if let Some((expected, buffer, encoding)) = alias_rows {
                let (positions, spellings): (Vec<_>, Vec<_>) = expected
                    .iter()
                    .map(|(&range, spelling)| (range, spelling))
                    .unzip();
                let by_range = byte_ranges(&buffer, encoding, &positions)
                    .into_iter()
                    .zip(spellings)
                    .collect::<HashMap<_, _>>();
                for usage in &mut usages {
                    if let Some(&spelling) = by_range.get(&usage.range) {
                        usage.usage_validity =
                            if usage_matches(&buffer, usage.range.clone(), spelling) {
                                UsageValidity::Current
                            } else {
                                UsageValidity::Stale
                            };
                        usage.matched = spelling.clone();
                    }
                }
            }
            UsageFile {
                path: Arc::from(path),
                label,
                in_project,
                usages,
            }
        })
        .collect()
}

fn classify_file(
    path: &Path,
    buffer: &Buffer,
    targets: &[UsageTarget],
    symbol: &str,
) -> Vec<Occurrence> {
    let positions = targets
        .iter()
        .map(|target| target.range)
        .collect::<Vec<_>>();
    let mut ranges = byte_ranges(buffer, targets[0].encoding, &positions);
    ranges.sort_unstable_by_key(|range| (range.start, range.end));
    ranges.dedup();
    let kinds = usage_kinds(path, buffer, &ranges);
    let mut last_line = None;
    let mut line_hash = 0;
    let mut ordinal = 0;
    ranges
        .into_iter()
        .zip(kinds)
        .map(|(range, kind)| {
            let line = buffer.byte_to_line(range.start);
            if last_line == Some(line) {
                ordinal += 1;
            } else {
                last_line = Some(line);
                ordinal = 0;
                let mut hasher = DefaultHasher::new();
                hasher.write(buffer.line(line).unwrap().to_string().trim().as_bytes());
                line_hash = hasher.finish();
            }
            let (preview, preview_match) = preview(buffer, &range, PREVIEW_BYTES);
            let matched_end = floor_boundary(buffer, (range.start + PREVIEW_BYTES).min(range.end));
            Occurrence {
                line,
                column: range.start - buffer.line_to_byte(line),
                preview,
                preview_match,
                matched: Arc::from(buffer.slice(range.start..matched_end).unwrap().to_string()),
                replacement: None,
                truncated: matched_end < range.end,
                kind,
                anchor: Anchor { line_hash, ordinal },
                usage_validity: if usage_matches(buffer, range.clone(), symbol) {
                    UsageValidity::Current
                } else {
                    UsageValidity::Stale
                },
                range,
            }
        })
        .collect()
}

pub(crate) fn usage_matches(buffer: &Buffer, range: Range<usize>, symbol: &str) -> bool {
    range.len() == symbol.len()
        && buffer
            .slice(range)
            .is_ok_and(|text| text.chunks().flat_map(str::bytes).eq(symbol.bytes()))
}

pub fn preview(buffer: &Buffer, range: &Range<usize>, limit: usize) -> (Arc<str>, Range<usize>) {
    let line = buffer.byte_to_line(range.start);
    let line_start = buffer.line_to_byte(line);
    let line_end = buffer.line_to_byte(line + 1) - usize::from(line + 1 < buffer.line_count());
    let match_end = line_end.min(range.end);
    let leading = limit.saturating_sub(match_end - range.start) / 2;
    let mut start = range
        .start
        .saturating_sub(leading)
        .min(line_end.saturating_sub(limit))
        .max(line_start);
    while !buffer.is_char_boundary(start) {
        start += 1;
    }
    let end = floor_boundary(buffer, start.saturating_add(limit).min(line_end));
    (
        Arc::from(buffer.slice(start..end).unwrap().to_string()),
        range.start.min(end) - start..match_end.min(end) - start,
    )
}

fn floor_boundary(buffer: &Buffer, mut byte: usize) -> usize {
    while !buffer.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

pub fn groups(files: &[UsageFile], scope: Scope) -> Vec<(GroupKind, FileNode)> {
    let mut groups = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for file in files
        .iter()
        .filter(|file| scope == Scope::AllPlaces || file.in_project)
    {
        let mut by_kind = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for usage in &file.usages {
            let index = match usage.kind {
                Some(UsageKind::Read) => 0,
                Some(UsageKind::Write) => 1,
                Some(UsageKind::Import) => 2,
                None => 3,
            };
            by_kind[index].push(usage.clone());
        }
        for (group, usages) in groups.iter_mut().zip(by_kind) {
            if !usages.is_empty() {
                group.push(FileNode {
                    path: file.path.clone(),
                    label: file.label.clone(),
                    expanded: true,
                    read_only: true,
                    fingerprint: None,
                    overlay_version: None,
                    unavailable_open: None,
                    occurrences: usages,
                });
            }
        }
    }
    [
        GroupKind::Read,
        GroupKind::Write,
        GroupKind::Import,
        GroupKind::Other,
    ]
    .into_iter()
    .zip(groups)
    .flat_map(|(kind, files)| files.into_iter().map(move |file| (kind, file)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_lsp::lifecycle::Encoding;

    fn write(root: &Path, name: &str, text: &str) -> DocumentKey {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        DocumentKey::new(path).unwrap()
    }

    fn target(key: &DocumentKey, text: &str, byte: usize) -> UsageTarget {
        let encoding = Encoding::Utf16;
        let buffer = Buffer::new(text);
        UsageTarget {
            key: key.clone(),
            range: tempest_lsp::sync::Range {
                start: encoding.position(&buffer, byte),
                end: encoding.position(&buffer, byte + "count".len()),
            },
            encoding,
        }
    }

    #[test]
    fn open_and_closed_files_classify_the_same_way_and_group_by_kind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let text = "import { count } from './source';\ncount += 1;\nconsole.log(count);\n";
        let key = write(&root, "uses.ts", text);
        let targets = text
            .match_indices("count")
            .map(|(byte, _)| target(&key, text, byte))
            .collect::<Vec<_>>();
        let open = HashMap::from([(key, Buffer::new(text))]);
        for open in [open, HashMap::new()] {
            let files = classify(
                targets.clone(),
                "count",
                &open,
                &root,
                &AtomicBool::new(false),
            );
            let tree = groups(&files, Scope::Project);
            assert_eq!(
                tree.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
                [GroupKind::Read, GroupKind::Write, GroupKind::Import]
            );
            for ((_, file), (kind, line)) in tree.iter().zip([
                (UsageKind::Read, 2),
                (UsageKind::Write, 1),
                (UsageKind::Import, 0),
            ]) {
                assert_eq!(file.occurrences.len(), 1);
                let usage = &file.occurrences[0];
                assert_eq!((usage.kind, usage.line), (Some(kind), line));
                assert_eq!(&usage.preview[usage.preview_match.clone()], "count");
            }
        }
    }

    #[test]
    fn unsaved_text_maps_utf16_and_collapses_duplicate_locations() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let key = write(&root, "uses.ts", "old");
        let text = "/* tiếng 😀 */ count++";
        let byte = text.find("count").unwrap();
        let usage = target(&key, text, byte);
        assert_ne!(usage.range.start.character, byte);
        let files = classify(
            vec![usage.clone(), usage],
            "count",
            &HashMap::from([(key, Buffer::new(text))]),
            &root,
            &AtomicBool::new(false),
        );
        let [occurrence] = files[0].usages.as_slice() else {
            panic!("expected one usage")
        };
        assert_eq!(occurrence.range, byte..byte + 5);
        assert_eq!(occurrence.kind, Some(UsageKind::Write));
        assert_eq!(occurrence.preview.as_ref(), text);
    }

    #[test]
    fn files_without_grammars_or_readable_source_list_plain_usages() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let text = "count count";
        let unknown = write(&root, "notes.txt", text);
        let gone = write(&root, "gone.ts", text);
        let large = write(&root, "large.ts", text);
        std::fs::remove_file(gone.path()).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(large.path())
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        let files = classify(
            [&unknown, &gone, &large]
                .into_iter()
                .flat_map(|key| [target(key, text, 0), target(key, text, 6)])
                .collect(),
            "count",
            &HashMap::new(),
            &root,
            &AtomicBool::new(false),
        );
        let tree = groups(&files, Scope::AllPlaces);
        assert_eq!(tree.len(), 3);
        for (kind, file) in tree {
            assert_eq!(kind, GroupKind::Other);
            assert_eq!(file.occurrences.len(), 2);
            assert_ne!(file.occurrences[0].range, file.occurrences[1].range);
            for usage in file.occurrences {
                assert_eq!(usage.kind, None);
                assert_eq!(
                    usage.preview.is_empty(),
                    file.path.as_ref() != unknown.path()
                );
                assert_eq!(
                    usage.usage_validity == UsageValidity::Unreadable,
                    usage.preview.is_empty()
                );
            }
        }
    }

    #[test]
    fn project_scope_excludes_dependencies_and_external_files() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let root = parent.join("project");
        let text = "count;";
        let targets = [
            write(&root, "uses.ts", text),
            write(&root, "node_modules/lib/uses.ts", text),
            write(&parent, "external.ts", text),
        ]
        .iter()
        .map(|key| target(key, text, 0))
        .collect::<Vec<_>>();
        let cancelled = AtomicBool::new(false);
        let files = classify(targets.clone(), "count", &HashMap::new(), &root, &cancelled);
        assert_eq!(groups(&files, Scope::Project).len(), 1);
        assert_eq!(groups(&files, Scope::AllPlaces).len(), 3);
        cancelled.store(true, Ordering::Relaxed);
        assert!(classify(targets, "count", &HashMap::new(), &root, &cancelled).is_empty());
    }

    #[test]
    fn preview_bounds_a_long_line_on_character_boundaries() {
        let text = format!("{}count{}", "ế😀".repeat(200), "ế😀".repeat(200));
        let buffer = Buffer::new(&text);
        let start = text.find("count").unwrap();
        let (preview, matched) = preview(&buffer, &(start..start + 5), PREVIEW_BYTES);
        assert!(preview.len() <= PREVIEW_BYTES);
        assert_eq!(&preview[matched], "count");
    }
}

pub(crate) struct PopupSession {
    pub query: UsageQuery,
    pub status: PopupStatus,
    pub files: Arc<[UsageFile]>,
    pub shown: usize,
    pub capped: bool,
    pub incomplete: bool,
}

pub(crate) enum PopupStatus {
    Analysing,
    Loading,
    Ready,
    Empty,
    Unsupported,
    Failed(String),
}

impl PopupStatus {
    pub(crate) fn message(&self) -> Option<&str> {
        match self {
            Self::Analysing => Some("Analysing…"),
            Self::Loading => Some("Finding usages…"),
            Self::Ready => None,
            Self::Empty => Some("No usages found"),
            Self::Unsupported => Some("Find usages is not supported by this server"),
            Self::Failed(message) => Some(message),
        }
    }
}

pub(crate) enum PopupRow {
    Usage { file: usize, occurrence: usize },
    More(usize),
}

pub(crate) fn popup_rows(session: &PopupSession) -> Vec<PopupRow> {
    let mut rows = Vec::new();
    let mut remaining = 0;
    for (file, entry) in session.files.iter().enumerate() {
        if session.query.scope == Scope::Project && !entry.in_project {
            continue;
        }
        let count = entry.usages.len().min(session.shown - rows.len());
        rows.extend((0..count).map(|occurrence| PopupRow::Usage { file, occurrence }));
        remaining += entry.usages.len() - count;
    }
    if remaining > 0 {
        rows.push(PopupRow::More(remaining));
    }
    rows
}

pub(crate) fn usage_expected_spelling(usage: &Occurrence, query: Arc<str>) -> Arc<str> {
    if usage.usage_validity == UsageValidity::Current && usage.matched.len() == usage.range.len() {
        usage.matched.clone()
    } else {
        query
    }
}
