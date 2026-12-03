use std::{fs, io, path::PathBuf};

use tempest_ui::state::test_debug_scenes::TestDebugScene;

pub fn build(kind: TestDebugScene) -> io::Result<Option<(tempfile::TempDir, PathBuf)>> {
    let files = kind.fixture_files();
    if files.is_empty() {
        return Ok(None);
    }
    let directory = tempfile::Builder::new()
        .prefix("tempest-test-debug-")
        .tempdir()?;
    let root = directory.path().canonicalize()?;
    for (relative, source) in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("scene fixture file has a parent"))?;
        fs::write(path, source)?;
    }
    Ok(Some((directory, root)))
}
