use crate::{foundation::Foundation, state::scenes::InsightScene};
use gpui::{Context, Window};

impl Foundation {
    pub fn arrange_insight_scene(
        &mut self,
        _scene: InsightScene,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
    }

    pub fn insight_scene_ready(&self, _scene: InsightScene) -> bool {
        false
    }
}
