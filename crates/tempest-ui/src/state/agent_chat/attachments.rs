//! Resolve user-selected context at send time using the editor's file-size limit.

use std::{
    collections::{HashMap, hash_map::Entry},
    io,
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use tempest_agent::{confine, event::PromptPart};

use crate::state::file_policy::FILE_THRESHOLDS;

pub struct Chip<'a> {
    pub path: &'a Path,
    pub source: Source<'a>,
}

#[derive(Clone, Debug)]
pub enum Source<'a> {
    Reference,
    Dirty(&'a str),
    Selection {
        lines: RangeInclusive<usize>,
        text: &'a str,
    },
}

impl Source<'_> {
    fn priority(&self) -> u8 {
        match self {
            Self::Reference => 0,
            Self::Dirty(_) => 1,
            Self::Selection { .. } => 2,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Attachment {
    pub label: String,
    pub part: PromptPart,
    pub too_large: bool,
}

impl Attachment {
    pub fn notice(&self) -> Option<&'static str> {
        self.too_large.then_some("too large: sent as reference")
    }
}

/// Resolve on a background executor. Duplicate canonical paths keep their
/// first position, with a selection preferred over a buffer or reference.
pub fn resolve<'a>(
    project_root: &Path,
    chips: impl IntoIterator<Item = Chip<'a>>,
) -> io::Result<Vec<Attachment>> {
    let root = project_root.canonicalize()?;
    let mut paths = HashMap::<PathBuf, usize>::new();
    let mut resolved = Vec::<(PathBuf, Source<'_>)>::new();
    for chip in chips {
        let path = confine(&root, &root.join(chip.path))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let path = path.strip_prefix(&root).expect("confined path").to_owned();
        match paths.entry(path.clone()) {
            Entry::Occupied(entry) => {
                let existing = &mut resolved[*entry.get()].1;
                if chip.source.priority() > existing.priority() {
                    *existing = chip.source;
                }
            }
            Entry::Vacant(entry) => {
                entry.insert(resolved.len());
                resolved.push((path, chip.source));
            }
        }
    }
    Ok(resolved
        .into_iter()
        .map(|(path, source)| attachment(path, source))
        .collect())
}

pub(crate) fn selection_label(path: &Path, lines: &RangeInclusive<usize>) -> String {
    format!("{}:L{}–L{}", path.display(), lines.start(), lines.end())
}

fn attachment(path: PathBuf, source: Source<'_>) -> Attachment {
    let (label, text) = match source {
        Source::Reference => (path.display().to_string(), None),
        Source::Dirty(text) => (path.display().to_string(), Some(text)),
        Source::Selection { ref lines, text } => (selection_label(&path, lines), Some(text)),
    };
    let too_large = text.is_some_and(|text| text.len() as u64 > FILE_THRESHOLDS.max_file_bytes);
    let part = match text.filter(|_| !too_large) {
        Some(text) => PromptPart::FileContent {
            path,
            text: if matches!(source, Source::Selection { .. }) {
                format!("{label}\n{text}")
            } else {
                text.into()
            },
        },
        None => PromptPart::FileRef { path },
    };
    Attachment {
        label,
        part,
        too_large,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn chip(source: Source<'_>) -> Chip<'_> {
        Chip {
            path: Path::new("src/lib.rs"),
            source,
        }
    }

    #[test]
    fn a_clean_file_becomes_a_project_relative_reference() {
        let root = tempfile::tempdir().unwrap();
        let resolved = resolve(root.path(), [chip(Source::Reference)]).unwrap();
        assert_eq!(
            resolved,
            [Attachment {
                label: "src/lib.rs".into(),
                part: PromptPart::FileRef {
                    path: "src/lib.rs".into()
                },
                too_large: false,
            }]
        );
    }

    #[test]
    fn a_dirty_file_uses_the_supplied_buffer_without_reading_disk() {
        let root = tempfile::tempdir().unwrap();
        let resolved = resolve(root.path(), [chip(Source::Dirty("unsaved"))]).unwrap();
        assert_eq!(
            resolved[0].part,
            PromptPart::FileContent {
                path: "src/lib.rs".into(),
                text: "unsaved".into()
            }
        );
    }

    #[test]
    fn a_selection_carries_the_path_range_and_selected_text() {
        let root = tempfile::tempdir().unwrap();
        let resolved = resolve(
            root.path(),
            [chip(Source::Selection {
                lines: 12..=30,
                text: "selected",
            })],
        )
        .unwrap();
        assert_eq!(resolved[0].label, "src/lib.rs:L12–L30");
        assert_eq!(
            resolved[0].part,
            PromptPart::FileContent {
                path: "src/lib.rs".into(),
                text: "src/lib.rs:L12–L30\nselected".into()
            }
        );
    }

    #[test]
    fn oversized_content_falls_back_to_a_reference_with_a_notice() {
        let root = tempfile::tempdir().unwrap();
        let text = "x".repeat(FILE_THRESHOLDS.max_file_bytes as usize + 1);
        let resolved = resolve(root.path(), [chip(Source::Dirty(&text))]).unwrap();
        assert_eq!(
            resolved[0].part,
            PromptPart::FileRef {
                path: "src/lib.rs".into()
            }
        );
        assert_eq!(resolved[0].notice(), Some("too large: sent as reference"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_root_produces_relative_labels_and_collapses_aliases() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("project");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "disk").unwrap();
        let alias = parent.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let canonical = root.join("src/lib.rs");
        let resolved = resolve(
            &alias,
            [
                chip(Source::Reference),
                Chip {
                    path: &canonical,
                    source: Source::Dirty("unsaved"),
                },
                chip(Source::Selection {
                    lines: 2..=3,
                    text: "selected",
                }),
            ],
        )
        .unwrap();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].label, "src/lib.rs:L2–L3");
    }

    #[test]
    fn a_path_outside_the_root_is_refused() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("project");
        fs::create_dir(&root).unwrap();
        let outside = Chip {
            path: Path::new("../other.rs"),
            source: Source::Dirty("unsaved"),
        };
        assert_eq!(
            resolve(&root, [outside]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
