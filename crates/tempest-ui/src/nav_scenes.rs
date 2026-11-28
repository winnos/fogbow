use std::path::Path;

use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    state::{dock::ToolWindowId, outline::Status, scenes::NavScene},
};

pub const OUTLINE_FILE: &str = "src/navigation/outline.ts";
pub const CALLERS_FILE: &str = "src/navigation/callers.ts";
const METHOD: &str = "currentBalance";

pub fn fixture(kind: NavScene) -> &'static str {
    match kind {
        NavScene::Structure | NavScene::StructureNoServer => OUTLINE_FILE,
        NavScene::StructureEmpty => "README.md",
    }
}

impl Foundation {
    pub fn arrange_nav_scene(
        &mut self,
        kind: NavScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(fixture(kind));
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() {
            return;
        }
        if !self.dock.showing(ToolWindowId::Structure) {
            self.toggle_tool_window(ToolWindowId::Structure, window, cx);
            self.focus_editor(window, cx);
        }
        if kind == NavScene::Structure
            && let Some(outline) = self.active_outline().1
            && let Some(method) = outline.data.nodes.iter().find(|node| node.name == METHOD)
            && self.documents.active().unwrap().selections.selections[0].head
                != method.selection.start
        {
            self.select_at(method.selection.start, false, false, cx);
        }
        self.hold_scene_caret(cx);
    }

    pub fn nav_scene_ready(&self, kind: NavScene) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        if !doc.path.ends_with(fixture(kind)) || !self.dock.showing(ToolWindowId::Structure) {
            return false;
        }
        let (status, outline) = self.active_outline();
        match kind {
            NavScene::Structure => {
                let tree = self.structure.model.visible();
                self.language_server_settled()
                    && status == Status::Ready
                    && outline.is_some_and(|outline| outline.version == doc.version)
                    && self.structure.adopted == self.structure_stamp()
                    && tree
                        .selected()
                        .and_then(|key| tree.get(key))
                        .is_some_and(|row| row.name == METHOD)
            }
            NavScene::StructureEmpty => {
                self.language_server_settled() && status == Status::NoLanguage
            }
            NavScene::StructureNoServer => {
                self.language_server_not_found() && status == Status::NotRunning
            }
        }
    }
}
