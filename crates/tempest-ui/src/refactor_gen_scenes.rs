use gpui::{Context, Window};

use crate::{
    foundation::Foundation, owned_popup::Owned, state::refactor_gen_scenes::RefactorGenScene,
};

impl Foundation {
    pub fn prepare_refactor_gen_scene_driver(
        &mut self,
        scene: Option<RefactorGenScene>,
        _: &mut Context<Self>,
    ) {
        if scene.is_some() {
            self.lsp_shutdown_started = true;
            self.settings.eslint_enabled = false;
            self.settings.project_errors = false;
        }
    }

    pub fn arrange_refactor_gen_scene(
        &mut self,
        scene: RefactorGenScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.refactor_gen_scene_path(scene) else {
            return;
        };
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if self.document_scene_ready || !self.documents_ready() || !self.active_syntax_ready() {
            return;
        }
        let selected = match scene {
            RefactorGenScene::SurroundPopupTs => "console.log(\"Reading:\", celsius)",
            RefactorGenScene::SurroundPopupTsx | RefactorGenScene::SurroundJsxLinked => {
                "<section>Local forecast</section>"
            }
        };
        let buffer = self.documents.active().unwrap().buffer.as_ref().unwrap();
        let start = buffer
            .to_string()
            .find(selected)
            .expect("scene fixture selection");
        self.focus_editor(window, cx);
        self.select_at(start, false, false, cx);
        self.select_at(start + selected.len(), true, false, cx);
        self.open_surround_with(window, cx);
        if scene == RefactorGenScene::SurroundJsxLinked {
            self.accept_surround_with(9, window, cx);
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    pub fn refactor_gen_scene_ready(&self, scene: RefactorGenScene) -> bool {
        self.document_scene_ready
            && self.syntax_errors_settled()
            && self.inlay_hints_settled()
            && match scene {
                RefactorGenScene::SurroundPopupTs | RefactorGenScene::SurroundPopupTsx => {
                    self.owned_popup() == Some(&Owned::SurroundWith)
                        && self.refactor_gen.list_bounds.get().width > 0.
                }
                RefactorGenScene::SurroundJsxLinked => self.documents.active().is_some_and(|doc| {
                    doc.snippet.as_ref().is_some_and(|snippet| {
                        snippet.stops[0].len() == 2 && snippet.mirror_complete(&doc.selections)
                    })
                }),
            }
    }

    fn refactor_gen_scene_path(&self, scene: RefactorGenScene) -> Option<std::path::PathBuf> {
        let name = match scene {
            RefactorGenScene::SurroundPopupTs => "surround.ts",
            RefactorGenScene::SurroundPopupTsx | RefactorGenScene::SurroundJsxLinked => {
                "surround-view.tsx"
            }
        };
        Some(
            self.canonical_file_operation_root
                .as_ref()?
                .join("src/refactor-gen")
                .join(name),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        refactor_test_support::Workbench,
        state::{
            scenes::{SCENES, Step},
            theme::Appearance,
        },
        theme_adapter::ThemeAdapter,
    };
    use gpui::TestAppContext;
    use std::{path::Path, time::Duration};

    #[gpui::test]
    fn each_built_scene_reaches_idle_in_both_themes(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
        let root = tempfile::tempdir().unwrap();
        for file in [
            "src/session/store.ts",
            "src/refactor-gen/surround.ts",
            "src/refactor-gen/surround-view.tsx",
        ] {
            let path = root.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(fixture.join(file), path).unwrap();
        }
        let mut count = 0;
        for scene in SCENES {
            let [Step::ShowShell, Step::MainTree, Step::RefactorGen(kind)] = *scene.steps else {
                continue;
            };
            count += 1;
            for appearance in [Appearance::Dark, Appearance::Light] {
                let mut work = Workbench::new(root.path(), cx);
                let trust = tempfile::tempdir().unwrap();
                work.update(|view, _, cx| {
                    cx.set_global(ThemeAdapter::new(appearance));
                    view.prepare_refactor_gen_scene_driver(Some(kind), cx);
                    view.begin_folder_trust(trust.path().to_owned(), cx);
                    view.arrange_tree(crate::tree::TreeScene::Main, cx);
                });
                work.settle();
                work.update(|view, _, cx| view.answer_folder_trust(true, cx));
                work.settle();
                assert!(work.read(|view, cx| view.tree_scene_ready(cx)));
                let debounce = work.read(|_, cx| {
                    cx.global::<ThemeAdapter>()
                        .scales
                        .motion
                        .syntax_error_delay_ms as u64
                });
                for _ in 0..4 {
                    work.update(|view, window, cx| {
                        if !view.refactor_gen_scene_ready(kind) {
                            view.arrange_refactor_gen_scene(kind, window, cx);
                        }
                    });
                    work.settle();
                    work.visual
                        .executor()
                        .advance_clock(Duration::from_millis(debounce));
                    work.visual
                        .update(|window, cx| window.simulate_next_frame(cx));
                    work.settle();
                }
                work.read(|view, _| {
                    assert!(
                        view.refactor_gen_scene_ready(kind),
                        "{} {appearance:?}: arranged={}, documents={}, syntax={}, hints={}, popup={:?}, bounds={:?}",
                        scene.name,
                        view.document_scene_ready,
                        view.documents_ready(),
                        view.syntax_errors_settled(),
                        view.inlay_hints_settled(),
                        view.owned_popup(),
                        view.refactor_gen.list_bounds.get(),
                    );
                    assert!(view.lsp_session.is_none(), "{}", scene.name);
                });
                assert_eq!(
                    work.bounds("surround-with-popup").is_some(),
                    kind != RefactorGenScene::SurroundJsxLinked,
                    "{}",
                    scene.name,
                );
            }
        }
        assert_eq!(count, 3);
    }
}
