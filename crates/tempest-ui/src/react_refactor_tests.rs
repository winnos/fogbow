use gpui::{EntityInputHandler, TestAppContext};

use crate::{
    owned_popup::Owned,
    react_refactor::Field,
    refactor_test_support::{Workbench, with_server_capabilities},
    state::{actions::ActionId, react_refactor::Kind},
};

const SOURCE: &str =
    "export function View({ title }: { title: string }) { return <b>{title}</b>; }\n";
const JSX: &str = "<b>{title}</b>";

fn select(work: &mut Workbench, source: &str, selection: &str) {
    let start = source.find(selection).unwrap();
    work.update(|view, _, cx| {
        view.select_at(start, false, false, cx);
        view.select_at(start + selection.len(), true, false, cx);
    });
}

fn open_extract(work: &mut Workbench) {
    work.until("The script server is not ready", |work| {
        work.read(|view, _| view.intentions_target().is_some())
    });
    work.update(|view, window, cx| view.open_extract_component(window, cx));
    work.until("Extract Component did not open", |work| {
        work.read(|view, _| view.owned_popup() == Some(&Owned::ExtractComponent))
    });
}

#[gpui::test]
fn name_validation_and_native_composition_share_the_centered_form(cx: &mut TestAppContext) {
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("view.tsx", SOURCE);
        work.open(&path);
        select(work, SOURCE, JSX);
        open_extract(work);
        work.keys("enter");
        assert!(work.bounds("extract-component-error").is_some());
        work.mark("tiếng");
        work.settle();
        assert!(work.bounds("extract-component-dialog").is_some());
        work.update(|view, window, cx| {
            let bounds = view
                .input
                .line_bounds
                .expect("native name field is painted");
            assert!(view.bounds_for_range(0..5, bounds, window, cx).is_some());
        });
        work.keys("tab");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(session.field, Field::Name);
            assert_eq!(session.kind, Kind::Functional);
            assert!(view.input_composition().is_some());
        });
        work.keys("escape");
        work.read(|view, _| {
            assert_eq!(view.owned_popup(), Some(&Owned::ExtractComponent));
            assert!(view.input_composition().is_none());
            assert!(view.line_input.as_ref().unwrap().text().is_empty());
        });
        work.mark("Tiếng");
        work.keys("enter");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(session.name, "Tiếng");
            assert!(session.extraction.validate_name(&session.name).is_ok());
            assert_eq!(view.owned_popup(), Some(&Owned::ExtractComponent));
            assert!(view.input_composition().is_none());
        });
        work.keys("tab right");
        work.read(|view, _| {
            assert_eq!(
                view.refactor_gen.extract_component.as_ref().unwrap().kind,
                Kind::Class
            )
        });
        work.keys("escape");
        assert!(work.read(|view, _| view.owned_popup().is_none()));
    });
}

#[gpui::test]
fn refactor_this_offers_react_actions_only_in_jsx_and_incomplete_selection_has_a_reason(
    cx: &mut TestAppContext,
) {
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        for (file, source, selection, offered) in [
            ("plain.ts", "function view() { return 1; }", "1", false),
            ("plain.js", "function view() { return 1; }", "1", false),
            (
                "view.jsx",
                "function View() { return <b />; }",
                "<b />",
                true,
            ),
            ("view.tsx", SOURCE, "<b>{title", true),
        ] {
            let path = work.write(file, source);
            work.open(&path);
            select(work, source, selection);
            work.until("Refactor This is unavailable", |work| {
                work.read(|view, _| view.intentions_target().is_some())
            });
            work.keys("ctrl-t");
            work.until("Refactor This did not open", |work| {
                work.read(|view, _| view.intentions.is_some())
            });
            work.read(|view, _| {
                let popup = view.intentions.as_ref().unwrap();
                for id in [
                    ActionId::ExtractComponent,
                    ActionId::ConvertToFunctionComponent,
                    ActionId::ConvertToClassComponent,
                ] {
                    assert_eq!(popup.list.local.contains(&id), offered, "{file}, {id:?}");
                }
            });
            work.keys("escape");
        }
        work.update(|view, window, cx| view.open_extract_component(window, cx));
        work.until("Incomplete JSX did not display a refusal", |work| {
            work.read(|view, _| {
                view.dialog.as_ref().is_some_and(|dialog| {
                    dialog.title == "Extract Component" && dialog.body.contains("complete JSX")
                })
            })
        });
    });
}

#[gpui::test]
fn accepting_from_refactor_this_opens_preview_before_the_one_step_edit(cx: &mut TestAppContext) {
    const SERVER: &str = r#"
    if method == 'textDocument/hover':
        send(dict(id=message['id'], result=dict(contents=dict(kind='markdown',
            value='```typescript\n(parameter) title: string\n```'))))
"#;
    with_server_capabilities(
        cx,
        SERVER,
        "codeActionProvider=True, hoverProvider=True",
        |work, _| {
            let path = work.write("view.tsx", SOURCE);
            let id = work.open(&path);
            select(work, SOURCE, JSX);
            work.until("Refactor This is unavailable", |work| {
                work.read(|view, _| view.intentions_target().is_some())
            });
            work.keys("ctrl-t");
            work.until("Extract Component row did not load", |work| {
                work.read(|view, _| {
                    view.intentions
                        .as_ref()
                        .is_some_and(|popup| popup.list.loaded)
                })
            });
            work.keys("e x t r a c t");
            work.read(|view, _| {
                assert_eq!(
                    view.intentions
                        .as_ref()
                        .unwrap()
                        .list
                        .selected()
                        .unwrap()
                        .local,
                    Some(ActionId::ExtractComponent)
                );
            });
            work.keys("enter");
            work.visual
                .update(|window, cx| window.simulate_next_frame(cx));
            work.until("The row did not open Extract Component", |work| {
                work.read(|view, _| view.owned_popup() == Some(&Owned::ExtractComponent))
            });
            work.mark("TitleLabel");
            work.keys("enter enter");
            work.until("Extract Component did not open Refactor Preview", |work| {
                work.read(|view, _| view.refactor.preview.is_some())
            });
            assert_eq!(work.text(id), SOURCE);
            work.keys("space");
            work.read(|view, _| {
                let preview = view.refactor.preview.as_ref().unwrap();
                assert!(preview.can_apply());
                let model = preview.test_model();
                let plan = model.plan();
                assert_eq!(plan.files.len(), 1);
                assert!(
                    plan.files[0]
                        .changes
                        .iter()
                        .any(|change| change.text().contains("title: string"))
                );
            });
            work.keys("cmd-enter");
            work.until("Apply did not change the source", |work| {
                work.text(id).contains("<TitleLabel title={title} />")
            });
            work.keys("cmd-z");
            work.until("Undo did not restore the source", |work| {
                work.text(id) == SOURCE
            });
        },
    );
}

#[gpui::test]
fn separate_file_is_disabled_for_a_nonexported_module_binding(cx: &mut TestAppContext) {
    const PRIVATE: &str = "const message = 'hidden';\nfunction View() { return <b>{message}</b>; }";
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("private.tsx", PRIVATE);
        work.open(&path);
        select(work, PRIVATE, "<b>{message}</b>");
        open_extract(work);
        assert!(work.bounds("extract-component-separate-reason").is_some());
        work.click("extract-component-Create in a separate file");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(
                session.separate_reason.as_deref(),
                Some("message is a non-exported module binding.")
            );
            assert!(!session.separate);
        });
        assert!(
            work.bounds("extract-component-Project-relative path")
                .is_none()
        );
    });
}

#[gpui::test]
fn path_composition_stays_in_the_path_field_through_a_symlinked_root(cx: &mut TestAppContext) {
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let folder = tempfile::tempdir().unwrap();
        let parent = folder.path().join("parent");
        std::os::unix::fs::symlink(work.root.parent().unwrap(), &parent).unwrap();
        let link = parent.join(work.root.file_name().unwrap());
        work.until("Folder trust did not persist", |work| {
            work.read(|view, _| view.server_trust() == Some(true))
        });
        work.update(|view, _, cx| view.open_project(link.clone(), cx));
        work.read(|view, _| assert_eq!(view.project_root.as_deref(), Some(link.as_path())));
        let path = work.write("view.tsx", SOURCE);
        let id = work.open(&path);
        select(work, SOURCE, JSX);
        open_extract(work);
        work.mark("TitleLabel");
        work.keys("enter tab tab space tab");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(session.field, Field::Path);
            assert_eq!(session.path_text(), "TitleLabel.tsx");
            assert!(session.separate);
        });
        work.keys("cmd-a");
        work.mark("tiếng");
        work.settle();
        work.update(|view, window, cx| {
            let bounds = view
                .input
                .line_bounds
                .expect("native path field is painted");
            assert!(view.bounds_for_range(0..5, bounds, window, cx).is_some());
        });
        work.keys("tab");
        work.read(|view, _| {
            assert!(view.input_composition().is_some());
            assert_eq!(
                view.refactor_gen.extract_component.as_ref().unwrap().field,
                Field::Path
            );
        });
        work.keys("escape");
        work.read(|view, _| {
            assert!(view.input_composition().is_none());
            assert_eq!(view.line_input.as_ref().unwrap().text(), "TitleLabel.tsx");
        });
        work.keys("cmd-a");
        work.mark("Tiếng.tsx");
        work.keys("enter");
        work.read(|view, _| {
            let session = view.refactor_gen.extract_component.as_ref().unwrap();
            assert_eq!(session.field, Field::Path);
            assert_eq!(session.path_text(), "Tiếng.tsx");
            assert!(view.input_composition().is_none());
            assert_eq!(view.owned_popup(), Some(&Owned::ExtractComponent));
        });
        work.keys("tab");
        work.read(|view, _| {
            assert_eq!(
                view.refactor_gen.extract_component.as_ref().unwrap().field,
                Field::Name
            )
        });
        work.keys("enter");
        work.until("The edited path must reach Refactor Preview", |work| {
            work.read(|view, _| view.refactor.preview.is_some())
        });
        let destination = work.root.join("Tiếng.tsx");
        work.read(|view, _| {
            let preview = view.refactor.preview.as_ref().unwrap();
            let model = preview.test_model();
            assert!(preview.can_apply());
            assert!(model.plan().files.iter().any(|file| {
                file.key.path() == destination
                    && crate::refactor_preview::test_display_path(view, file.key.path())
                        == "Tiếng.tsx"
            }));
        });
        assert!(!destination.exists());
        assert_eq!(work.text(id), SOURCE);
    });
}

#[gpui::test]
fn to_function_uses_refactor_preview_and_one_undo(cx: &mut TestAppContext) {
    const COUNTER: &str = include_str!("../../../fixtures/react-sample/src/counter.tsx");
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("counter.tsx", COUNTER);
        let id = work.open(&path);
        select(work, COUNTER, "Counter");
        work.until("Refactor This is unavailable", |work| {
            work.read(|view, _| view.intentions_target().is_some())
        });
        work.keys("ctrl-t");
        work.until("Convert to Function Component row did not load", |work| {
            work.read(|view, _| {
                view.intentions.as_ref().is_some_and(|popup| {
                    popup.list.loaded
                        && popup
                            .list
                            .local
                            .contains(&ActionId::ConvertToFunctionComponent)
                })
            })
        });
        work.keys("f u n c t i o n");
        work.read(|view, _| {
            assert_eq!(
                view.intentions
                    .as_ref()
                    .unwrap()
                    .list
                    .selected()
                    .unwrap()
                    .local,
                Some(ActionId::ConvertToFunctionComponent)
            );
        });
        work.keys("enter");
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.until(
            "Convert to Function Component did not open Refactor Preview",
            |work| {
                work.read(|view, _| {
                    view.refactor
                        .preview
                        .as_ref()
                        .is_some_and(|preview| preview.can_apply())
                })
            },
        );
        assert_eq!(work.text(id), COUNTER);
        work.keys("cmd-enter");
        work.until("Apply did not convert the class", |work| {
            work.text(id).contains("function Counter")
        });
        work.keys("cmd-z");
        work.until("Undo did not restore the class", |work| {
            work.text(id) == COUNTER
        });
    });
}

#[gpui::test]
fn to_class_uses_the_jsx_badge_in_refactor_preview_and_one_undo(cx: &mut TestAppContext) {
    const BADGE: &str = include_str!("../../../fixtures/react-sample/src/badge.jsx");
    const CAPABILITIES: &str = "codeActionProvider=True, referencesProvider=True";
    const SERVER: &str = r#"
    if method == 'textDocument/references':
        send(dict(id=message['id'], result=[]))
"#;
    with_server_capabilities(cx, SERVER, CAPABILITIES, |work, _| {
        let path = work.write("badge.jsx", BADGE);
        let id = work.open(&path);
        select(work, BADGE, "Badge");
        work.until("Refactor This is unavailable", |work| {
            work.read(|view, _| view.intentions_target().is_some())
        });
        work.keys("ctrl-t");
        work.until("Convert to Class Component row did not load", |work| {
            work.read(|view, _| {
                view.intentions.as_ref().is_some_and(|popup| {
                    popup.list.loaded
                        && popup
                            .list
                            .local
                            .contains(&ActionId::ConvertToClassComponent)
                })
            })
        });
        work.keys("c l a s s");
        work.read(|view, _| {
            assert_eq!(
                view.intentions
                    .as_ref()
                    .unwrap()
                    .list
                    .selected()
                    .unwrap()
                    .local,
                Some(ActionId::ConvertToClassComponent)
            );
        });
        work.keys("enter");
        work.visual
            .update(|window, cx| window.simulate_next_frame(cx));
        work.until(
            "Convert to Class Component did not open Refactor Preview",
            |work| {
                work.read(|view, _| {
                    view.refactor
                        .preview
                        .as_ref()
                        .is_some_and(|preview| preview.can_apply())
                })
            },
        );
        assert_eq!(work.text(id), BADGE);
        work.keys("cmd-enter");
        work.until("Apply did not convert the function", |work| {
            work.text(id).contains("class Badge")
        });
        let changed = work.text(id);
        assert!(
            changed.contains("import { Component } from \"react\";"),
            "{changed}"
        );
        assert!(
            changed.contains("const { label } = this.props;"),
            "{changed}"
        );
        assert!(
            changed.contains("return <strong>{label}</strong>;"),
            "{changed}"
        );
        work.keys("cmd-z");
        work.until("Undo did not restore the function", |work| {
            work.text(id) == BADGE
        });
    });
}

#[gpui::test]
fn to_class_refuses_non_jsx_uses_in_an_unopened_file(cx: &mut TestAppContext) {
    use crate::state::react_refactor::Conversion;

    const BADGE: &str = "export function Badge() { return <span />; }\n";
    const SERVER: &str = r#"
    if method == 'textDocument/references':
        params = message['params']
        uri = params['textDocument']['uri']
        caller = uri.rsplit('/', 1)[0] + '/caller.tsx'
        refs = [(uri, 0, 16, 5), (caller, 0, 18, 5), (caller, 1, 23, 5), (caller, 2, 21, 5)]
        send(dict(id=message['id'], result=[dict(uri=file, range=dict(
            start=dict(line=line, character=start), end=dict(line=line, character=start+length)))
            for file, line, start, length in refs if params['position']['character'] == 16]))
"#;
    with_server_capabilities(
        cx,
        SERVER,
        "codeActionProvider=True, referencesProvider=True",
        |work, _| {
            work.write("tsconfig.json", "{}");
            let path = work.write("badge.tsx", BADGE);
            let caller = work.write(
            "caller.tsx",
            "import { Badge as Alias } from './badge';\nexport const render = <Alias />;\nexport const value = Alias();\n",
        );
            let id = work.open(&path);
            work.until("The references server is not ready", |work| {
                work.read(|view, _| view.intentions_target().is_some())
            });
            for (usage, reason) in [
                ("Alias()", "called directly"),
                ("Alias  ", "used as a value"),
            ] {
                std::fs::write(&caller, format!(
                "import {{ Badge as Alias }} from './badge';\nexport const render = <Alias />;\nexport const value = {usage};\n"
            )).unwrap();
                work.update(|view, window, cx| {
                    view.select_at(7, false, false, cx);
                    view.convert_react_component(Conversion::ToClass, window, cx);
                });
                work.until("Conversion did not produce a result", |work| {
                    work.read(|view, _| view.dialog.is_some() || view.refactor.preview.is_some())
                });
                work.read(|view, _| {
                    assert!(
                        view.refactor.preview.is_none(),
                        "An ordinary use must refuse conversion"
                    );
                    let dialog = view.dialog.as_ref().unwrap();
                    assert_eq!(dialog.title, "Convert to Class Component");
                    assert!(dialog.body.contains(reason), "{}", dialog.body);
                    assert!(dialog.body.contains("caller.tsx:3"), "{}", dialog.body);
                    assert!(
                        !dialog
                            .body
                            .contains(&work.root.to_string_lossy().to_string())
                    );
                });
                work.keys("escape");
                assert_eq!(work.text(id), BADGE);
            }
        },
    );
}

#[gpui::test]
fn to_class_refuses_the_hook_and_leaves_the_source_untouched(cx: &mut TestAppContext) {
    use crate::state::react_refactor::Conversion;
    const HOOK: &str = "export function View() { return <b>{React.useId()}</b>; }";
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("hook.tsx", HOOK);
        let id = work.open(&path);
        select(work, HOOK, "View");
        work.until("The script server is not ready", |work| {
            work.read(|view, _| view.intentions_target().is_some())
        });
        work.update(|view, window, cx| {
            view.convert_react_component(Conversion::ToClass, window, cx)
        });
        work.until("The hook refusal did not reach the notice", |work| {
            work.read(|view, _| {
                view.dialog.as_ref().is_some_and(|dialog| {
                    dialog.title == "Convert to Class Component"
                        && dialog.body.contains("calls the hook useId")
                })
            })
        });
        work.read(|view, _| assert!(view.refactor.preview.is_none()));
        assert_eq!(work.text(id), HOOK);
    });
}
