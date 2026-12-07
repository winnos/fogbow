//! Versioned per-project dock preferences and ordered publication.
use super::{
    dock::{DocksLayout, Side, TOOL_WINDOWS, ToolWindowId},
    view_mode::ViewMode,
};
use serde_json::{Map, Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

const VERSION: u64 = 1;

pub(crate) struct LayoutWriter {
    root: PathBuf,
    path: PathBuf,
    unknown_moves: Map<String, Value>,
    unknown_active: [Option<String>; 3],
    publication: Mutex<Publication>,
}

#[derive(Default)]
struct Publication {
    generation: u64,
    saved: bool,
}

fn window_id(id: &str) -> Option<ToolWindowId> {
    TOOL_WINDOWS
        .iter()
        .find(|spec| spec.target.strip_prefix("dock-tab-") == Some(id))
        .map(|spec| spec.id)
}

fn stable_id(id: ToolWindowId) -> &'static str {
    TOOL_WINDOWS
        .iter()
        .find(|spec| spec.id == id)
        .and_then(|spec| spec.target.strip_prefix("dock-tab-"))
        .expect("tool window targets start with dock-tab-")
}

impl LayoutWriter {
    /// The caller supplies a canonical project path. Some(layout) also covers
    /// unreadable or unsupported files, which take precedence over inheritance.
    pub(crate) fn load(
        directory: &Path,
        root: &Path,
        mut defaults: DocksLayout,
    ) -> (Self, Option<DocksLayout>) {
        let mut writer = Self {
            root: root.to_owned(),
            path: directory
                .join("layout/v1")
                .join(format!("{}.json", tempest_project::path_key(root))),
            unknown_moves: Map::new(),
            unknown_active: Default::default(),
            publication: Mutex::default(),
        };
        let file = match fs::read(&writer.path) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes).ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return (writer, None),
            Err(error) => {
                eprintln!("Could not read dock layout: {error}");
                None
            }
        };
        if let Some(file) = file.filter(|file| file["version"].as_u64() == Some(VERSION)) {
            writer.restore(&file, &mut defaults);
        }
        (writer, Some(defaults))
    }

    fn restore(&mut self, file: &Value, layout: &mut DocksLayout) {
        let moved = file["moved"].as_object();
        // Older layouts omitted Bookmarks when it was in its original left group.
        if moved.is_none_or(|moved| !moved.contains_key(stable_id(ToolWindowId::Bookmarks))) {
            layout
                .placements
                .push((ToolWindowId::Bookmarks, Side::Left));
        }
        if let Some(moved) = moved {
            for (id, target) in moved {
                if let Some(id) = window_id(id) {
                    if let Some(side) = target
                        .as_str()
                        .and_then(|name| Side::ALL.into_iter().find(|s| s.name() == name))
                        .filter(|&side| side != super::dock::Docks::default_side(id))
                    {
                        layout.placements.push((id, side));
                    }
                } else {
                    self.unknown_moves.insert(id.clone(), target.clone());
                }
            }
        }
        for side in Side::ALL {
            let row = &file["docks"][side.name()];
            let dock = &mut layout.sides[side.index()];
            if let Some(visible) = row["visible"].as_bool() {
                dock.visible = visible;
            }
            if let Some(size) = row["size"]
                .as_f64()
                .map(|size| size as f32)
                .filter(|size| size.is_finite() && *size >= 0.)
            {
                dock.extent = size;
                // Older layouts stored only the size. Preserve it on restore.
                dock.default_extent = row["sizeIsDefault"].as_bool() == Some(true);
            }
            if let Some(id) = row["active"].as_str() {
                dock.active = window_id(id);
                if dock.active.is_none() {
                    dock.preserve_unknown_active = true;
                    self.unknown_active[side.index()] = Some(id.to_owned());
                }
            }
        }
        layout.maximized = file["docks"]["bottom"]["maximized"].as_bool() == Some(true);
        let view = &file["view"];
        let mode = view["mode"].as_str();
        layout.view_mode = ViewMode::restore(mode);
        layout.view_full_screen = mode == Some("full-screen")
            || mode == Some("distraction-free") && view["fullScreen"].as_bool() == Some(true);
    }

    fn encode(&self, layout: &DocksLayout) -> Value {
        let mut docks = Map::new();
        for side in Side::ALL {
            let dock = &layout.sides[side.index()];
            let active = self.unknown_active[side.index()]
                .as_deref()
                .filter(|_| dock.preserve_unknown_active)
                .or_else(|| dock.active.map(stable_id));
            let mut row = json!({ "visible": dock.visible, "size": dock.extent, "active": active });
            if side == Side::Bottom {
                row["maximized"] = json!(layout.maximized && dock.visible);
            } else if dock.default_extent {
                row["sizeIsDefault"] = json!(true);
            }
            docks.insert(side.name().into(), row);
        }
        let mut moved = self.unknown_moves.clone();
        // Write the new default explicitly so it survives reopening a v1 layout.
        moved.insert(
            stable_id(ToolWindowId::Bookmarks).into(),
            json!(super::dock::Docks::default_side(ToolWindowId::Bookmarks).name()),
        );
        for &(id, side) in &layout.placements {
            moved.insert(stable_id(id).into(), json!(side.name()));
        }
        let mut view = json!({ "mode": layout.view_mode.persisted_name() });
        if layout.view_full_screen {
            match layout.view_mode {
                ViewMode::Normal => view["mode"] = json!("full-screen"),
                ViewMode::DistractionFree => view["fullScreen"] = json!(true),
                ViewMode::Zen | ViewMode::Presentation => (),
            }
        }
        json!({
            "version": VERSION,
            "root": self.root.to_string_lossy(),
            "docks": docks,
            "moved": moved,
            "view": view,
        })
    }

    pub(crate) fn write(&self, generation: u64, layout: &DocksLayout) -> io::Result<()> {
        // Hold the lock through the atomic rename. A synchronous flush either
        // follows the older rename or publishes first and supersedes it.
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
        let bytes = serde_json::to_vec(&self.encode(layout))?;
        fs::create_dir_all(self.path.parent().expect("layout path has a parent"))?;
        tempest_project::atomic::write(&self.path, &bytes)?;
        publication.saved = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{dock::Docks, focus::FocusState};

    fn docks() -> Docks {
        Docks::new(248., 304.)
    }

    fn load(dir: &Path, root: &Path) -> (LayoutWriter, Option<DocksLayout>) {
        LayoutWriter::load(dir, root, docks().layout(|_| true))
    }

    fn seed(writer: &LayoutWriter, data: &[u8]) {
        fs::create_dir_all(writer.path.parent().unwrap()).unwrap();
        fs::write(&writer.path, data).unwrap();
    }

    #[test]
    fn a_layout_round_trips_through_the_v1_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, saved) = load(temp.path(), &root);
        assert!(saved.is_none());
        let mut dock = docks();
        let mut focus = FocusState::default();
        dock.move_to(ToolWindowId::NpmScripts, Side::Left, &mut focus, |_| true);
        dock.show(ToolWindowId::Run, &mut focus, |_| true);
        dock.set_maximized(true);
        let layout = dock.layout(|_| true);
        writer.write(1, &layout).unwrap();

        let (_, saved) = load(temp.path(), &root);
        let mut restarted = docks();
        restarted.restore(saved.unwrap(), |_| true);
        assert_eq!(restarted.layout(|_| true), layout);
        let contents: Value = serde_json::from_slice(&fs::read(&writer.path).unwrap()).unwrap();
        assert_eq!(contents["docks"]["left"]["active"], "npm-scripts");
        assert_eq!(contents["docks"]["bottom"]["maximized"], true);
        assert_eq!(
            contents["moved"],
            json!({ "npm-scripts": "left", "bookmarks": "bottom" })
        );
    }

    #[test]
    fn a_corrupt_or_newer_file_reads_as_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        for data in [
            &b"{"[..],
            br#"{"version":2,"docks":{"left":{"visible":false}}}"#,
        ] {
            seed(&writer, data);
            let (_, saved) = load(temp.path(), &root);
            assert_eq!(saved.unwrap(), docks().layout(|_| true));
        }
        seed(
            &writer,
            br#"{"version":1,"docks":{"left":{"visible":false,"size":"bad"}}}"#,
        );
        let (_, saved) = load(temp.path(), &root);
        let mut restored = docks();
        restored.restore(saved.unwrap(), |_| true);
        assert!(!restored.visible_on(Side::Left));
        assert_eq!(restored.extent(Side::Left), 248.);
    }

    #[test]
    fn an_unknown_window_id_is_ignored_on_restore_and_the_rest_kept() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        seed(
            &writer,
            br#"{"version":1,"moved":{"future-tool-window":"right","run":"right"}}"#,
        );
        let (_, saved) = load(temp.path(), &root);
        let mut restored = docks();
        restored.restore(saved.unwrap(), |_| true);
        assert_eq!(restored.side_of(ToolWindowId::Run), Side::Right);
        assert_eq!(
            restored.layout(|_| true).placements,
            [
                (ToolWindowId::Run, Side::Right),
                (ToolWindowId::Bookmarks, Side::Left)
            ]
        );
    }

    #[test]
    fn an_unknown_window_id_survives_a_rewrite() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        seed(&writer, br#"{"version":1,"moved":{"future-tool-window":"right"},"docks":{"right":{"active":"future-tool-window","visible":true}}}"#);
        let (writer, saved) = load(temp.path(), &root);
        let mut restored = docks();
        restored.restore(saved.unwrap(), |_| true);
        assert!(restored.showing(ToolWindowId::NpmScripts));
        restored.hide(Side::Left, &mut FocusState::default());
        writer.write(1, &restored.layout(|_| true)).unwrap();
        let contents: Value = serde_json::from_slice(&fs::read(&writer.path).unwrap()).unwrap();
        assert_eq!(contents["moved"]["future-tool-window"], "right");
        assert_eq!(contents["docks"]["right"]["active"], "future-tool-window");
        assert_eq!(contents["docks"]["left"]["visible"], false);
    }

    #[test]
    fn an_unknown_active_window_falls_back_to_the_first_on_that_side() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        seed(
            &writer,
            br#"{"version":1,"docks":{"bottom":{"active":"unknown","visible":true}}}"#,
        );
        let (_, saved) = load(temp.path(), &root);
        let mut restored = docks();
        restored.restore(saved.unwrap(), |_| true);
        assert!(restored.showing(ToolWindowId::Terminal));
    }

    #[test]
    fn user_moves_and_the_bookmarks_default_are_stored() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        let mut dock = docks();
        let mut focus = FocusState::default();
        dock.move_to(ToolWindowId::Run, Side::Right, &mut focus, |_| true);
        assert_eq!(
            writer.encode(&dock.layout(|_| true))["moved"],
            json!({"run":"right","bookmarks":"bottom"})
        );
        dock.move_to(ToolWindowId::Run, Side::Bottom, &mut focus, |_| true);
        assert_eq!(
            writer.encode(&dock.layout(|_| true))["moved"],
            json!({"bookmarks":"bottom"})
        );
    }

    #[test]
    fn a_stale_debounced_write_never_overwrites_the_quit_flush() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        let mut dock = docks();
        let old = dock.layout(|_| true);
        dock.show(ToolWindowId::Find, &mut FocusState::default(), |_| true);
        let latest = dock.layout(|_| true);
        writer.write(2, &latest).unwrap();
        writer.write(1, &old).unwrap();
        let (_, saved) = load(temp.path(), &root);
        assert_eq!(saved.unwrap(), latest);
    }

    #[test]
    fn a_window_the_user_activates_replaces_an_unknown_active_window() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (writer, _) = load(temp.path(), &root);
        seed(
            &writer,
            br#"{"version":1,"docks":{"right":{"active":"future-tool-window","visible":true}}}"#,
        );
        let (writer, saved) = load(temp.path(), &root);
        let mut restored = docks();
        restored.restore(saved.unwrap(), |_| true);
        let mut focus = FocusState::default();
        restored.move_to(ToolWindowId::Find, Side::Right, &mut focus, |_| true);
        assert_eq!(restored.active_on(Side::Right), Some(ToolWindowId::Find));
        writer.write(1, &restored.layout(|_| true)).unwrap();

        let (_, saved) = load(temp.path(), &root);
        let mut restarted = docks();
        restarted.restore(saved.unwrap(), |_| true);
        assert_eq!(restarted.side_of(ToolWindowId::Find), Side::Right);
        assert_eq!(restarted.active_on(Side::Right), Some(ToolWindowId::Find));
    }
}
