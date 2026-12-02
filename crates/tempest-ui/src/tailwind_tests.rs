use crate::{
    state::tailwind::{Inputs, SERVER},
    web_completion::completion_swatch,
    web_completion_tests::{
        LINKED_ROOT, frame, messages, open, until_frame, with_web_servers, with_web_servers_at,
    },
};
use gpui::TestAppContext;
use std::{fs, path::Path};
use tempest_lsp::{lifecycle::State, web::ServerKind};
use tempest_project::{ChangeKind, ProjectChange};

fn install(root: &Path) {
    fs::create_dir_all(root.join(SERVER).parent().unwrap()).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_lsp/fake-web-server.py"),
        root.join(SERVER),
    )
    .unwrap();
}

fn change(path: &str, kind: ChangeKind) -> ProjectChange {
    ProjectChange {
        path: path.into(),
        kind,
    }
}

#[test]
fn discovery_requires_the_local_executable_and_a_root_or_declared_package_config_or_css_import() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("tailwind.config.mts"), "").unwrap();
    assert!(tempest_lsp::web::local_tailwind_server(root).is_none());
    install(root);
    assert!(tempest_lsp::web::local_tailwind_server(root).is_some());
    assert!(Inputs::scan(root).has_configuration());
    fs::remove_file(root.join("tailwind.config.mts")).unwrap();
    fs::create_dir(root.join("package")).unwrap();
    fs::write(root.join("package/tailwind.config.cjs"), "").unwrap();
    let mut inputs = Inputs::scan(root);
    assert!(!inputs.has_configuration());
    fs::write(
        root.join("package/package.json"),
        r#"{"devDependencies":{"tailwindcss":"3"}}"#,
    )
    .unwrap();
    inputs.update(root, &[change("package/package.json", ChangeKind::Changed)]);
    assert!(inputs.has_configuration());
    fs::remove_file(root.join("package/package.json")).unwrap();
    inputs.update(root, &[change("package/package.json", ChangeKind::Removed)]);
    assert!(!inputs.has_configuration());
    let css = root.join("site.css");
    fs::write(&css, "/* @import 'tailwindcss'; */\n").unwrap();
    inputs.update(root, &[change("site.css", ChangeKind::Changed)]);
    assert!(!inputs.has_configuration());
    fs::write(
        &css,
        format!("{}@import \"tailwindcss\";", " ".repeat(256 * 1024)),
    )
    .unwrap();
    inputs.update(root, &[change("site.css", ChangeKind::Changed)]);
    assert!(!inputs.has_configuration());
    fs::write(&css, "@import 'tailwindcss';\n").unwrap();
    inputs.update(root, &[change("site.css", ChangeKind::Changed)]);
    assert!(inputs.has_configuration());
    fs::write(&css, "a { color: red; }").unwrap();
    inputs.update(root, &[change("package/package.json", ChangeKind::Changed)]);
    assert!(
        inputs.has_configuration(),
        "unrelated changes must not reread CSS"
    );
    inputs.update(root, &[change("site.css", ChangeKind::Changed)]);
    assert!(!inputs.has_configuration());
}

#[gpui::test]
fn watcher_defers_detection_under_power_save_and_removal_joins_exit(cx: &mut TestAppContext) {
    with_web_servers(cx, install, |work, fixture| {
        work.update(|view, _, cx| view.set_power_save(true, cx));
        work.write("tailwind.config.js", "module.exports = {};");
        work.update(|view, _, cx| {
            view.tailwind_inputs_changed(&[change("tailwind.config.js", ChangeKind::Changed)], cx);
            assert!(view.web_server_state(ServerKind::Tailwind).is_none());
        });
        work.settle();
        assert!(messages(&fixture.root, "initialize").is_empty());
        work.update(|view, _, cx| view.set_power_save(false, cx));
        until_frame(work, "Tailwind ready after resuming", |work| {
            work.read(|view, _| {
                matches!(
                    view.web_server_state(ServerKind::Tailwind),
                    Some(State::Ready { .. })
                )
            })
        });
        let id = open(work, "site.css", "a { @apply bg-invalid; }");
        until_frame(work, "Tailwind opened CSS", |work| {
            work.read(|view, _| view.tailwind_document_server(id).is_some())
        });
        let original =
            work.read(|view, _| view.tailwind_document_server(id).unwrap().1.process_id as i32);
        work.click("web-server-status");
        work.read(|view, _| {
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert_eq!(rows[1].title(), "Tailwind CSS · Running");
            assert_eq!(
                rows[3].action,
                Some(crate::state::actions::ActionId::RestartWebLanguageServers)
            );
        });
        work.click("menu-row-0-3");
        until_frame(work, "Tailwind ready after restart", |work| {
            work.read(|view, _| {
                view.tailwind_document_server(id)
                    .is_some_and(|(_, connection, _, _)| connection.process_id as i32 != original)
            })
        });
        assert!(!crate::state::lsp::tests::process_group_alive(original));
        let pid =
            work.read(|view, _| view.tailwind_document_server(id).unwrap().1.process_id as i32);
        fs::remove_file(fixture.root.join("tailwind.config.js")).unwrap();
        work.update(|view, _, cx| {
            view.tailwind_inputs_changed(&[change("tailwind.config.js", ChangeKind::Removed)], cx);
        });
        until_frame(work, "Tailwind reaped after config removal", |work| {
            work.read(|view, _| view.web_server_state(ServerKind::Tailwind).is_none())
        });
        assert!(!crate::state::lsp::tests::process_group_alive(pid));
    });
}

#[gpui::test]
fn the_secondary_merges_completion_resolve_hover_and_diagnostics(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |root| {
            install(root);
            fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();
        },
        |work, fixture| {
            let id = open(work, "style.css", "a { @apply ; }\n");
            until_frame(work, "CSS and Tailwind diagnostics", |work| {
                work.read(|view, _| view.documents.get(id).unwrap().diagnostics.entries.len() == 2)
            });
            let tailwind_pid = work.read(|view, _| {
                let doc = view.documents.get(id).unwrap();
                assert!(
                    doc.diagnostics
                        .entries
                        .iter()
                        .any(|d| d.message == "'p-2' applies the same CSS properties as 'p-4'.")
                );
                view.tailwind_document_server(id).unwrap().1.process_id
            });
            work.update(|view, _, cx| {
                view.select_at(11, false, false, cx);
                assert!(view.trigger_completion(cx));
            });
            until_frame(work, "merged completion and Tailwind resolve", |work| {
                work.read(|view, _| view.json_completion_ready("bg-red-500", true))
            });
            work.read(|view, _| {
                let list = view
                    .documents
                    .get(id)
                    .unwrap()
                    .completion
                    .showing
                    .as_ref()
                    .unwrap();
                let items: Vec<_> = list
                    .view
                    .iter()
                    .map(|row| &list.payload[row.item as usize])
                    .collect();
                assert_eq!(
                    items
                        .iter()
                        .map(|item| item.label.as_str())
                        .collect::<Vec<_>>(),
                    ["bg-red-500", "flex", "color"]
                );
                assert_eq!(
                    completion_swatch(items[0]).unwrap().to_bytes(),
                    [239, 68, 68, 255]
                );
                assert!(completion_swatch(items[1]).is_none());
            });
            assert!(work.bounds("completion-swatch-0").is_some());
            work.keys("down down");
            until_frame(work, "CSS row resolves at CSS server", |work| {
                work.read(|view, _| view.json_completion_ready("color", true))
            });
            let log = fs::read(fixture.root.join(format!("web-lsp-{tailwind_pid}.jsonl"))).unwrap();
            assert!(crate::lsp_trace::complete_records(&log).any(|record| {
                record["method"] == "completionItem/resolve"
                    && record["params"]["label"] == "bg-red-500"
            }));
            until_frame(work, "the CSS process received resolve", |_| {
                messages(&fixture.root, "completionItem/resolve")
                    .iter()
                    .any(|record| {
                        record["params"]["data"]["origin"] == "css"
                            && record["params"]["label"] == "color"
                    })
            });
            work.update(|view, _, cx| {
                view.close_completion();
                assert!(view.show_hover(cx));
            });
            until_frame(work, "merged hover", |work| {
                work.read(|view, _| view.arrange_hover_scene_ready(false))
            });
            assert_eq!(messages(&fixture.root, "textDocument/hover").len(), 2);
            work.read(|view, _| {
            use crate::state::markdown::{Block, Inline};
            let model = &view.hover_documentation.documentation.as_ref().unwrap().model;
            assert!(matches!(&model.blocks[..],
                [Block::Paragraph(primary), Block::Code { text, .. }]
                    if matches!(&primary[..], [Inline::Strong(words)] if words == &[Inline::Text("css hover".into())])
                    && text.contains(".bg-red-500")));
        });
        },
    );
}

#[gpui::test]
fn tsx_keeps_primary_rows_and_limits_exclusive_triggers_to_committed_class_text(
    cx: &mut TestAppContext,
) {
    with_web_servers(
        cx,
        |root| {
            install(root);
            fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();
            fs::write(root.join("no-web-formatter"), "").unwrap();
        },
        |work, fixture| {
            let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_lsp/fake-web-server.py");
            fs::copy(fake, &fixture.server).unwrap();
            let source = "const object = { key };\nconst card = <main className=\"\"></main>;\n";
            let inside = source.find("\"\"").unwrap() + 1;
            let outside = source.find("key").unwrap() + "key".len();
            let path = work.write("card.tsx", source);
            let id = work.open(&path);
            until_frame(work, "TypeScript and Tailwind ready", |work| {
                work.read(|view, _| {
                    view.completion_server_available()
                        && view.tailwind_document_server(id).is_some()
                        && view
                            .documents
                            .get(id)
                            .unwrap()
                            .syntax
                            .tree(view.documents.get(id).unwrap().version)
                            .is_some()
                })
            });
            let tailwind_pid =
                work.read(|view, _| view.tailwind_document_server(id).unwrap().1.process_id);
            let completion = "textDocument/completion";
            work.update(|view, _, cx| {
                view.select_at(inside, false, false, cx);
                assert!(view.trigger_completion(cx));
            });
            until_frame(work, "TypeScript row in merged completion", |work| {
                work.read(|view, _| view.json_completion_ready("typeProperty", false))
            });
            work.update(|view, _, cx| {
                view.close_completion();
                view.select_at(outside, false, false, cx);
            });
            let before = messages(&fixture.root, completion).len();
            assert_eq!(before, 2);
            work.visual.simulate_input(":");
            until_frame(
                work,
                "only TypeScript receives the shared trigger outside a class attribute",
                |work| {
                    work.read(|view, _| {
                        let doc = view.documents.get(id).unwrap();
                        doc.syntax.tree(doc.version).is_some() && doc.completion.note.is_none()
                    }) && messages(&fixture.root, completion).len() == before + 1
                },
            );
            let primary_pid = work.read(|view, _| view.language_server_process_id().unwrap());
            let primary_log =
                fs::read(fixture.root.join(format!("web-lsp-{primary_pid}.jsonl"))).unwrap();
            assert!(
                crate::lsp_trace::complete_records(&primary_log).any(|record| {
                    record["method"] == completion
                        && record["params"]["context"]["triggerCharacter"] == ":"
                })
            );
            let before = before + 1;
            work.update(|view, _, cx| view.select_at(inside + 1, false, false, cx));
            work.mark("tiếng");
            assert!(!work.update(|view, _, cx| view.trigger_completion(cx)));
            assert_eq!(messages(&fixture.root, completion).len(), before);
            work.update(|view, _, _| view.commit_composition());
            work.visual.simulate_input("-");
            until_frame(work, "one LSP completion on the exclusive trigger", |_| {
                messages(&fixture.root, completion).len() == before + 1
            });
            let log = fs::read(fixture.root.join(format!("web-lsp-{tailwind_pid}.jsonl"))).unwrap();
            assert!(crate::lsp_trace::complete_records(&log).any(|record| {
                record["method"] == completion
                    && record["params"]["context"]["triggerCharacter"] == "-"
            }));
        },
    );
}

#[gpui::test]
fn thousands_of_tailwind_colour_rows_build_only_the_visible_completion_rows(
    cx: &mut TestAppContext,
) {
    const ROWS: usize = 5_000;
    with_web_servers(
        cx,
        |root| {
            install(root);
            fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();
            fs::write(root.join("tailwind-completion-count"), ROWS.to_string()).unwrap();
        },
        |work, _| {
            let id = open(work, "style.css", "a { @apply ; }\n");
            until_frame(work, "CSS and Tailwind diagnostics", |work| {
                work.read(|view, _| view.documents.get(id).unwrap().diagnostics.entries.len() == 2)
            });
            work.update(|view, _, cx| {
                view.select_at(11, false, false, cx);
                assert!(view.trigger_completion(cx));
            });
            until_frame(work, "the merged list holds every Tailwind row", |work| {
                work.read(|view, _| {
                    view.completion_requests_settled()
                        && view
                            .documents
                            .get(id)
                            .unwrap()
                            .completion
                            .showing
                            .as_ref()
                            .is_some_and(|list| list.view.len() == ROWS + 1)
                })
            });
            crate::completion::ROW_RUNS.with(|rows| rows.borrow_mut().clear());
            work.update(|_, window, cx| {
                cx.notify();
                window.refresh();
            });
            frame(work);
            let built = crate::completion::ROW_RUNS.with(|rows| rows.borrow().len());
            assert!(
                (1..100).contains(&built),
                "{built} completion rows were built for {} items",
                ROWS + 1
            );
            assert!(work.bounds("completion-swatch-0").is_some());
            assert!(work.bounds("completion-swatch-4999").is_none());
        },
    );
}

#[gpui::test]
fn a_symlinked_project_root_attaches_the_css_server_and_the_tailwind_secondary(
    cx: &mut TestAppContext,
) {
    with_web_servers_at(
        cx,
        true,
        |root| {
            install(root);
            fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();
        },
        |work, fixture| {
            let link = fixture.temp.path().join(LINKED_ROOT);
            work.read(|view, _| {
                assert_eq!(view.project_root.as_deref(), Some(link.as_path()));
                assert_ne!(link, work.root);
            });
            // Documents keep their canonical file identity, as in the W2 symlink test.
            let id = work.open(&work.write("site.css", "a { @apply ; }\n"));
            until_frame(
                work,
                "Tailwind attached through the symlinked root",
                |work| {
                    work.read(|view, _| {
                        view.web_lsp_settled() && view.tailwind_document_server(id).is_some()
                    })
                },
            );
            until_frame(work, "CSS and Tailwind diagnostics", |work| {
                work.read(|view, _| view.documents.get(id).unwrap().diagnostics.entries.len() == 2)
            });
        },
    );
}

fn with_typescript_and_tailwind(
    cx: &mut TestAppContext,
    source: &str,
    test: impl FnOnce(&mut crate::refactor_test_support::Workbench, crate::state::documents::DocumentId),
) {
    with_web_servers(cx, install, |work, fixture| {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_lsp/fake-web-server.py");
        work.write("no-web-formatter", "");
        fs::copy(fake, &fixture.server).unwrap();
        work.write("tailwind.config.js", "module.exports = {};");
        work.update(|view, _, cx| {
            view.lsp_environment.request_timeout = std::time::Duration::from_secs(10);
            view.tailwind_inputs_changed(&[change("tailwind.config.js", ChangeKind::Changed)], cx);
        });
        let path = work.write("card.tsx", source);
        let id = work.open(&path);
        work.update(|view, window, cx| {
            window.activate_window();
            view.focus_editor(window, cx);
            assert!(
                window.is_window_active(),
                "the completion fixture window is inactive"
            );
            assert!(
                view.focus_handle.is_focused(window),
                "the editor focus is inactive"
            );
        });
        until_frame(work, "TypeScript and Tailwind ready", |work| {
            work.read(|view, _| {
                let doc = view.documents.get(id).unwrap();
                view.editor_focused()
                    && view.completion_server_available()
                    && view.tailwind_document_server(id).is_some()
                    && doc.syntax.tree(doc.version).is_some()
            })
        });
        test(work, id);
    });
}

#[gpui::test]
fn typescript_keeps_the_slash_trigger_in_an_import(cx: &mut TestAppContext) {
    let source = "import x from \".\";\n";
    with_typescript_and_tailwind(cx, source, |work, id| {
        work.update(|view, _, cx| {
            assert!(
                view.lsp_status
                    .connection
                    .as_ref()
                    .unwrap()
                    .capabilities
                    .completion
                    .as_ref()
                    .unwrap()
                    .trigger
                    .contains(&'/')
            );
            view.select_at(source.find('.').unwrap() + 1, false, false, cx);
        });
        work.visual.simulate_input("/");
        assert_eq!(work.text(id), "import x from \"./\";\n");
        until_frame(
            work,
            "TypeScript did not receive the import slash trigger",
            |work| {
                messages(&work.root, "textDocument/completion")
                    .iter()
                    .any(|request| request["params"]["context"]["triggerCharacter"] == "/")
            },
        );
        let pid = work.read(|view, _| view.language_server_process_id().unwrap());
        let primary = fs::read(work.root.join(format!("web-lsp-{pid}.jsonl"))).unwrap();
        assert!(
            crate::lsp_trace::complete_records(&primary).any(|record| {
                record["method"] == "textDocument/completion"
                    && record["params"]["context"]["triggerCharacter"] == "/"
            }),
            "the import slash was routed exclusively to Tailwind"
        );
    });
}

#[gpui::test]
fn typescript_completion_survives_a_silent_tailwind(cx: &mut TestAppContext) {
    let source = "const thing = <main className=\"type\"></main>;\n";
    with_typescript_and_tailwind(cx, source, |work, _| {
        fs::write(work.root.join("stall-tailwind"), "").unwrap();
        work.update(|view, _, cx| {
            view.select_at(source.find("\"type").unwrap() + 5, false, false, cx);
            assert!(view.trigger_completion(cx));
        });
        primary_before_secondary_timeout(work, "TypeScript completion did not appear", |work| {
            work.read(|view, _| view.json_completion_ready("typeProperty", false))
        });
        assert_eq!(messages(&work.root, "textDocument/completion").len(), 2);
    });
}

#[gpui::test]
fn tailwind_completion_waits_for_rows_when_the_html_server_returns_empty(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |root| {
            install(root);
            fs::write(root.join("tailwind.config.js"), "module.exports = {};").unwrap();
            fs::write(root.join("empty-primary-completion"), "").unwrap();
            fs::write(root.join("slow-tailwind-completion"), "").unwrap();
        },
        |work, _| {
            let source = r#"<div class="bg-re"></div>"#;
            let id = open(work, "index.html", source);
            until_frame(work, "Tailwind acknowledged HTML", |work| {
                work.read(|view, _| view.tailwind_document_server(id).is_some())
            });
            work.update(|view, _, cx| {
                view.select_at(
                    source.find("bg-re").unwrap() + "bg-re".len(),
                    false,
                    false,
                    cx,
                );
                assert!(view.trigger_completion(cx));
            });
            primary_before_secondary_timeout(work, "Tailwind completion did not appear", |work| {
                work.read(|view, _| view.json_completion_ready("bg-red-500", false))
            });
            assert_eq!(messages(&work.root, "textDocument/completion").len(), 2);
        },
    );
}

#[gpui::test]
fn typescript_hover_survives_a_silent_tailwind(cx: &mut TestAppContext) {
    let source = "const thing = <main className=\"flex\"></main>;\n";
    with_typescript_and_tailwind(cx, source, |work, _| {
        fs::write(work.root.join("stall-tailwind"), "").unwrap();
        work.update(|view, _, cx| {
            view.select_at(source.find("flex").unwrap() + 1, false, false, cx);
            assert!(view.show_hover(cx));
        });
        primary_before_secondary_timeout(work, "TypeScript hover did not appear", |work| {
            work.read(|view, _| view.arrange_hover_scene_ready(false))
        });
        assert_eq!(messages(&work.root, "textDocument/hover").len(), 2);
        work.read(|view, _| {
            let documentation = view.hover_documentation.documentation.as_ref().unwrap();
            assert!(format!("{:?}", documentation.model.blocks).contains("typescriptreact hover"));
        });
    });
}

fn primary_before_secondary_timeout(
    work: &mut crate::refactor_test_support::Workbench,
    message: &str,
    ready: impl Fn(&crate::refactor_test_support::Workbench) -> bool,
) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        frame(work);
        if ready(work) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{message} within two seconds: {}. Completion and hover requests: {:?} {:?}",
            work.read(|view, _| view.arrange_completion_scene_evidence()),
            messages(&work.root, "textDocument/completion"),
            messages(&work.root, "textDocument/hover")
        );
        work.visual
            .executor()
            .advance_clock(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn nested_configs_follow_ancestor_package_manifests() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("apps/web")).unwrap();
    fs::write(root.join("apps/web/tailwind.config.js"), "").unwrap();
    let mut inputs = Inputs::scan(root);
    assert!(!inputs.has_configuration());
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"tailwindcss":"3"}}"#,
    )
    .unwrap();
    assert!(
        Inputs::scan(root).has_configuration(),
        "root dependency was ignored"
    );
    inputs.update(root, &[change("package.json", ChangeKind::Changed)]);
    assert!(
        inputs.has_configuration(),
        "adding an ancestor manifest did not refresh detection"
    );
    fs::remove_file(root.join("package.json")).unwrap();
    inputs.update(root, &[change("package.json", ChangeKind::Removed)]);
    assert!(!inputs.has_configuration());
}

#[test]
fn v4_import_after_eight_kib_is_detected() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("theme.css"),
        format!("/* {} */\n@import \"tailwindcss\";", " ".repeat(9000)),
    )
    .unwrap();
    assert!(Inputs::scan(temp.path()).has_configuration());
}
