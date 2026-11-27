use std::{fs, io, path::PathBuf};
use tempest_ui::{
    breakpoint_scenes::{KINDS_FILE, KINDS_SOURCE},
    state::scenes::BreakpointScene,
};

pub(crate) fn build(kind: BreakpointScene) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-breakpoint-scene-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?;
    match kind {
        BreakpointScene::GutterKinds
        | BreakpointScene::Popover
        | BreakpointScene::PopoverLogpoint
        | BreakpointScene::PopoverTelex
        | BreakpointScene::PopoverUnsupported => fs::write(root.join(KINDS_FILE), KINDS_SOURCE)?,
    }
    Ok((temporary, root))
}
