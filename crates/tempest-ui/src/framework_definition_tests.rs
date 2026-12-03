use crate::{
    framework_lsp::framework_lsp_tests::wait,
    vue_bridge::vue_bridge_tests::{ready, select, traffic, workbench},
};
use gpui::TestAppContext;

#[gpui::test]
fn definition_in_a_vue_script_goes_to_typescript_only(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open("App.vue", cx);
    ready(&work, id, cx);
    select(&work, "const title", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == "server-target.ts")
        })
    });
    assert!(
        traffic(&work, "typescript-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    assert!(
        !traffic(&work, "vue-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn definition_in_a_vue_template_goes_to_vue(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open("App.vue", cx);
    ready(&work, id, cx);
    select(&work, "<HelloCard", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == "server-target.ts")
        })
    });
    assert!(
        traffic(&work, "vue-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    assert!(
        !traffic(&work, "typescript-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn framework_definition_chooser_labels_are_relative_under_a_symlinked_root(
    cx: &mut TestAppContext,
) {
    let work = workbench(cx, true, true);
    let id = work.open("App.vue", cx);
    ready(&work, id, cx);
    let alias = work.fixture.temp.path().join("project-alias");
    std::os::unix::fs::symlink(&work.fixture.root, &alias).unwrap();
    std::fs::write(work.fixture.root.join("multiple-framework-definitions"), "").unwrap();
    std::fs::write(work.fixture.root.join("server-other.ts"), "export {};").unwrap();
    select(&work, "<HelloCard", cx);
    work.owner.update(cx, |view, cx| {
        view.project_root = Some(alias);
        assert!(view.go_to_definition(cx));
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.popup.as_ref().is_some_and(|popup| {
                popup
                    .symbols
                    .as_ref()
                    .is_some_and(|symbols| symbols.rows.len() == 2)
            })
        })
    });
    work.owner.read_with(cx, |view, _| {
        let symbols = view.popup.as_ref().unwrap().symbols.as_ref().unwrap();
        let labels: Vec<_> = symbols.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(labels, ["server-target.ts:1", "server-other.ts:1"]);
    });
    cx.quit();
}

mod svelte {
    use crate::{
        framework_lsp::framework_lsp_tests::{Workbench, wait},
        state::{
            actions::ActionId,
            markdown::{Block, Inline},
        },
        vue_bridge::vue_bridge_tests::{select, traffic},
    };
    use gpui::{EntityInputHandler, TestAppContext, VisualTestContext};
    use std::{fs, time::Duration};

    const FILE: &str = "Counter.svelte";
    const SERVER: &str = "svelteserver";

    fn setup(cx: &mut TestAppContext) -> Workbench {
        let work = Workbench::new(cx, true, &[SERVER]);
        fs::write(
            work.fixture.root.join("server-target.ts"),
            "export const count = 1;\n",
        )
        .unwrap();
        fs::write(work.fixture.root.join("server-other.ts"), "export {};\n").unwrap();
        work.open(FILE, cx);
        work.ready(cx);
        wait(cx, |cx| {
            work.owner
                .read_with(cx, |view, _| view.active_syntax_ready())
        });
        select(&work, "let count", cx);
        wait(cx, |cx| {
            VisualTestContext::from_window(work.window.into(), cx).update(|window, cx| {
                work.owner.read_with(cx, |view, _| {
                    window.is_window_active() && view.focus_handle.is_focused(window)
                })
            })
        });
        frame(&work, cx);
        work
    }

    fn frame(work: &Workbench, cx: &mut TestAppContext) {
        VisualTestContext::from_window(work.window.into(), cx)
            .update(|window, cx| window.simulate_next_frame(cx));
    }

    fn request_definition(work: &Workbench, cx: &mut TestAppContext) {
        work.owner
            .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    }

    fn wait_for_chooser(work: &Workbench, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            work.owner.read_with(cx, |view, _| {
                view.popup
                    .as_ref()
                    .and_then(|popup| popup.symbols.as_ref())
                    .is_some_and(|symbols| {
                        symbols
                            .rows
                            .iter()
                            .map(|row| row.name.as_str())
                            .eq(["server-target.ts:1", "server-other.ts:1"])
                    })
            })
        });
    }

    #[gpui::test]
    fn svelte_definition_opens_the_target(cx: &mut TestAppContext) {
        let work = setup(cx);
        request_definition(&work, cx);
        wait(cx, |cx| {
            work.owner.read_with(cx, |view, _| {
                view.documents
                    .active()
                    .is_some_and(|doc| doc.name() == "server-target.ts")
            })
        });
        assert!(
            traffic(&work, SERVER)
                .iter()
                .any(|frame| frame["method"] == "textDocument/definition")
        );
        cx.quit();
    }

    #[gpui::test]
    fn two_targets_open_the_chooser_with_relative_paths(cx: &mut TestAppContext) {
        let work = setup(cx);
        fs::write(work.fixture.root.join("multiple-framework-definitions"), "").unwrap();
        request_definition(&work, cx);
        wait_for_chooser(&work, cx);
        cx.quit();
    }

    #[gpui::test]
    fn no_answer_falls_through(cx: &mut TestAppContext) {
        let work = setup(cx);
        fs::write(work.fixture.root.join("no-framework-definitions"), "").unwrap();
        request_definition(&work, cx);
        wait(cx, |cx| {
            work.owner
                .read_with(cx, |view, _| view.definition_pending == 0)
        });
        assert!(
            traffic(&work, SERVER)
                .iter()
                .any(|frame| frame["method"] == "textDocument/definition")
        );
        work.owner.read_with(cx, |view, _| {
            assert_eq!(view.documents.active().unwrap().name(), FILE);
            assert!(view.popup.is_none());
        });
        cx.quit();
    }

    #[gpui::test]
    fn definition_is_disabled_without_a_ready_server(cx: &mut TestAppContext) {
        let work = Workbench::new(cx, false, &[SERVER]);
        work.open(FILE, cx);
        wait(cx, |cx| {
            work.owner
                .read_with(cx, |view, _| view.trust_dialog_visible())
        });
        work.owner
            .update(cx, |view, cx| view.answer_folder_trust(false, cx));
        wait(cx, |cx| {
            work.owner
                .read_with(cx, |view, _| view.active_syntax_ready())
        });
        select(&work, "let count", cx);
        work.owner.update(cx, |view, cx| {
            assert!(
                !ActionId::GoToDefinition
                    .spec()
                    .enabled(&view.action_context(), true)
            );
            assert!(!view.go_to_definition(cx));
        });
        assert!(traffic(&work, SERVER).is_empty());
        cx.quit();
    }

    #[gpui::test]
    fn relative_paths_under_a_symlinked_root(cx: &mut TestAppContext) {
        let work = setup(cx);
        let alias = work.fixture.temp.path().join("project-link");
        std::os::unix::fs::symlink(&work.fixture.root, &alias).unwrap();
        fs::write(work.fixture.root.join("multiple-framework-definitions"), "").unwrap();
        work.owner.update(cx, |view, cx| {
            view.project_root = Some(alias);
            assert!(view.go_to_definition(cx));
        });
        wait_for_chooser(&work, cx);
        cx.quit();
    }

    #[gpui::test]
    fn svelte_completion_lists_server_items_and_resolves_there(cx: &mut TestAppContext) {
        let work = setup(cx);
        work.owner.update(cx, |view, _| {
            let id = view.documents.active.unwrap();
            assert!(view.completion_has_trigger(id, '.'));
        });
        // Place the caret at the start of a word so the completion query is empty.
        select(&work, "let ", cx);
        frame(&work, cx);
        work.owner
            .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
        wait(cx, |cx| {
            frame(&work, cx);
            work.owner.read_with(cx, |view, _| {
                if !view.json_completion_ready("svelteserver-1", false) {
                    return false;
                }
                let list = view
                    .documents
                    .active()
                    .unwrap()
                    .completion
                    .showing
                    .as_ref()
                    .unwrap();
                matches!(
                    list.resolve.get(&list.view[list.selected].item),
                    Some(crate::state::completion::ResolveState::Resolved(_))
                )
            })
        });
        assert!(traffic(&work, SERVER).iter().any(|frame| {
            frame["method"] == "completionItem/resolve"
                && frame["params"]["label"] == "svelteserver-1"
        }));
        cx.quit();
    }

    #[gpui::test]
    fn svelte_hover_shows_the_server_markup(cx: &mut TestAppContext) {
        let work = setup(cx);
        select(&work, "let cou", cx);
        work.owner
            .update(cx, |view, cx| assert!(view.show_hover(cx)));
        wait(cx, |cx| {
            work.owner.read_with(cx, |view, _| {
                view.hover_documentation
                    .documentation
                    .as_ref()
                    .is_some_and(|doc| {
                        doc.model.blocks
                            == [Block::Paragraph(vec![Inline::Strong(vec![Inline::Text(
                                "svelteserver hover".into(),
                            )])])]
                    })
            })
        });
        cx.quit();
    }

    #[gpui::test]
    fn automatic_completion_is_off_under_power_save(cx: &mut TestAppContext) {
        let work = setup(cx);
        work.owner
            .update(cx, |view, cx| view.set_power_save(true, cx));
        let mut visual = VisualTestContext::from_window(work.window.into(), cx);
        visual.simulate_input(".");
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(500));
        visual.run_until_parked();
        frame(&work, cx);
        assert!(
            !traffic(&work, SERVER)
                .iter()
                .any(|frame| frame["method"] == "textDocument/completion")
        );
        work.owner
            .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
        wait(cx, |_| {
            traffic(&work, SERVER)
                .iter()
                .any(|frame| frame["method"] == "textDocument/completion")
        });
        cx.quit();
    }

    #[gpui::test]
    fn telex_marked_text_opens_no_list_until_commit(cx: &mut TestAppContext) {
        let work = setup(cx);
        let mut visual = VisualTestContext::from_window(work.window.into(), cx);
        visual.update(|window, cx| {
            work.owner.update(cx, |view, cx| {
                view.replace_and_mark_text_in_range(None, "ế", Some(0..1), window, cx);
                assert!(!view.trigger_completion(cx));
            })
        });
        visual.run_until_parked();
        assert!(
            !traffic(&work, SERVER)
                .iter()
                .any(|frame| frame["method"] == "textDocument/completion")
        );
        visual.update(|window, cx| {
            work.owner
                .update(cx, |view, cx| view.unmark_text(window, cx))
        });
        wait(cx, |cx| {
            frame(&work, cx);
            work.owner.read_with(cx, |view, _| {
                view.composition().is_none() && view.active_syntax_ready()
            })
        });
        work.owner
            .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
        wait(cx, |_| {
            traffic(&work, SERVER)
                .iter()
                .any(|frame| frame["method"] == "textDocument/completion")
        });
        cx.quit();
    }
}
