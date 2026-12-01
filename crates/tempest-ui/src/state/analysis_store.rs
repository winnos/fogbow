//! Versioned per-project analysis preferences and ordered publication.
use super::analysis::Level;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

const VERSION: u64 = 1;
const MAX_LEVELS: usize = 1_000;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    pub power_save: bool,
    /// Non-default levels in the order they were set, oldest first.
    pub levels: Vec<(String, Level)>,
}

impl Stored {
    fn normalize(&mut self) {
        self.levels
            .retain(|(key, level)| *level != Level::All && is_relative(key));
        self.levels
            .drain(..self.levels.len().saturating_sub(MAX_LEVELS));
    }
}

#[derive(Serialize, Deserialize)]
struct StoreFile {
    version: u64,
    root: String,
    #[serde(flatten)]
    stored: Stored,
}

pub struct Writer {
    root: String,
    path: PathBuf,
    publication: Mutex<Publication>,
}

#[derive(Default)]
struct Publication {
    generation: u64,
    saved: bool,
}

impl Writer {
    /// The caller supplies the canonical project root.
    pub fn load(directory: &Path, root: &Path) -> (Self, Option<Stored>) {
        let writer = Self {
            root: root.to_string_lossy().into_owned(),
            path: directory
                .join("analysis/v1")
                .join(format!("{}.json", tempest_project::path_key(root))),
            publication: Mutex::default(),
        };
        let saved = writer.read();
        (writer, saved)
    }

    fn read(&self) -> Option<Stored> {
        let bytes = fs::read(&self.path).ok()?;
        let file: StoreFile = serde_json::from_slice(&bytes).ok()?;
        if file.version != VERSION || file.root != self.root {
            return None;
        }
        let mut stored = file.stored;
        stored.normalize();
        Some(stored)
    }

    pub fn write(&self, generation: u64, stored: &Stored) -> io::Result<()> {
        // Hold the lock through publication so a delayed save cannot undo a flush.
        let mut publication = self.publication.lock().unwrap();
        if generation < publication.generation
            || generation == publication.generation && publication.saved
        {
            return Ok(());
        }
        *publication = Publication {
            generation,
            saved: false,
        };
        let mut stored = stored.clone();
        stored.normalize();
        let bytes = serde_json::to_vec(&StoreFile {
            version: VERSION,
            root: self.root.clone(),
            stored,
        })?;
        fs::create_dir_all(self.path.parent().expect("analysis path has a parent"))?;
        tempest_project::atomic::write(&self.path, &bytes)?;
        publication.saved = true;
        Ok(())
    }
}

fn is_relative(key: &str) -> bool {
    !key.is_empty()
        && Path::new(key)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// Find keys to check against the live policy when a background scan finishes.
pub fn missing(root: &Path, keys: &[String]) -> Vec<String> {
    keys.iter()
        .filter(|key| {
            if !is_relative(key) {
                return true;
            }
            match fs::metadata(root.join(key)) {
                Ok(metadata) => !metadata.is_file(),
                Err(error) => matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ),
            }
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Stored, Writer, missing};
    use crate::state::analysis::{AnalysisPolicy, Level};
    use serde_json::{Value, json};
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    fn state_path(directory: &Path, root: &Path) -> PathBuf {
        directory
            .join("analysis/v1")
            .join(format!("{}.json", tempest_project::path_key(root)))
    }

    #[test]
    fn a_stored_file_round_trips_and_keeps_only_non_default_levels() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, saved) = Writer::load(temp.path(), &root);
        assert!(saved.is_none());
        writer
            .write(
                0,
                &Stored {
                    power_save: true,
                    levels: vec![
                        ("src/z.ts".into(), Level::Syntax),
                        ("src/default.ts".into(), Level::All),
                        ("src/a.ts".into(), Level::None),
                    ],
                },
            )
            .unwrap();

        let path = state_path(temp.path(), &root);
        let contents: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            contents,
            json!({
                "version": 1,
                "root": root.to_string_lossy(),
                "powerSave": true,
                "levels": [["src/z.ts", "syntax"], ["src/a.ts", "none"]],
            })
        );
        let (_, saved) = Writer::load(temp.path(), &root);
        let saved = saved.unwrap();
        assert!(saved.power_save);
        assert_eq!(
            saved.levels,
            [
                ("src/z.ts".into(), Level::Syntax),
                ("src/a.ts".into(), Level::None),
            ]
        );
    }

    #[test]
    fn a_wrong_version_or_corrupt_file_loads_as_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let path = state_path(temp.path(), &root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let newer =
            json!({"version": 2, "root": root.to_string_lossy(), "powerSave": true, "levels": []});
        for data in [newer.to_string().as_bytes(), b"{", b"{}"] {
            fs::write(&path, data).unwrap();
            let (_, saved) = Writer::load(temp.path(), &root);
            assert!(saved.is_none());
        }
        let (writer, _) = Writer::load(temp.path(), &root);
        writer
            .write(
                1,
                &Stored {
                    power_save: true,
                    levels: vec![],
                },
            )
            .unwrap();
        let (_, saved) = Writer::load(temp.path(), &root);
        assert!(saved.unwrap().power_save);
    }

    #[test]
    fn an_older_generation_never_overwrites_a_newer_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = Writer::load(temp.path(), &root);
        writer
            .write(
                2,
                &Stored {
                    power_save: true,
                    levels: vec![],
                },
            )
            .unwrap();
        writer
            .write(
                1,
                &Stored {
                    power_save: false,
                    levels: vec![],
                },
            )
            .unwrap();
        let (_, saved) = Writer::load(temp.path(), &root);
        assert!(saved.unwrap().power_save);
    }

    #[test]
    fn entries_for_missing_files_are_reported() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/keep.ts"), "").unwrap();
        let keys = [
            "src/keep.ts".into(),
            "src/gone.ts".into(),
            "gone/path.ts".into(),
        ];
        assert_eq!(missing(temp.path(), &keys), ["src/gone.ts", "gone/path.ts"]);
    }

    #[test]
    fn the_cap_drops_the_oldest_level() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut policy = AnalysisPolicy::default();
        for index in (0..1002).rev() {
            policy.set_level(&format!("src/{index:04}.ts"), Level::Syntax);
        }
        // Updating a level moves the entry to the newest end.
        policy.set_level("src/1001.ts", Level::None);
        let (writer, _) = Writer::load(temp.path(), &root);
        writer
            .write(
                1,
                &Stored {
                    power_save: false,
                    levels: policy.levels(),
                },
            )
            .unwrap();
        let path = state_path(temp.path(), &root);
        let contents: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let written = contents["levels"].as_array().unwrap();
        assert_eq!(written.len(), 1000);
        assert_eq!(written.first().unwrap(), &json!(["src/0998.ts", "syntax"]));
        assert_eq!(written.last().unwrap(), &json!(["src/1001.ts", "none"]));
        let (_, saved) = Writer::load(temp.path(), &root);
        assert_eq!(saved.unwrap().levels.len(), 1000);
    }
}
