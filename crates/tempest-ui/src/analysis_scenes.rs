use crate::{foundation::Foundation, state::scenes::AnalysisScene};
use gpui::{Context, Window};

impl Foundation {
    pub fn prepare_analysis_scene_driver(
        &mut self,
        scene: Option<AnalysisScene>,
        cx: &mut Context<Self>,
    ) {
        let Some(scene) = scene else {
            self.hide_highlighting_widget_for_driver();
            return;
        };
        // Analysis scenes use fixed snapshots. Suppress live tools before the
        // driver answers folder trust or opens a document.
        self.lsp_shutdown_started = true;
        self.settings.eslint_enabled = false;
        self.settings.project_errors = scene == AnalysisScene::ProjectErrorsRefresh;
        self.set_power_save(self.settings.project_errors, cx);
    }

    pub fn arrange_analysis_scene(
        &mut self,
        _scene: AnalysisScene,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
    }

    pub fn analysis_scene_ready(&self, _scene: AnalysisScene) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::{refactor_test_support::Workbench, state::scenes::AnalysisScene};
    use gpui::TestAppContext;

    #[gpui::test]
    fn an_unbuilt_scene_is_never_ready(cx: &mut TestAppContext) {
        let project = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(project.path(), cx);
        work.update(|view, window, cx| {
            view.arrange_analysis_scene(AnalysisScene::MemoryStatus, window, cx);
        });
        work.settle();
        assert!(!work.read(|view, _| view.analysis_scene_ready(AnalysisScene::MemoryStatus)));
    }
}
