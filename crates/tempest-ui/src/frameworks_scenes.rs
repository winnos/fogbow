use crate::{foundation::Foundation, state::frameworks_scenes::FrameworksScene};
use gpui::{Context, Window};

impl Foundation {
    pub fn prepare_frameworks_scene_driver(&mut self) {
        self.prepare_web_scene_driver();
    }

    pub fn arrange_frameworks_scene(
        &mut self,
        scene: FrameworksScene,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        match scene {}
    }

    pub fn frameworks_scene_ready(&self, scene: FrameworksScene) -> bool {
        match scene {}
    }
}
