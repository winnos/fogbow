use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    state::{
        dock::{Side, ToolWindowId},
        npm_scripts::Row,
        scenes::ChromeScene,
    },
};

impl Foundation {
    pub fn arrange_chrome_scene(
        &mut self,
        kind: ChromeScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match kind {
            ChromeScene::NpmScriptsManagers => self.arrange_manager_dock(window, cx),
            ChromeScene::RunConfigManager => self.arrange_manager_editor(window, cx),
        }
    }

    fn arrange_manager_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tool = ToolWindowId::NpmScripts;
        if self.dock.side_of(tool) != Side::Right {
            self.move_tool_window(tool, Side::Right, window, cx);
        } else if !self.dock.showing(tool) {
            self.show_tool_window(tool, window, cx);
        }
        self.dock.showing(tool)
            && self
                .npm_scripts
                .model
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Package { manager, .. } => Some(*manager),
                    _ => None,
                })
                .eq(["pnpm", "Yarn Berry", "npm"])
    }
}
