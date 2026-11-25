use crate::{
    foundation::Foundation,
    state::{dock::ToolWindowId, scenes::Step},
};
use gpui::{Context, Window};

pub(crate) fn owns(step: Step) -> bool {
    matches!(step, Step::DockEmpty)
}

impl Foundation {
    pub(crate) fn arrange_run_scene(
        &mut self,
        step: Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !owns(step) {
            return false;
        }
        if !self.dock.visible || self.dock.active != ToolWindowId::Run {
            self.toggle_tool_window(ToolWindowId::Run, window, cx);
        }
        self.dock.visible && self.dock.active == ToolWindowId::Run
    }
}
