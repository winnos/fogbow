use crate::{
    clipboard_history::{self, FixedProbe},
    foundation::Foundation,
    project_switch,
    state::{
        refactor::FsOp, refactor_scenes::RefactorScene, scenes::AssistScene, theme::Appearance,
    },
    theme_adapter::{self, ThemeAdapter},
    tree::TreeScene,
};
use gpui::{ClipboardItem, Entity, TestAppContext, VisualTestContext};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

const CLIPBOARD_SENTINEL: &str = "Outside clipboard sample";

struct Capture {
    _support: tempfile::TempDir,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    root: PathBuf,
}

impl Capture {
    fn open(cx: &mut TestAppContext, tree: bool) -> Self {
        cx.executor().allow_parking();
        let support = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ts-sample")
            .canonicalize()
            .unwrap();
        let window = cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(app);
            app.write_to_clipboard(ClipboardItem::new_string(CLIPBOARD_SENTINEL.into()));
            clipboard_history::install(Box::new(FixedProbe), support.path().into(), None, app);
            app.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
                        gpui::Point::default(),
                        theme_adapter::capture_size(),
                    ))),
                    ..Default::default()
                },
                |window, app| {
                    project_switch::build_root(
                        window,
                        app,
                        root.clone(),
                        None,
                        support.path().into(),
                        Ok(Default::default()),
                    )
                },
            )
            .unwrap()
        });
        let owner = window.root(cx).unwrap();
        let mut capture = Self {
            _support: support,
            owner,
            visual: VisualTestContext::from_window(window.into(), cx),
            root,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            capture.visual.run_until_parked();
            if capture.visual.update(|window, app| {
                capture.owner.update(app, |view, cx| {
                    if view.trust_dialog_visible() {
                        view.answer_folder_trust(false, cx);
                    }
                    if view.server_trust() != Some(false) {
                        return false;
                    }
                    view.show_shell(cx);
                    if tree {
                        view.arrange_tree(TreeScene::Main, cx);
                    }
                    view.focus_editor(window, cx);
                    true
                })
            }) {
                return capture;
            }
            assert!(Instant::now() < deadline, "folder trust never loaded");
        }
    }

    fn wait(&mut self, name: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(10));
            self.visual.run_until_parked();
            self.visual.update(|window, app| {
                window.refresh();
                window.draw(app).clear(app);
            });
            if ready(self) {
                return;
            }
            assert!(Instant::now() < deadline, "{name} never reached readiness");
        }
    }

    fn arrange_assist(&mut self, kind: AssistScene) {
        self.wait(&format!("{kind:?}"), |capture| {
            capture.visual.update(|window, app| {
                capture.owner.update(app, |view, cx| {
                    if !view.tree_scene_ready(cx) {
                        return false;
                    }
                    if !view.assist_scene_ready(kind) {
                        view.arrange_assist_scene(kind, &capture.root, window, cx);
                    }
                    view.assist_scene_ready(kind)
                })
            })
        });
    }

    fn arrange_refactor(&mut self, kind: RefactorScene) {
        self.visual.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.arrange_refactor_scene(kind, window, cx)
            })
        });
        self.wait(&format!("{kind:?}"), |capture| {
            capture
                .owner
                .read_with(&capture.visual, |view, _| view.refactor_scene_ready(kind))
        });
    }

    fn assert_idle(&mut self) {
        self.visual.run_until_parked();
        let notifications = Rc::new(Cell::new(0));
        let counter = notifications.clone();
        let _subscription = self
            .visual
            .update(|_, app| app.observe(&self.owner, move |_, _| counter.set(counter.get() + 1)));
        for _ in 0..30 {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(100));
            self.visual.run_until_parked();
        }
        assert_eq!(
            notifications.get(),
            0,
            "notifications after scene readiness"
        );
    }
}

macro_rules! capture_tests {
    ($($test:ident: $kind:ident $(=> $selector:literal)?),+ $(,)?) => {
        $(
            #[gpui::test]
            fn $test(cx: &mut TestAppContext) {
                let mut capture = Capture::open(cx, true);
                capture.arrange_assist(AssistScene::$kind);
                $(assert!(capture.visual.debug_bounds($selector).is_some());)?
                capture.assert_idle();
            }
        )+
    };
}

capture_tests! {
    word_expansion_arranges_three_carets_in_the_second_candidate: WordExpansion,
    history_shows_the_multiline_preview: History => "paste-history-preview",
    history_multi_shows_three_picks_and_a_joined_preview: HistoryMulti => "paste-history-preview",
    history_telex_paints_the_mark_over_filtered_rows: HistoryTelex => "paste-history-filter",
    history_empty_paints_its_message: HistoryEmpty => "Clipboard history is empty",
    history_no_match_paints_its_message: HistoryNoMatch => "No matching entries",
    chooser_shows_the_matched_destinations: Chooser => "move-symbol",
    chooser_telex_paints_the_mark_over_filtered_rows: ChooserTelex => "move-symbol-input",
    chooser_conflict_paints_the_declaration_error: ChooserConflict => "move-symbol-message",
    chooser_new_file_paints_the_path_error: ChooserNewFile => "move-symbol-message",
}

#[gpui::test]
fn history_scenes_never_read_the_clipboard(cx: &mut TestAppContext) {
    let mut capture = Capture::open(cx, true);
    capture.arrange_assist(AssistScene::History);
    capture.visual.update(|_, app| {
        assert!(
            clipboard_history::read(app, |model| {
                model.len() == 7
                    && !model
                        .entries()
                        .any(|entry| &*entry.text == CLIPBOARD_SENTINEL)
            })
            .unwrap()
        );
        assert!(app.read_from_clipboard().unwrap().text().as_deref() == Some(CLIPBOARD_SENTINEL));
    });
}

#[gpui::test]
fn refactor_this_move_shows_the_selected_destination_hint(cx: &mut TestAppContext) {
    let mut capture = Capture::open(cx, false);
    capture.arrange_refactor(RefactorScene::RefactorThisMove);
    capture.owner.read_with(&capture.visual, |view, _| {
        let popup = view.intentions.as_ref().unwrap();
        assert_eq!(
            popup.list.selected().unwrap().title,
            crate::state::move_symbol::TITLE
        );
        assert!(matches!(
            popup.preview,
            crate::intentions::PreviewState::Hint(_)
        ));
    });
    assert!(capture.visual.debug_bounds("intentions-preview").is_some());
    capture.assert_idle();
}

#[gpui::test]
fn move_preview_shows_the_source_consumer_and_created_destination(cx: &mut TestAppContext) {
    let mut capture = Capture::open(cx, true);
    capture.arrange_refactor(RefactorScene::PreviewMove);
    capture.owner.read_with(&capture.visual, |view, _| {
        assert!(view.refactor.preview.as_ref().unwrap().can_apply());
    });
    assert!(
        capture
            .visual
            .debug_bounds("refactor-preview-rows")
            .is_some()
    );
    let plan = crate::refactor_scenes::sample_move_preview(&capture.root).unwrap();
    assert!(plan.conflicts.is_empty());
    assert_eq!(plan.files.len(), 3);
    for relative in ["shapes.ts", "usage.ts", "area.ts"] {
        assert!(
            plan.files
                .iter()
                .any(|file| file.key.path().ends_with(relative))
        );
    }
    assert!(
        matches!(plan.ops.as_slice(), [FsOp::Create { path }] if path.ends_with("area.ts") && !path.exists())
    );
    capture.assert_idle();
}
