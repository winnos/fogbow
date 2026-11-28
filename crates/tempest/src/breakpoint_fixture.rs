use std::{fs, io, path::PathBuf};
use tempest_ui::{
    breakpoint_scenes::{KINDS_FILE, KINDS_SOURCE, LIST_SECOND_FILE},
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
        | BreakpointScene::PopoverUnsupported
        | BreakpointScene::ListEmpty
        | BreakpointScene::ListExceptions => fs::write(root.join(KINDS_FILE), KINDS_SOURCE)?,
        BreakpointScene::List => {
            fs::write(root.join(KINDS_FILE), KINDS_SOURCE)?;
            fs::write(
                root.join(LIST_SECOND_FILE),
                "export function work() {\n    return 1;\n}\n",
            )?;
        }
    }
    Ok((temporary, root))
}
