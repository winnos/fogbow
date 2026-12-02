use gpui::{Bounds, EntityInputHandler, TestAppContext, point, size};

use crate::{
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::generate::Command,
    theme_adapter::{ThemeAdapter, color, length},
};

#[gpui::test]
fn generate_rows_follow_the_class_body_and_test_path(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "class Account {\n    _name: string;\n}\n";
    let file = work.write("account.ts", source);
    work.open(&file);
    work.keys("cmd-n");
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), 1);
        assert!(items[0].text.starts_with("Test File… · "));
        assert!(!items[0].enabled);
    });
    work.keys("escape");
    work.update(|view, _, cx| {
        view.select_at(source.find("_name").unwrap(), false, false, cx);
    });
    work.settle();
    work.keys("cmd-n");
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), Command::ALL.len());
        for (index, (item, command)) in items.iter().zip(Command::ALL).enumerate() {
            assert!(item.text.starts_with(command.title()));
            assert_eq!(item.enabled, index < 3);
            assert_eq!(item.text.contains(" · "), !item.enabled);
        }
    });
    work.keys("escape");
    let test = work.write("account.test.ts", "test('loads', () => {});");
    work.open(&test);
    work.keys("cmd-n");
    work.read(|view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "Nothing to generate here");
    });
}

#[gpui::test]
fn generate_filter_paints_marked_text_and_keeps_composition_keys_in_the_query(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "class Account { _id: number; }";
    let file = work.write("account.ts", source);
    let id = work.open(&file);
    work.update(|view, _, cx| view.select_at(source.find("_id").unwrap(), false, false, cx));
    work.settle();
    work.keys("cmd-n");
    work.mark("tiếng");
    work.update(|view, window, cx| {
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
        let mark = view
            .bounds_for_range(0..5, view.input.line_bounds.unwrap(), window, cx)
            .unwrap();
        let a = cx.global::<ThemeAdapter>();
        let origin = point(
            mark.origin.x,
            mark.bottom() - length(a.scales.border.hairline),
        );
        let underline = Bounds::from_corners(
            window.pixel_snap_point(origin),
            window.pixel_snap_point(mark.bottom_right()),
        )
        .scale(window.scale_factor());
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == color(a.theme.color.text_primary).into() && quad.bounds == underline
        }));
    });
    work.keys("tab");
    assert!(work.read(|view, _| view.input_composition().is_some()));
    work.keys("escape");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::Generate));
        assert!(view.input_composition().is_none());
        assert!(view.line_input.as_ref().unwrap().text().is_empty());
    });
    work.mark("Constructor");
    work.keys("enter");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::Generate));
        assert!(view.input_composition().is_none());
        assert_eq!(
            view.line_input.as_ref().unwrap().buffer.serialize(),
            "Constructor"
        );
    });
    assert_eq!(work.text(id), source);
    work.keys("enter");
    assert!(work.bounds("generate-checklist").is_some());
}

#[gpui::test]
fn generate_popup_flips_above_a_caret_at_the_bottom(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual
        .simulate_resize(size(length(850.), length(570.)));
    let source = format!(
        "{}class Account {{ _name = ''; }}",
        "// account\n".repeat(60)
    );
    let file = work.write("account.ts", &source);
    work.open(&file);
    let byte = source.find("_name").unwrap();
    work.update(|view, _, cx| view.select_at(byte, false, false, cx));
    work.settle();
    work.keys("cmd-n");
    let panel = work.bounds("generate-popup").unwrap();
    let (anchor, area) =
        work.update(|view, window, cx| view.caret_anchor_rect(byte, window, cx).unwrap());
    assert!(anchor.y + anchor.height > area.y + area.height - f32::from(panel.size.height));
    assert!(
        f32::from(panel.bottom()) <= anchor.y,
        "{panel:?}, {anchor:?}"
    );
}
#[gpui::test]
fn generate_checklist_has_no_text_field_and_inserts_only_checked_members(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "class Account extends Base {\n    id: number;\n    name: string;\n}\n";
    let file = work.write("account.ts", source);
    let id = work.open(&file);
    work.update(|view, _, cx| view.select_at(source.find("id").unwrap(), false, false, cx));
    work.settle();
    work.keys("cmd-n enter");
    assert!(work.bounds("generate-checklist").is_some());
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::GenerateMembers));
        assert!(view.line_input.is_none());
    });
    work.keys("a");
    work.read(|view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        assert!(state.query().is_empty());
        assert_eq!(state.filtered.len(), 2);
    });
    work.keys("escape");
    assert!(work.bounds("generate-popup").is_some());
    work.keys("enter shift-cmd-a enter");
    assert_eq!(work.text(id), source);
    assert!(work.bounds("generate-checklist").is_some());
    work.keys("cmd-a down space enter");
    assert_eq!(
        work.text(id),
        "class Account extends Base {\n    id: number;\n    name: string;\n    constructor(id: number) {\n        super();\n        this.id = id;\n    }\n}\n"
    );
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        let byte = doc.selections.selections[0].head;
        assert_eq!(
            doc.buffer
                .as_ref()
                .unwrap()
                .slice(byte - 1..byte + 1)
                .unwrap()
                .to_string(),
            "()"
        );
        assert!(doc.snippet.is_some());
    });
    work.keys("tab cmd-z");
    assert_eq!(work.text(id), source);
    assert!(!work.read(|view, _| view.documents.active().unwrap().history.can_undo()));
}

#[gpui::test]
fn generate_checklist_virtualizes_wide_classes_and_reveals_the_cursor(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let fields = (0..80)
        .map(|index| format!("    field{index}: number;\n"))
        .collect::<String>();
    let source = format!("class Wide {{\n{fields}}}\n");
    let file = work.write("wide.ts", &source);
    work.open(&file);
    work.update(|view, _, cx| view.select_at(source.find("field0").unwrap(), false, false, cx));
    work.settle();
    work.keys("cmd-n enter");
    assert!(work.bounds("generate-member-0").is_some());
    assert!(work.bounds("generate-member-79").is_none());
    work.keys("up");
    assert!(work.bounds("generate-member-79").is_some());
    assert!(work.bounds("generate-member-0").is_none());
}

#[gpui::test]
fn generate_setter_uses_the_hover_type_in_one_editor_undo(cx: &mut TestAppContext) {
    use crate::refactor_test_support::with_server_capabilities;

    let script = r#"
    if method == 'textDocument/hover':
        send(dict(id=message['id'], result=dict(contents=dict(
            language='typescript', value='(property) Account._id: number'))))
"#;
    with_server_capabilities(cx, script, "hoverProvider=True", |work, fixture| {
        let source = "class Account {\n    _id = 1;\n}\n";
        let path = work.write("account.ts", source);
        let id = work.open(&path);
        work.until("server did not acknowledge the editor version", |work| {
            work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                view.language_server_ready()
                    && view.lsp_versions.iter().any(|((_, key), (version, _))| {
                        doc.key() == Some(key) && *version == doc.version
                    })
            })
        });
        work.update(|view, _, cx| view.select_at(source.find("_id").unwrap(), false, false, cx));
        work.settle();
        work.keys("cmd-n down enter enter");
        work.until("setter was not generated", |work| work.text(id) != source);
        assert!(
            fixture
                .messages()
                .iter()
                .any(|frame| frame["method"] == "textDocument/hover")
        );
        assert!(
            work.text(id)
                .contains("set id(value: number) {\n        this._id = value;")
        );
        work.keys("cmd-z");
        assert_eq!(work.text(id), source);
    });
}
#[gpui::test]
fn generate_accessors_confirm_applies_both_field_edits_with_one_command_z(cx: &mut TestAppContext) {
    use crate::refactor_test_support::with_server_capabilities;

    let script = r#"
    if method == 'textDocument/codeAction' and message['params']['context'].get('only') == ['refactor.rewrite.property.generateAccessors']:
        params = message['params']
        line = params['range']['start']['line']
        field = {1: 'id', 2: 'total'}[line]
        edit = dict(range=dict(start=dict(line=line, character=0), end=dict(line=line+1, character=0)),
                    newText=f'    _{field} = 1;\n    get {field}() {{ return this._{field}; }}\n'
                            f'    set {field}(value) {{ this._{field} = value; }}\n')
        send(dict(id=message['id'], result=[dict(title='Generate accessors',
             kind='refactor.rewrite.property.generateAccessors',
             edit=dict(changes={params['textDocument']['uri']: [edit]}))]))
"#;
    with_server_capabilities(cx, script, "codeActionProvider=True", |work, fixture| {
        let source = "class Account {\n    id = 1;\n    total = 1;\n}\n";
        let path = work.write("account.ts", source);
        let id = work.open(&path);
        work.until("server did not acknowledge the editor version", |work| {
            work.read(|view, _| {
                let doc = view.documents.active().unwrap();
                view.language_server_ready()
                    && view.lsp_versions.iter().any(|((_, key), (version, _))| {
                        doc.key() == Some(key) && *version == doc.version
                    })
            })
        });
        work.update(|view, _, cx| view.select_at(source.find("id =").unwrap(), false, false, cx));
        work.settle();
        work.keys("cmd-n enter");
        work.read(|view, _| {
            assert_eq!(view.owned_popup(), Some(&Owned::GenerateMembers));
            assert_eq!(view.popup.as_ref().unwrap().state.items.len(), 2);
        });
        work.keys("enter");
        work.until("combined accessors were not applied", |work| {
            work.text(id) != source && !work.read(|view, _| view.file_operation)
        });
        let result = work.text(id);
        assert!(result.contains("get id()") && result.contains("set id("));
        assert!(result.contains("get total()") && result.contains("set total("));
        let requests = fixture
            .messages()
            .into_iter()
            .filter(|frame| {
                frame["method"] == "textDocument/codeAction"
                    && frame["params"]["context"]["only"]
                        == serde_json::json!(["refactor.rewrite.property.generateAccessors"])
            })
            .collect::<Vec<_>>();
        assert_eq!(requests.len(), 2);
        work.keys("cmd-z");
        work.until("workspace undo did not finish", |work| {
            work.text(id) == source
        });
    });
}

#[gpui::test]
fn implement_members_shortcut_selects_and_undoes_the_code_fix(cx: &mut TestAppContext) {
    use crate::refactor_test_support::with_server_capabilities;

    let script = r#"
    if method == 'textDocument/codeAction':
        params = message['params']
        if params['context'].get('only') == ['quickfix']:
            assert [d['code'] for d in params['context']['diagnostics']] == [2420]
            pos = dict(line=2, character=0)
            edit = dict(range=dict(start=pos, end=pos),
                        newText='    one() { throw new Error("Method not implemented."); }\n'
                                '    two() { throw new Error("Method not implemented."); }\n')
            command = dict(title='', command='_typescript.applyCodeActionCommand',
                           arguments=[dict(action=dict(fixName='fixClassIncorrectlyImplementsInterface'))])
            send(dict(id=message['id'], result=[dict(title='Implement interface',
                 kind='quickfix', command=command,
                 edit=dict(changes={params['textDocument']['uri']: [edit]}))]))
"#;
    with_server_capabilities(
        cx,
        script,
        "codeActionProvider=True, executeCommandProvider=dict(commands=['_typescript.applyCodeActionCommand'])",
        |work, _| {
            let source = "interface Named { one(): void; two(): void; }\nclass Account implements Named {\n    _id = 0;\n}\n";
            let path = work.write("account.ts", source);
            let id = work.open(&path);
            work.until("server did not acknowledge the editor version", |work| {
                work.read(|view, _| {
                    let doc = view.documents.active().unwrap();
                    view.language_server_ready()
                        && view.lsp_versions.iter().any(|((_, key), (version, _))| {
                            doc.key() == Some(key) && *version == doc.version
                        })
                })
            });
            work.update(|view, _, cx| {
                view.select_at(source.find("_id").unwrap(), false, false, cx)
            });
            work.settle();
            work.keys("ctrl-i");
            work.until("Implement Members did not show its checklist", |work| {
                work.read(|view, _| view.owned_popup() == Some(&Owned::GenerateMembers))
            });
            work.keys("down space enter");
            work.until("selected implementation was not applied", |work| {
                work.text(id) != source && !work.read(|view, _| view.file_operation)
            });
            assert!(work.text(id).contains("one() {"));
            assert!(!work.text(id).contains("two() {"));
            work.keys("cmd-z");
            work.until("workspace undo did not finish", |work| {
                work.text(id) == source
            });
        },
    );
}

#[gpui::test]
fn override_members_shortcut_inserts_a_forwarder_with_one_undo(cx: &mut TestAppContext) {
    use crate::refactor_test_support::with_server_capabilities;

    let script = r#"
    if method == 'workspace/executeCommand' and message['params']['command'] == 'typescript.tsserverRequest':
        name, args = message['params']['arguments']
        assert name == 'definition'
        location = dict(file=args['file'], start=dict(line=1, offset=7), end=dict(line=1, offset=11))
        send(dict(id=message['id'], result=dict(type='response', success=True, body=[location])))
"#;
    with_server_capabilities(
        cx,
        script,
        "codeActionProvider=True, executeCommandProvider=dict(commands=['typescript.tsserverRequest'])",
        |work, _| {
            let source = "class Base { greet(name: string) { return name; } }\nclass Child extends Base {\n    value = 0;\n}\n";
            let path = work.write("child.ts", source);
            let id = work.open(&path);
            work.until("server did not acknowledge the editor version", |work| {
                work.read(|view, _| {
                    let doc = view.documents.active().unwrap();
                    view.language_server_ready()
                        && view.lsp_versions.iter().any(|((_, key), (version, _))| {
                            doc.key() == Some(key) && *version == doc.version
                        })
                })
            });
            work.update(|view, _, cx| {
                view.select_at(source.find("value").unwrap(), false, false, cx)
            });
            work.settle();
            work.keys("ctrl-o");
            work.until("Override Methods did not show its checklist", |work| {
                work.read(|view, _| view.owned_popup() == Some(&Owned::GenerateMembers))
            });
            work.keys("enter");
            assert!(work.text(id).contains("return super.greet(name);"));
            work.keys("cmd-z");
            assert_eq!(work.text(id), source);
        },
    );
}

fn with_cross_file_override(
    cx: &mut TestAppContext,
    base: &str,
    check: impl FnOnce(&mut Workbench, &str),
) {
    use crate::refactor_test_support::with_server_capabilities;

    let script = r#"
    if method == 'workspace/executeCommand' and message['params']['command'] == 'typescript.tsserverRequest':
        name, args = message['params']['arguments']
        assert name == 'definition'
        definitions = []
        if args['file'].endswith('child.ts'):
            file = args['file'].replace('child.ts', 'base.ts')
            definitions.append(dict(file=file, start=dict(line=1, offset=14), end=dict(line=1, offset=18)))
        send(dict(id=message['id'], result=dict(type='response', success=True, body=definitions)))
"#;
    with_server_capabilities(
        cx,
        script,
        "codeActionProvider=True, executeCommandProvider=dict(commands=['typescript.tsserverRequest'])",
        |work, _| {
            let source =
                "import { Base } from './base';\nclass Child extends Base {\n    value = 0;\n}\n";
            work.write("base.ts", base);
            let path = work.write("child.ts", source);
            work.open(&path);
            work.until("server did not acknowledge the editor version", |work| {
                work.read(|view, _| {
                    let doc = view.documents.active().unwrap();
                    view.language_server_ready()
                        && view.lsp_versions.iter().any(|((_, key), (version, _))| {
                            doc.key() == Some(key) && *version == doc.version
                        })
                })
            });
            work.update(|view, _, cx| {
                view.select_at(source.find("value").unwrap(), false, false, cx)
            });
            work.settle();
            work.keys("ctrl-o");
            work.until("Override Methods did not show its checklist", |work| {
                work.read(|view, _| view.owned_popup() == Some(&Owned::GenerateMembers))
            });
            check(work, source);
        },
    );
}

#[gpui::test]
fn override_checklist_imports_exported_signature_names_and_disables_private_ones(
    cx: &mut TestAppContext,
) {
    with_cross_file_override(
        cx,
        "export class Base { run(value: Payload = DEFAULT): Payload { return value; } hidden(value: Private) { return value; } secret(value = PRIVATE_DEFAULT) { return value; } missing(value: Missing) { return value; } }\nexport type Payload = number;\nexport const DEFAULT = 0;\ntype Private = string;\nconst PRIVATE_DEFAULT = 1;",
        |work, source| {
            let id = work.read(|view, _| view.documents.active().unwrap().id);
            work.read(|view, _| {
                let items = &view.popup.as_ref().unwrap().state.items;
                assert!(items.iter().any(|item| item.enabled && item.text == "run"));
                for (method, dependency) in [
                    ("hidden", "Private"),
                    ("secret", "PRIVATE_DEFAULT"),
                    ("missing", "Missing"),
                ] {
                    assert!(items.iter().any(|item| !item.enabled
                        && item.text.starts_with(method)
                        && item.text.contains(dependency)));
                }
            });
            work.keys("enter");
            let text = work.text(id);
            assert!(text.lines().any(|line| line.starts_with("import")
                && line.contains("Payload")
                && line.contains("./base")));
            assert!(text.lines().any(|line| line.starts_with("import")
                && line.contains("DEFAULT")
                && line.contains("./base")));
            assert!(text.contains("run(value: Payload = DEFAULT): Payload"));
            assert!(!text.contains("hidden(") && !text.contains("secret("));
            work.keys("cmd-z");
            assert_eq!(work.text(id), source);
        },
    );
}

#[gpui::test]
fn override_checklist_refuses_insertion_after_the_base_changes(cx: &mut TestAppContext) {
    with_cross_file_override(cx, "export class Base { run() {} }", |work, source| {
        let id = work.read(|view, _| view.documents.active().unwrap().id);
        work.write("base.ts", "export class Base { replacement() {} }");
        work.keys("enter");
        work.until("a changed base should produce a refusal", |work| {
            work.read(|view, _| view.dialog.is_some()) || work.text(id) != source
        });
        assert_eq!(work.text(id), source);
        work.read(|view, _| {
            let dialog = view.dialog.as_ref().unwrap();
            assert!(dialog.title.contains("override"));
        });
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn generate_test_file_opens_the_created_file_and_undo_trashes_it(cx: &mut TestAppContext) {
    use crate::state::refactor::Direction;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let stem = format!(
        "account-{}",
        root.path().file_name().unwrap().to_str().unwrap()
    );
    work.write("package.json", r#"{"devDependencies":{"vitest":"1.0.0"}}"#);
    let source = work.write(&format!("{stem}.ts"), "export const account = 0;\n");
    work.open(&source);
    work.keys("cmd-n enter");
    let created = work.root.join(format!("{stem}.test.ts"));
    work.until("the coordinator did not open the generated test", |work| {
        work.read(|view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.matches_file_path(&created) && doc.buffer.is_some())
                && !view.file_operation
        })
    });
    assert!(created.is_file());
    work.keys("cmd-z");
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Undo Create Test File (1 file)?"
        );
    });
    work.keys("tab enter");
    work.until("workspace Undo did not trash the generated test", |work| {
        !created.exists() && work.read(|view, _| !view.file_operation)
    });
    work.read(|view, _| {
        assert!(
            view.documents
                .tabs
                .iter()
                .all(|doc| !doc.matches_file_path(&created))
        );
        assert_eq!(
            view.workspace_history
                .newest(Direction::Redo)
                .unwrap()
                .label,
            "Create Test File"
        );
    });
    assert!(source.is_file());
}
