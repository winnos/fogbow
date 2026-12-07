//! Claude edit previews and the disk versions they were based on.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tempest_project::read_bounded;

use crate::{event::ProposedEdit, ndjson::MAX_LINE_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    InvalidInput,
    Stale,
    TooLarge,
}

/// Compute a preview from the tool input and the exact on-disk text.
/// Missing files are distinct from present empty files.
pub fn propose(
    name: &str,
    input: &Value,
    disk: Option<&str>,
) -> Result<Option<ProposedEdit>, EditError> {
    if !supports(name) {
        return Ok(None);
    }

    let path = input["file_path"]
        .as_str()
        .filter(|path| !path.is_empty())
        .ok_or(EditError::InvalidInput)?;
    let new_text = match name {
        "Write" => input["content"]
            .as_str()
            .ok_or(EditError::InvalidInput)?
            .to_owned(),
        "Edit" => replace(disk.ok_or(EditError::Stale)?, input)?,
        "MultiEdit" => {
            let edits = input["edits"].as_array().ok_or(EditError::InvalidInput)?;
            let mut text = disk.ok_or(EditError::Stale)?.to_owned();
            for edit in edits {
                text = replace(&text, edit)?;
            }
            text
        }
        _ => unreachable!("unsupported edit tool"),
    };
    if new_text.len() > MAX_LINE_BYTES {
        return Err(EditError::TooLarge);
    }
    Ok(Some(ProposedEdit {
        path: path.into(),
        old_text: disk.map(str::to_owned),
        new_text,
    }))
}

fn replace(text: &str, edit: &Value) -> Result<String, EditError> {
    let old = edit["old_string"].as_str().ok_or(EditError::InvalidInput)?;
    let new = edit["new_string"].as_str().ok_or(EditError::InvalidInput)?;
    let replace_all = match &edit["replace_all"] {
        Value::Null => false,
        value => value.as_bool().ok_or(EditError::InvalidInput)?,
    };
    let matches = if replace_all {
        text.matches(old).count()
    } else {
        text.matches(old).take(2).count()
    };
    if matches == 0 || (matches > 1 && !replace_all) {
        return Err(EditError::Stale);
    }

    let unchanged = text.len() - old.len() * matches;
    if unchanged.saturating_add(new.len().saturating_mul(matches)) > MAX_LINE_BYTES {
        return Err(EditError::TooLarge);
    }
    Ok(text.replacen(old, new, matches))
}

pub(super) fn supports(name: &str) -> bool {
    matches!(name, "Edit" | "Write" | "MultiEdit")
}

pub(super) fn reads_path(name: &str) -> bool {
    matches!(name, "Read" | "Glob" | "Grep" | "NotebookRead" | "LS")
}

pub(super) fn tool_path<'a>(name: &str, input: &'a Value) -> Option<&'a Path> {
    let key = match name {
        "Read" | "Edit" | "Write" | "MultiEdit" => "file_path",
        "Glob" | "Grep" | "LS" => "path",
        "NotebookRead" | "NotebookEdit" => "notebook_path",
        _ => return None,
    };
    input[key]
        .as_str()
        .filter(|path| !path.is_empty())
        .map(Path::new)
}

pub(super) fn project_path(root: &Path, path: &Path) -> Option<PathBuf> {
    crate::confine(root, path).ok()
}

pub(super) fn relative_path(root: &Path, canonical: &Path) -> PathBuf {
    canonical
        .strip_prefix(root)
        .expect("confined Claude path")
        .to_owned()
}

pub(crate) fn file_text(path: &Path) -> io::Result<Option<String>> {
    match read_bounded(path, MAX_LINE_BYTES as u64) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Base {
    File {
        canonical: PathBuf,
        hash: Option<[u8; 32]>,
    },
    Outside,
    Unavailable,
}

impl Base {
    pub(super) fn current(root: &Path, path: &Path) -> (Self, Option<String>) {
        let Some(canonical) = project_path(root, path) else {
            return (Self::Outside, None);
        };
        let Ok(text) = file_text(&canonical) else {
            return (Self::Unavailable, None);
        };
        let hash = text
            .as_ref()
            .map(|text| Sha256::digest(text.as_bytes()).into());
        (Self::File { canonical, hash }, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PATH: &str = "/fixture/example.txt";

    fn edit(old: &str, new: &str, all: bool) -> Value {
        json!({"file_path":PATH,"old_string":old,"new_string":new,"replace_all":all})
    }

    #[test]
    fn replaces_one_exact_occurrence() {
        let from = "first\nbefore\nlast\n";
        let preview = propose("Edit", &edit("before", "after", false), Some(from))
            .unwrap()
            .unwrap();
        assert_eq!(
            preview,
            ProposedEdit {
                path: PATH.into(),
                old_text: Some(from.into()),
                new_text: "first\nafter\nlast\n".into(),
            }
        );
    }

    #[test]
    fn replaces_all_exact_occurrences() {
        let preview = propose("Edit", &edit("one", "two", true), Some("one one"))
            .unwrap()
            .unwrap();
        assert_eq!(preview.new_text, "two two");
    }

    #[test]
    fn missing_or_ambiguous_matches_are_stale() {
        let input = edit("one", "two", false);
        for from in [None, Some(""), Some("one one")] {
            assert_eq!(propose("Edit", &input, from), Err(EditError::Stale));
        }
    }

    #[test]
    fn multi_edit_applies_in_order_against_each_previous_result() {
        let input = json!({"file_path":PATH,"edits":[
            {"old_string":"first","new_string":"second"},
            {"old_string":"second","new_string":"third"},
            {"old_string":"third","new_string":"last","replace_all":true},
        ]});
        let preview = propose("MultiEdit", &input, Some("first third"))
            .unwrap()
            .unwrap();
        assert_eq!(preview.old_text.as_deref(), Some("first third"));
        assert_eq!(preview.new_text, "last last");
    }

    #[test]
    fn failed_multi_edit_returns_no_partial_preview() {
        let input = json!({"file_path":PATH,"edits":[
            {"old_string":"first","new_string":"second"},
            {"old_string":"missing","new_string":"third"},
        ]});
        assert_eq!(
            propose("MultiEdit", &input, Some("first")),
            Err(EditError::Stale)
        );
    }

    #[test]
    fn write_distinguishes_new_files_from_existing_files() {
        let input = json!({"file_path":PATH,"content":"after"});
        for disk in [None, Some(""), Some("before")] {
            let preview = propose("Write", &input, disk).unwrap().unwrap();
            assert_eq!(preview.old_text.as_deref(), disk);
            assert_eq!(preview.new_text, "after");
        }
    }

    #[test]
    fn notebook_and_non_edit_tools_have_no_proposal() {
        for name in ["NotebookEdit", "Bash"] {
            assert_eq!(propose(name, &Value::Null, None), Ok(None));
        }
    }

    #[test]
    fn replacements_cannot_expand_beyond_the_preview_limit() {
        let input = edit("a", "aaaaaaaa", true);
        let disk = "a".repeat(MAX_LINE_BYTES / 8 + 1);
        assert_eq!(
            propose("Edit", &input, Some(&disk)),
            Err(EditError::TooLarge)
        );
    }

    #[test]
    fn fingerprint_distinguishes_missing_empty_and_changed_files() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let path = root.join("example.txt");
        let (missing, _) = Base::current(&root, &path);
        std::fs::write(&path, "").unwrap();
        let (empty, _) = Base::current(&root, &path);
        std::fs::write(&path, "abc").unwrap();
        let (filled, _) = Base::current(&root, &path);
        std::fs::write(&path, "def").unwrap();
        let (changed, _) = Base::current(&root, &path);
        assert!(missing != empty && empty != filled && filled != changed);
    }
}
