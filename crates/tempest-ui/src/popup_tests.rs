use crate::{
    foundation::Foundation,
    input::tests::setup,
    state::actions::{ACTIONS, ActionId},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};

fn query(owner: &Entity<Foundation>, v: &VisualTestContext) -> String {
    owner.read_with(v, |view, _| view.line_input.as_ref().unwrap().text())
}
fn names(owner: &Entity<Foundation>, v: &VisualTestContext) -> Vec<String> {
    owner.read_with(v, |view, _| {
        let p = &view.popup.as_ref().unwrap().state;
        p.filtered
            .iter()
            .map(|m| p.items[m.index].text.clone())
            .collect()
    })
}
fn palette(v: &mut VisualTestContext) {
    v.simulate_keystrokes("cmd-shift-p");
    v.run_until_parked();
}

#[test]
fn every_lsp_symbol_kind_maps_to_a_glyph_and_an_ink() {
    use crate::state::symbols::{Ink::*, glyph};
    let expected = [
        ("module", Keyword),
        ("module", Keyword),
        ("module", Keyword),
        ("module", Keyword),
        ("class", Type),
        ("method", Function),
        ("property", Property),
        ("property", Property),
        ("method", Function),
        ("enum", Type),
        ("interface", Type),
        ("function", Function),
        ("variable", Variable),
        ("constant", Constant),
        ("variable", Variable),
        ("variable", Variable),
        ("variable", Variable),
        ("variable", Variable),
        ("variable", Variable),
        ("variable", Variable),
        ("variable", Variable),
        ("constant", Constant),
        ("type", Type),
        ("variable", Variable),
        ("variable", Variable),
        ("type", Type),
    ];
    for (index, (name, ink)) in expected.iter().enumerate() {
        assert_eq!(
            glyph(index as u32 + 1),
            (format!("icons/symbol-{name}.svg").as_str(), *ink)
        );
    }
    assert_eq!(glyph(999), ("icons/symbol-variable.svg", Variable));
}
#[gpui::test]
fn a_symbol_row_paints_its_kind_glyph_name_and_secondary_text(cx: &mut TestAppContext) {
    use crate::state::symbols::{Row, SymbolList, SymbolSession};
    let (_fixture, owner, mut v) = crate::navigation::tests::symbol_row_setup(cx);
    for appearance in [
        crate::state::theme::Appearance::Dark,
        crate::state::theme::Appearance::Light,
    ] {
        v.update(|window, app| {
            app.set_global(crate::theme_adapter::ThemeAdapter::new(appearance));
            owner.update(app, |view, cx| {
                let origin = view.navigation.checkpoint(&view.documents, 1);
                let target = crate::state::lsp::DefinitionTarget {
                    key: view.documents.active().unwrap().key().unwrap().clone(),
                    position: tempest_lsp::sync::Position {
                        line: 0,
                        character: 0,
                    },
                    encoding: tempest_lsp::lifecycle::Encoding::Utf16,
                };
                let mut symbols = SymbolSession::new(SymbolList::Targets, origin);
                symbols.rows = vec![Row {
                    name: "Widget".into(),
                    secondary: "module · src/widget.ts:1".into(),
                    kind: Some(5),
                    depth: 0,
                    target,
                    byte: None,
                }]
                .into();
                view.open_target_list(symbols, window, cx);
            });
        });
        v.run_until_parked();
        assert!(v.debug_bounds("picker-row-0").is_some());
        assert!(
            v.debug_bounds("symbol-glyph-icons/symbol-class.svg")
                .is_some()
        );
        assert!(v.debug_bounds("symbol-name").unwrap().size.width > gpui::Pixels::default());
        assert!(v.debug_bounds("symbol-secondary").unwrap().size.width > gpui::Pixels::default());
        v.simulate_keystrokes("escape");
    }
    let session = owner
        .update(&mut v, |view, _| view.take_language_server_for_shutdown())
        .unwrap();
    crate::state::lsp::tests::runtime().block_on(session.shutdown());
}
#[gpui::test]
fn palette_opens_filters_and_runs_toggle_project(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    let before = v.debug_bounds("project-region");
    palette(&mut v);
    v.simulate_input("project");
    assert_eq!(
        names(&owner, &v),
        [
            "Project",
            "Reveal in Project Tree",
            "Update Project",
            "Close Project",
            "Refresh Project Errors"
        ]
    );
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    v.update(|window, app| {
        window.simulate_next_frame(app);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.popup.is_none()));
    assert_ne!(v.debug_bounds("project-region").is_some(), before.is_some());
}
#[gpui::test]
fn typing_into_palette_with_no_tab_open_filters(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    owner.update(&mut v, |view, _| {
        view.documents.tabs.clear();
        view.documents.active = None;
    });
    palette(&mut v);
    v.simulate_input("project");
    assert_eq!(query(&owner, &v), "project");
    assert_eq!(
        names(&owner, &v),
        [
            "Project",
            "Reveal in Project Tree",
            "Update Project",
            "Close Project",
            "Refresh Project Errors"
        ]
    );
    owner.read_with(&v, |view, _| {
        let palette = &view.popup.as_ref().unwrap().state;
        assert!(!palette.items[palette.filtered[1].index].enabled);
        assert!(!palette.items[palette.filtered[2].index].enabled);
    });
}
#[gpui::test]
fn printable_key_reaches_the_query_exactly_once(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_keystrokes("p");
    assert_eq!(query(&owner, &v), "p");
}
#[gpui::test]
fn palette_backspace_reconstruction_filters_on_the_final_word(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_keystrokes("p r o j e c t backspace backspace backspace");
    v.simulate_input("ếct");
    assert_eq!(query(&owner, &v), "projếct");
    assert_eq!(
        names(&owner, &v),
        [
            "Project",
            "Reveal in Project Tree",
            "Update Project",
            "Close Project",
            "Refresh Project Errors"
        ]
    );
}
#[gpui::test]
fn palette_filters_on_marked_text_before_commit(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("pro");
    assert_eq!(query(&owner, &v), "pro");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "jếct", None, window, cx)
        })
    });
    v.run_until_parked();
    assert_eq!(query(&owner, &v), "projếct");
    assert_eq!(
        names(&owner, &v),
        [
            "Project",
            "Reveal in Project Tree",
            "Update Project",
            "Close Project",
            "Refresh Project Errors"
        ]
    );
    owner.read_with(&v, |view, _| {
        assert!(view.line_input.as_ref().unwrap().composition().is_some())
    });
}
#[gpui::test]
fn enter_during_composition_does_not_accept_a_row(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("pro");
    assert_eq!(query(&owner, &v), "pro");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ject", None, window, cx)
        })
    });
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
}
#[gpui::test]
fn palette_lists_built_actions_only_with_their_shortcuts(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    owner.read_with(&v, |view, _| {
        let p = view.popup.as_ref().unwrap();
        assert_eq!(
            p.actions,
            ACTIONS
                .iter()
                .filter(|s| s.is_built() && s.palette_listable)
                .map(|s| s.id)
                .collect::<Vec<_>>()
        );
        assert!(!p.actions.contains(&ActionId::OpenRecent));
        assert!(
            !p.state.items[p
                .actions
                .iter()
                .position(|id| *id == ActionId::Redo)
                .unwrap()]
            .enabled
        );
    });
    v.simulate_input(ActionId::Copy.spec().title);
    v.run_until_parked();
    assert!(v.debug_bounds("picker-shortcut-⌘C").is_some());
    assert_eq!(
        ActionId::CommandPalette.spec().shortcut.unwrap().text(),
        "⇧⌘P"
    );
}
#[gpui::test]
fn palette_run_copy_copies_the_editor_selection(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    v.simulate_keystrokes("cmd-a");
    palette(&mut v);
    v.simulate_input("copy");
    assert_eq!(
        names(&owner, &v),
        [
            "Copy",
            "Copy Reference",
            "Compile TypeScript",
            "Clone Repository…",
        ]
    );
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    v.update(|window, app| {
        window.simulate_next_frame(app);
    });
    v.run_until_parked();
    v.update(|_, app| {
        assert_eq!(
            app.read_from_clipboard().unwrap().text().unwrap(),
            "original"
        )
    });
}
#[gpui::test]
fn escape_closes_and_returns_focus_to_the_editor(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    palette(&mut v);
    v.simulate_keystrokes("escape");
    v.simulate_input("editor");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none() && view.editor_focused());
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            "editor"
        );
    });
}
#[gpui::test]
fn cmd_w_with_palette_open_leaves_the_tab_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_keystrokes("cmd-w cmd-s cmd-q cmd-1 cmd-[");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.tabs.len(), 1);
        assert!(view.popup.is_some() && !view.quit_started && view.dialog.is_none());
        for spec in ACTIONS {
            let live = matches!(
                spec.id,
                ActionId::Undo
                    | ActionId::Redo
                    | ActionId::Cut
                    | ActionId::Copy
                    | ActionId::Paste
                    | ActionId::SelectAll
                    | ActionId::GoToFile
                    | ActionId::CommandPalette
                    | ActionId::PasteSimple
            );
            if !live {
                assert!(!spec.enabled(&view.action_context(), true), "{:?}", spec.id);
            }
        }
    });
}
#[gpui::test]
fn paste_into_palette_with_no_tab_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    owner.update(&mut v, |view, _| {
        view.documents.tabs.clear();
        view.documents.active = None;
    });
    palette(&mut v);
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("project".into())));
    v.simulate_keystrokes("cmd-v");
    assert_eq!(query(&owner, &v), "project");
    assert_eq!(
        names(&owner, &v),
        [
            "Project",
            "Reveal in Project Tree",
            "Update Project",
            "Close Project",
            "Refresh Project Errors"
        ]
    );
}
#[gpui::test]
fn paste_into_palette_over_a_read_only_document(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    owner.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().read_only_reason = Some("Definition target".into())
    });
    palette(&mut v);
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("project".into())));
    v.simulate_keystrokes("cmd-v");
    assert_eq!(query(&owner, &v), "project");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().version, 0)
    });
}
#[gpui::test]
fn cmd_c_in_palette_copies_the_selected_query_text(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("query");
    v.simulate_keystrokes("cmd-a cmd-c");
    v.update(|_, app| assert_eq!(app.read_from_clipboard().unwrap().text().unwrap(), "query"));
    assert_eq!(query(&owner, &v), "query");
}
#[gpui::test]
fn cmd_z_in_palette_leaves_the_document_version_unchanged(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("query");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(query(&owner, &v), "");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.version, 0);
        assert!(!doc.dirty && !doc.history.can_undo());
        assert_eq!(doc.server_snapshot().unwrap().serialize(), "original");
    });
}

#[gpui::test]
fn picker_query_bounds_follow_the_row_and_scroll_to_the_caret(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    let row = v.debug_bounds("picker-input").unwrap();
    let panel = v.debug_bounds("picker-panel").unwrap();
    owner.read_with(&v, |view, app| {
        let s = &app.global::<crate::theme_adapter::ThemeAdapter>().scales;
        let bounds = view.input.line_bounds.unwrap();
        assert_eq!(
            bounds.origin.x,
            panel.origin.x + crate::theme_adapter::length(s.metric.picker_input_padding_x)
        );
        assert!(bounds.origin.y > row.origin.y && bounds.bottom() < row.bottom());
    });
    v.simulate_input(&"long query ".repeat(100));
    owner.read_with(&v, |view, _| {
        assert!(view.input.line_bounds.unwrap().origin.x < row.origin.x)
    });
    v.simulate_keystrokes("home");
    owner.read_with(&v, |view, _| {
        assert!(view.input.line_bounds.unwrap().origin.x > row.origin.x)
    });
}

fn quick_setup(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, v) = setup(cx, b"original");
    std::fs::create_dir_all(temp.path().join("src/components")).unwrap();
    std::fs::write(
        temp.path().join("src/components/view.tsx"),
        "export const View = 1;",
    )
    .unwrap();
    std::fs::write(
        temp.path().join("src/user.service.ts"),
        "export const user = 1;",
    )
    .unwrap();
    std::fs::write(temp.path().join("src/store.ts"), "export const store = 1;").unwrap();
    let mut v = v;
    owner.update(&mut v, |view, _| {
        view.project_root = Some(temp.path().into())
    });
    (temp, owner, v)
}
fn quick(v: &mut VisualTestContext) {
    v.simulate_keystrokes("cmd-p");
    v.run_until_parked();
}
#[gpui::test]
fn quick_open_finds_view_tsx_and_opens_a_tab(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("view");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.active().unwrap().name(), "view.tsx");
        assert_eq!(view.documents.tabs.len(), 2);
    });
}
#[gpui::test]
fn typing_into_quick_open_with_a_read_only_document_active_filters(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    owner.update(&mut v, |view, _| {
        view.documents.get_mut(1).unwrap().read_only_reason = Some("Definition target".into())
    });
    quick(&mut v);
    v.simulate_input("view");
    assert_eq!(query(&owner, &v), "view");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().version, 0)
    });
}
#[gpui::test]
fn quick_open_hides_node_modules_and_gitignored_files(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = quick_setup(cx);
    std::fs::create_dir(temp.path().join("node_modules")).unwrap();
    std::fs::write(temp.path().join("node_modules/hidden.ts"), "dependency").unwrap();
    std::fs::write(temp.path().join("ignored.ts"), "ignored").unwrap();
    std::fs::write(temp.path().join(".gitignore"), "ignored.ts\n").unwrap();
    quick(&mut v);
    let listed = names(&owner, &v);
    assert!(listed.contains(&"src/components/view.tsx".into()));
    assert!(
        !listed
            .iter()
            .any(|path| path.contains("node_modules") || path == "ignored.ts")
    );
}
#[gpui::test]
fn quick_open_shows_indexing_state_until_the_index_arrives(cx: &mut TestAppContext) {
    use crate::state::popup::ListState;
    let (_temp, owner, mut v) = quick_setup(cx);
    owner.read_with(&v, |view, _| assert!(view.quick_open_index.is_none()));
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.open_quick_open(window, cx);
            assert_eq!(
                view.popup.as_ref().unwrap().state.state(),
                ListState::Indexing
            );
            assert!(view.quick_open_index.is_none());
        })
    });
    v.simulate_input("view");
    v.run_until_parked();
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    v.simulate_keystrokes("escape");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.open_quick_open(window, cx);
            assert_eq!(
                view.popup.as_ref().unwrap().state.state(),
                ListState::Results
            );
            assert!(view.popup.as_ref().unwrap().state.items.len() >= 4);
        })
    });
    v.run_until_parked();
}
#[gpui::test]
fn quick_open_no_match_shows_the_no_results_state(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("a-file-that-does-not-exist");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.popup.as_ref().unwrap().state.state(),
            crate::state::popup::ListState::NoResults
        )
    });
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
}
#[gpui::test]
fn file_created_after_first_open_is_found_on_the_next_open(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_keystrokes("escape");
    std::fs::write(temp.path().join("freshly-created.ts"), "export {};").unwrap();
    quick(&mut v);
    v.simulate_input("freshly");
    assert_eq!(names(&owner, &v), ["freshly-created.ts"]);
}
#[gpui::test]
fn stale_match_result_is_discarded(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("view");
    let (session, request, index) = owner.read_with(&v, |view, _| {
        let files = view.popup.as_ref().unwrap().files.as_ref().unwrap();
        (
            view.popup_generation,
            files.request,
            files.index.as_ref().unwrap().clone(),
        )
    });
    let old_result = index.matching("view");
    v.simulate_keystrokes("cmd-a");
    v.simulate_input("store");
    assert_eq!(names(&owner, &v), ["src/store.ts"]);
    owner.update(&mut v, |view, cx| {
        view.apply_file_matches(session, request, index, old_result, cx)
    });
    assert_eq!(names(&owner, &v), ["src/store.ts"]);
    v.simulate_keystrokes("escape cmd-p");
    v.simulate_input("user");
    owner.read_with(&v, |view, _| assert_ne!(view.popup_generation, session));
    assert_eq!(names(&owner, &v), ["src/user.service.ts"]);
}
#[gpui::test]
fn quick_open_filters_on_marked_text_before_commit(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("vi");
    assert_eq!(query(&owner, &v), "vi");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "êw", None, window, cx)
        })
    });
    v.run_until_parked();
    assert_eq!(query(&owner, &v), "viêw");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    owner.read_with(&v, |view, _| {
        assert!(view.line_input.as_ref().unwrap().composition().is_some())
    });
}
#[gpui::test]
fn quick_open_usẻ_finds_user_service_ts(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("usẻ");
    assert_eq!(query(&owner, &v), "usẻ");
    assert_eq!(names(&owner, &v), ["src/user.service.ts"]);
}
#[gpui::test]
fn cmd_shift_p_in_quick_open_switches_to_the_palette(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("view");
    palette(&mut v);
    assert_eq!(query(&owner, &v), "");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.as_ref().unwrap().files.is_none())
    });
    v.simulate_input("project");
    assert_eq!(
        names(&owner, &v),
        [
            "Project",
            "Reveal in Project Tree",
            "Update Project",
            "Close Project",
            "Refresh Project Errors"
        ]
    );
    v.simulate_keystrokes("cmd-p");
    v.simulate_input("view");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
}

#[test]
fn go_to_line_parses_three_forms_and_clamps() {
    use crate::state::popup::LineColumn;
    let buffer = tempest_text::Buffer::new("first\nsecond\nlast");
    for (query, current, expected) in [
        ("2", 1, (2, 1)),
        (":7", 2, (2, 7)),
        ("2:3", 1, (2, 3)),
        ("999:999", 1, (3, 5)),
        ("0:0", 1, (1, 1)),
    ] {
        let target = LineColumn::parse(query, current).unwrap();
        assert_eq!(buffer.line_col(target.byte(&buffer)), expected, "{query}");
    }
    for query in ["", "abc", "2:word", "2:3:4", "-1", ":", "1:"] {
        assert!(LineColumn::parse(query, 1).is_none(), "{query}");
    }
}
#[gpui::test]
fn caret_position_reads_42_7_after_entering_42_7(cx: &mut TestAppContext) {
    let source = "abcdefghij\n".repeat(50);
    let (_temp, owner, mut v) = setup(cx, source.as_bytes());
    v.simulate_keystrokes("ctrl-g");
    v.simulate_input("42:7");
    assert_eq!(query(&owner, &v), "42:7");
    let panel = v.debug_bounds("picker-panel").unwrap();
    owner.read_with(&v, |view, app| {
        assert_eq!(
            f32::from(panel.size.width),
            app.global::<crate::theme_adapter::ThemeAdapter>()
                .scales
                .metric
                .go_to_line_width
        );
        assert_eq!(
            view.popup.as_ref().unwrap().state.mode,
            crate::state::popup::Mode::InputOnly
        );
        assert_eq!(view.documents.active().unwrap().version, 0);
    });
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.caret_position().as_deref(), Some("42:7"));
    });
}
#[gpui::test]
fn column_inside_a_decomposed_letter_snaps_to_the_grapheme_boundary(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, "ae\u{301}z".as_bytes());
    v.simulate_keystrokes("ctrl-g");
    v.simulate_input("1:3");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            1
        );
        assert_eq!(view.caret_position().as_deref(), Some("1:2"));
    });
}
#[gpui::test]
fn back_returns_to_the_position_before_the_jump(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"abcdefghij\nsecond line");
    v.simulate_keystrokes("right right ctrl-g");
    v.simulate_input("2:4");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.caret_position().as_deref(), Some("2:4"))
    });
    v.simulate_keystrokes("cmd-[");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.caret_position().as_deref(), Some("1:3"))
    });
}
#[gpui::test]
fn non_numeric_input_moves_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    v.simulate_keystrokes("right right ctrl-g");
    v.simulate_input("not a number");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections.selections[0].head, 2);
        assert_eq!(doc.version, 0);
        assert!(!doc.dirty && view.popup.is_some());
        assert!(!view.action_context().can_go_back);
    });
}

fn recent_setup(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut v) = quick_setup(cx);
    owner.update(&mut v, |view, _| {
        view.project_root = Some(temp.path().canonicalize().unwrap());
    });
    for path in ["src/components/view.tsx", "src/store.ts"] {
        owner.update(&mut v, |view, cx| {
            view.open_document(temp.path().join(path), cx)
        });
        v.run_until_parked();
    }
    owner.update(&mut v, |view, cx| {
        let closed = view
            .documents
            .tabs
            .iter()
            .find(|doc| doc.name() == "view.tsx")
            .unwrap()
            .id;
        view.close_document(closed, cx);
    });
    v.run_until_parked();
    (temp, owner, v)
}
#[gpui::test]
fn enter_reopens_a_closed_recent_file(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = recent_setup(cx);
    v.simulate_keystrokes("ctrl-r");
    assert_eq!(
        names(&owner, &v),
        ["src/store.ts", "src/components/view.tsx", "a.ts"]
    );
    v.simulate_input("view");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.active().unwrap().name(), "view.tsx");
        assert_eq!(view.documents.tabs.len(), 3);
        assert!(ActionId::OpenRecent.spec().is_built());
    });
}
#[gpui::test]
fn typing_into_recent_files_filters(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = recent_setup(cx);
    v.simulate_keystrokes("ctrl-r v i e w");
    assert_eq!(query(&owner, &v), "view");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().version, 0);
    });
}
#[gpui::test]
fn recent_filters_on_marked_text_before_commit(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = recent_setup(cx);
    v.simulate_keystrokes("ctrl-r");
    v.simulate_input("vi");
    assert_eq!(query(&owner, &v), "vi");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ê", None, window, cx)
        })
    });
    v.run_until_parked();
    assert_eq!(query(&owner, &v), "viê");
    assert_eq!(names(&owner, &v), ["src/components/view.tsx"]);
    owner.read_with(&v, |view, _| {
        assert!(view.line_input.as_ref().unwrap().composition().is_some())
    });
}

fn switcher_setup(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let (temp, owner, mut v) = recent_setup(cx);
    owner.update(&mut v, |view, cx| {
        view.open_document(temp.path().join("src/components/view.tsx"), cx);
        view.documents.get_mut(1).unwrap().read_only_reason = Some("Definition target".into());
    });
    v.run_until_parked();
    (temp, owner, v)
}
fn hold_control(v: &mut VisualTestContext) {
    v.simulate_modifiers_change(gpui::Modifiers {
        control: true,
        ..Default::default()
    });
}
fn selected_tab(owner: &Entity<Foundation>, v: &VisualTestContext) -> String {
    owner.read_with(v, |view, _| {
        let popup = view.popup.as_ref().unwrap();
        let row = popup.state.selected.unwrap();
        let id = popup.tabs.as_ref().unwrap().ids[popup.state.filtered[row].index];
        view.documents.get(id).unwrap().name()
    })
}
#[gpui::test]
fn ctrl_tab_then_release_activates_the_previous_tab(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = switcher_setup(cx);
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    assert_eq!(
        names(&owner, &v),
        ["src/components/view.tsx", "src/store.ts", "a.ts"]
    );
    assert_eq!(selected_tab(&owner, &v), "store.ts");
    assert!(v.debug_bounds("picker-input").is_none());
    assert!(v.debug_bounds("picker-tab-lock").is_some());
    let panel = v.debug_bounds("picker-panel").unwrap();
    let first_row = v.debug_bounds("picker-row-0").unwrap();
    owner.read_with(&v, |view, app| {
        assert!(view.line_input.is_none());
        assert_eq!(
            first_row.origin.y,
            panel.origin.y
                + crate::theme_adapter::length(
                    app.global::<crate::theme_adapter::ThemeAdapter>()
                        .scales
                        .metric
                        .menu_inset
                )
        );
        assert_eq!(view.documents.active().unwrap().name(), "view.tsx");
        assert_eq!(
            f32::from(panel.size.width),
            app.global::<crate::theme_adapter::ThemeAdapter>()
                .scales
                .metric
                .switcher_width
        );
    });
    v.simulate_modifiers_change(gpui::Modifiers::none());
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none() && view.editor_focused());
        assert_eq!(view.documents.active().unwrap().name(), "store.ts");
    });
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    assert_eq!(selected_tab(&owner, &v), "view.tsx");
    v.simulate_modifiers_change(gpui::Modifiers::none());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "view.tsx")
    });
}
#[gpui::test]
fn repeated_tab_moves_down_and_shift_tab_moves_up(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = switcher_setup(cx);
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    for (key, name) in [
        ("ctrl-tab", "a.ts"),
        ("ctrl-shift-tab", "store.ts"),
        ("ctrl-shift-tab", "view.tsx"),
        ("ctrl-shift-tab", "a.ts"),
    ] {
        v.simulate_keystrokes(key);
        assert_eq!(selected_tab(&owner, &v), name, "{key}");
    }
    v.simulate_modifiers_change(gpui::Modifiers {
        control: true,
        shift: true,
        ..Default::default()
    });
    hold_control(&mut v);
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
    v.simulate_modifiers_change(gpui::Modifiers::none());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "a.ts")
    });
}
#[gpui::test]
fn escape_keeps_the_current_tab(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = switcher_setup(cx);
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("blocked".into())));
    v.simulate_keystrokes("cmd-w cmd-s cmd-q cmd-v cmd-a x backspace right");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_some() && view.line_input.is_none() && !view.quit_started);
        assert_eq!(view.documents.tabs.len(), 3);
        for doc in &view.documents.tabs {
            assert_eq!(doc.version, 0);
        }
        for spec in ACTIONS {
            let live = matches!(
                spec.id,
                ActionId::GoToFile
                    | ActionId::CommandPalette
                    | ActionId::NextRecentTab
                    | ActionId::PreviousRecentTab
            );
            assert_eq!(
                spec.enabled(&view.action_context(), true),
                live,
                "{:?}",
                spec.id
            );
        }
    });
    v.simulate_keystrokes("escape");
    v.simulate_modifiers_change(gpui::Modifiers::none());
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none() && view.editor_focused());
        assert_eq!(view.documents.active().unwrap().name(), "view.tsx");
    });
}
#[gpui::test]
fn reverse_switcher_opens_on_the_last_tab_and_enter_accepts(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = switcher_setup(cx);
    v.simulate_modifiers_change(gpui::Modifiers {
        control: true,
        shift: true,
        ..Default::default()
    });
    v.simulate_keystrokes("ctrl-shift-tab");
    assert_eq!(selected_tab(&owner, &v), "a.ts");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.active().unwrap().name(), "a.ts");
    });
}

#[gpui::test]
fn switcher_action_titles_and_shortcuts_match_the_palette(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    for (id, title, display, key) in [
        (ActionId::NextRecentTab, "Next Recent Tab", "⌃⇥", "ctrl-tab"),
        (
            ActionId::PreviousRecentTab,
            "Previous Recent Tab",
            "⌃⇧⇥",
            "ctrl-shift-tab",
        ),
    ] {
        assert_eq!(id.spec().title, title);
        let shortcut = id.spec().shortcut.unwrap();
        assert_eq!(shortcut.text(), display);
        assert_eq!(shortcut.keystroke(), key);
    }
    palette(&mut v);
    v.simulate_input("recent tab");
    let listed = names(&owner, &v);
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&"Next Recent Tab".into()));
    assert!(listed.contains(&"Previous Recent Tab".into()));
    assert!(v.debug_bounds("picker-shortcut-⌃⇥").is_some());
    assert!(v.debug_bounds("picker-shortcut-⌃⇧⇥").is_some());
}

#[gpui::test]
fn switcher_arrows_reveal_selection_in_an_overflowing_list(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"original");
    for i in 0..15 {
        let path = temp.path().join(format!("tab-{i}.ts"));
        std::fs::write(&path, "export {};").unwrap();
        owner.update(&mut v, |view, cx| view.open_document(path, cx));
        v.run_until_parked();
    }
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    v.simulate_keystrokes(&vec!["down"; 12].join(" "));
    owner.read_with(&v, |view, _| {
        assert_eq!(view.popup.as_ref().unwrap().state.selected, Some(13))
    });
    let panel = v.debug_bounds("picker-panel").unwrap();
    let row = v.debug_bounds("picker-row-13").unwrap();
    assert!(row.origin.y >= panel.origin.y && row.bottom() <= panel.bottom());
    v.simulate_keystrokes("escape");
    v.simulate_modifiers_change(gpui::Modifiers::none());
}

#[gpui::test]
fn quick_open_without_a_project_root_opens_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    owner.update(&mut v, |view, _| view.project_root = None);
    quick(&mut v);
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none() && view.editor_focused())
    });
}
#[gpui::test]
fn quick_open_on_an_empty_project_shows_no_results_and_enter_does_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    let empty = tempfile::tempdir().unwrap();
    owner.update(&mut v, |view, _| {
        view.project_root = Some(empty.path().into())
    });
    quick(&mut v);
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.popup.as_ref().unwrap().state.state(),
            crate::state::popup::ListState::NoResults
        )
    });
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_some());
        assert_eq!(view.documents.tabs.len(), 1);
    });
}
#[gpui::test]
fn quick_open_finds_and_opens_a_decomposed_filename_with_a_composed_query(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = quick_setup(cx);
    let nfd = "tie\u{302}\u{301}ng.ts";
    std::fs::write(temp.path().join(nfd), "export {};").unwrap();
    quick(&mut v);
    v.simulate_input("tiếng");
    assert_eq!(names(&owner, &v), [nfd]);
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "export {};");
        assert_eq!(view.documents.tabs.len(), 2);
    });
}
#[gpui::test]
fn quick_open_lists_hidden_files_but_not_symlinked_ones(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = quick_setup(cx);
    std::fs::write(temp.path().join(".env.example"), "KEY=").unwrap();
    std::os::unix::fs::symlink(
        temp.path().join("src/store.ts"),
        temp.path().join("store-link.ts"),
    )
    .unwrap();
    quick(&mut v);
    let listed = names(&owner, &v);
    assert!(listed.contains(&".env.example".into()));
    assert!(!listed.contains(&"store-link.ts".into()));
}
#[gpui::test]
fn enter_while_a_file_match_is_pending_opens_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("s");
    assert!(names(&owner, &v).len() >= 2);
    // Type and press Enter in one turn, before the background match for "st" lands.
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "t", window, cx);
            view.sync_popup(cx);
        });
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), app);
        owner.read_with(app, |view, _| {
            assert!(view.popup.is_some(), "Enter accepted a stale row");
            assert_eq!(view.documents.tabs.len(), 1);
        });
    });
    v.run_until_parked();
    assert_eq!(names(&owner, &v)[0], "src/store.ts");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "store.ts")
    });
}
#[gpui::test]
fn palette_enter_on_a_disabled_command_does_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("redo");
    owner.read_with(&v, |view, _| {
        let p = &view.popup.as_ref().unwrap().state;
        let mut results = p.filtered.iter().map(|row| &p.items[row.index]);
        assert!(
            results
                .clone()
                .any(|item| item.text == "Redo" && !item.enabled)
        );
        assert!(results.all(|item| !item.enabled));
        assert_eq!(p.selected, None);
    });
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_some() && view.popup_action.is_none());
        assert_eq!(view.documents.active().unwrap().version, 0);
    });
}
#[gpui::test]
fn escape_during_composition_closes_without_leaking_marked_text(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("pro");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "jếct", None, window, cx)
        })
    });
    v.simulate_keystrokes("escape");
    v.update(|window, app| owner.update(app, |view, cx| view.unmark_text(window, cx)));
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none() && view.line_input.is_none() && view.editor_focused());
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "original");
        assert_eq!(doc.version, 0);
        assert!(view.input.composition.is_none());
    });
    v.simulate_input("x");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            "xoriginal"
        )
    });
}
#[gpui::test]
fn go_to_line_with_no_tab_open_does_not_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    owner.update(&mut v, |view, cx| {
        let id = view.documents.active().unwrap().id;
        view.close_document(id, cx);
    });
    v.run_until_parked();
    v.simulate_keystrokes("ctrl-g");
    owner.read_with(&v, |view, _| {
        assert!(view.documents.tabs.is_empty());
        assert!(view.popup.is_none());
    });
}
#[gpui::test]
fn go_to_line_column_counts_an_astral_character_as_one(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, "😀ab\n😀😀z".as_bytes());
    v.simulate_keystrokes("ctrl-g");
    v.simulate_input("2:3");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            "😀ab\n😀😀".len()
        );
        assert_eq!(view.caret_position().as_deref(), Some("2:3"));
    });
    v.simulate_keystrokes("ctrl-g");
    v.simulate_input("1:99");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert_eq!(view.caret_position().as_deref(), Some("1:4"))
    });
}
#[gpui::test]
fn go_to_line_past_the_end_lands_on_the_last_line(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"one\ntwo\n");
    v.simulate_keystrokes("ctrl-g");
    v.simulate_input("50");
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.caret_position().as_deref(), Some("3:1"));
    });
}
#[test]
fn go_to_line_overflowing_number_clamps_like_any_out_of_range_line() {
    use crate::state::popup::LineColumn;
    let buffer = tempest_text::Buffer::new("first\nlast");
    let target = LineColumn::parse("99999999999999999999999", 1)
        .expect("an all-digit line number is a line number");
    assert_eq!(buffer.line_col(target.byte(&buffer)), (2, 1));
}
#[gpui::test]
fn recent_file_deleted_on_disk_opens_no_tab_and_does_not_panic(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = recent_setup(cx);
    std::fs::remove_file(temp.path().join("src/components/view.tsx")).unwrap();
    v.simulate_keystrokes("ctrl-r");
    v.simulate_input("view");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert!(
            view.documents
                .tabs
                .iter()
                .all(|doc| doc.name() != "view.tsx" || doc.buffer.is_none())
        );
    });
}
#[gpui::test]
fn recent_files_with_an_empty_history_shows_only_open_files(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    v.simulate_keystrokes("ctrl-r");
    assert_eq!(names(&owner, &v).len(), 1);
    v.simulate_input("#");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.popup.as_ref().unwrap().state.state(),
            crate::state::popup::ListState::NoResults
        )
    });
    v.simulate_keystrokes("enter");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
}
#[gpui::test]
fn tab_switcher_with_no_tab_open_does_not_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"original");
    owner.update(&mut v, |view, cx| {
        let id = view.documents.active().unwrap().id;
        view.close_document(id, cx);
    });
    v.run_until_parked();
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    owner.read_with(&v, |view, _| assert!(view.popup.is_none()));
    v.simulate_modifiers_change(gpui::Modifiers::none());
}
#[gpui::test]
fn closing_the_selected_tab_while_the_switcher_is_open_keeps_a_live_tab_active(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = switcher_setup(cx);
    hold_control(&mut v);
    v.simulate_keystrokes("ctrl-tab");
    assert_eq!(selected_tab(&owner, &v), "store.ts");
    owner.update(&mut v, |view, cx| {
        let id = view
            .documents
            .tabs
            .iter()
            .find(|doc| doc.name() == "store.ts")
            .unwrap()
            .id;
        view.close_document(id, cx);
    });
    v.simulate_modifiers_change(gpui::Modifiers::none());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(view.documents.tabs.len(), 2);
        let active = view.documents.active().expect("a live tab stays active");
        assert_ne!(active.name(), "store.ts");
    });
}

#[gpui::test]
fn quick_open_shows_one_muted_unreadable_note_and_keeps_readable_files(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let (temp, owner, mut v) = quick_setup(cx);
    let locked = temp.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    quick(&mut v);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(names(&owner, &v).contains(&"src/store.ts".into()));
    assert!(v.debug_bounds("picker-unreadable-note").is_some());
}

#[gpui::test]
fn refreshed_index_for_unchanged_query_keeps_the_selected_file(cx: &mut TestAppContext) {
    use crate::state::popup::Files;
    use std::sync::Arc;
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("s");
    v.simulate_keystrokes("down");
    let selected = owner.read_with(&v, |view, _| {
        let p = &view.popup.as_ref().unwrap().state;
        p.items[p.filtered[p.selected.unwrap()].index].text.clone()
    });
    owner.update(&mut v, |view, cx| {
        let files = view.popup.as_ref().unwrap().files.as_ref().unwrap();
        let old = files.index.as_ref().unwrap();
        let mut paths = old.paths.clone();
        paths.reverse();
        let refreshed = Arc::new(Files::new(old.root.clone(), paths, 10));
        let result = refreshed.matching("s");
        view.apply_file_matches(view.popup_generation, files.request, refreshed, result, cx);
    });
    owner.read_with(&v, |view, _| {
        let p = &view.popup.as_ref().unwrap().state;
        assert_eq!(
            p.items[p.filtered[p.selected.unwrap()].index].text,
            selected
        );
    });
}

#[gpui::test]
fn uncached_reopens_share_the_pending_walk(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = quick_setup(cx);
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            for _ in 0..8 {
                view.open_quick_open(window, cx);
                view.close_popup(window, cx);
            }
            view.open_quick_open(window, cx);
            assert_eq!(view.file_index_generation, 1);
        })
    });
    v.run_until_parked();
    assert!(names(&owner, &v).contains(&"src/store.ts".into()));
}

#[gpui::test]
fn cached_reopen_uses_one_walk_and_unchanged_results(cx: &mut TestAppContext) {
    use std::sync::Arc;
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_keystrokes("escape");
    let (cached, walks) = owner.read_with(&v, |view, _| {
        (
            view.quick_open_index.clone().unwrap(),
            view.file_index_generation,
        )
    });
    let filtered = v.update(|window, app| {
        owner.update(app, |view, cx| {
            // Do not yield to the executor: every reopen occurs while the first
            // refresh is still pending, through the real open/close entry points.
            for _ in 0..8 {
                view.open_quick_open(window, cx);
                let popup = view.popup.as_ref().unwrap();
                assert!(Arc::ptr_eq(&popup.state.filtered, &cached.initial.filtered));
                assert_eq!(popup.state.state(), crate::state::popup::ListState::Results);
                view.close_popup(window, cx);
            }
            view.open_quick_open(window, cx);
            assert_eq!(view.file_index_generation, walks + 1, "one in-flight walk");
            let popup = view.popup.as_mut().unwrap();
            popup.state.select(2);
            popup.state.filtered.clone()
        })
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let popup = view.popup.as_ref().unwrap();
        assert!(Arc::ptr_eq(
            view.quick_open_index.as_ref().unwrap(),
            &cached
        ));
        assert!(Arc::ptr_eq(&popup.state.filtered, &filtered));
        assert_eq!(popup.state.selected, Some(2));
        assert_eq!(
            popup.files.as_ref().unwrap().request,
            0,
            "no redundant match"
        );
    });
}

#[gpui::test]
fn refresh_started_before_close_updates_the_reopened_session(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_keystrokes("escape");
    std::fs::write(temp.path().join("a-new-file.ts"), "export {};").unwrap();
    let selected = v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.open_quick_open(window, cx);
            view.close_popup(window, cx);
            view.open_quick_open(window, cx);
            let popup = view.popup.as_mut().unwrap();
            popup.state.select(2);
            popup.state.items[popup.state.filtered[2].index]
                .text
                .clone()
        })
    });
    v.run_until_parked();
    assert!(names(&owner, &v).contains(&"a-new-file.ts".into()));
    owner.read_with(&v, |view, _| {
        let popup = &view.popup.as_ref().unwrap().state;
        assert_eq!(
            popup.items[popup.filtered[popup.selected.unwrap()].index].text,
            selected
        );
    });
}

fn query_point(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    utf16: usize,
) -> gpui::Point<gpui::Pixels> {
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.bounds_for_range(utf16..utf16, view.input.line_bounds.unwrap(), window, cx)
                .unwrap()
                .origin
        })
    })
}
#[gpui::test]
fn query_mouse_click_and_drag_select_unicode_after_horizontal_scroll(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("😀tie\u{302}\u{301}ng abc");
    let start = query_point(&owner, &mut v, 2);
    let end = query_point(&owner, &mut v, 7);
    v.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections.selections[0].head,
            "😀".len()
        )
    });
    v.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    v.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections.selections[0].range(),
            "😀".len().."😀tie\u{302}\u{301}".len()
        );
    });
    v.simulate_keystrokes("cmd-a");
    let text = format!("{}😀tiếng", "wide ".repeat(100));
    v.simulate_input(&text);
    let at = query_point(&owner, &mut v, text.encode_utf16().count() - 3);
    v.simulate_click(at, Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections.selections[0].head,
            text.len() - "ếng".len()
        );
        assert_eq!(view.documents.active().unwrap().version, 0);
    });
}

#[gpui::test]
fn query_drag_ends_when_mouse_up_is_outside_the_window(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point};
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("abcdef");
    let at = query_point(&owner, &mut v, 1);
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert!(view.popup.as_ref().unwrap().query_dragging)
    });
    let outside = point(-at.x, -at.y);
    v.simulate_mouse_move(outside, MouseButton::Left, Modifiers::default());
    v.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert!(!view.popup.as_ref().unwrap().query_dragging)
    });
}

#[gpui::test]
fn query_drag_recovers_from_a_lost_mouse_up_on_unpressed_move(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseMoveEvent};
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("abcdef");
    let at = query_point(&owner, &mut v, 1);
    v.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    // No mouse-up is delivered to this window after releasing outside it.
    v.simulate_event(MouseMoveEvent {
        position: at,
        ..Default::default()
    });
    owner.read_with(&v, |view, _| {
        assert!(!view.popup.as_ref().unwrap().query_dragging)
    });
}

#[gpui::test]
fn query_drag_recovers_from_a_lost_mouse_up_on_another_mouse_down(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point};
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("abcdef");
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        let at = query_point(&owner, &mut v, 1);
        v.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        let panel = v.debug_bounds("picker-panel").unwrap();
        let below_query = point(panel.center().x, panel.bottom() - panel.size.height / 8.);
        v.simulate_mouse_down(below_query, button, Modifiers::default());
        owner.read_with(&v, |view, _| {
            assert!(!view.popup.as_ref().unwrap().query_dragging)
        });
        let selection = owner.read_with(&v, |view, _| {
            view.line_input.as_ref().unwrap().selections.selections[0]
        });
        let end = query_point(&owner, &mut v, 5);
        v.simulate_mouse_move(end, button, Modifiers::default());
        owner.read_with(&v, |view, _| {
            assert_eq!(
                view.line_input.as_ref().unwrap().selections.selections[0],
                selection
            )
        });
        v.simulate_mouse_up(end, button, Modifiers::default());
    }
}

#[gpui::test]
fn query_double_click_selects_a_unicode_word_and_shift_click_extends(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent};
    let (_temp, owner, mut v) = setup(cx, b"original");
    palette(&mut v);
    v.simulate_input("😀 tiếng Việt");
    let at = query_point(&owner, &mut v, 5);
    v.simulate_event(MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    v.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections.selections[0].range(),
            "😀 ".len().."😀 tiếng".len()
        )
    });
    let at = query_point(&owner, &mut v, "😀 tiếng Việt".encode_utf16().count());
    v.simulate_click(
        at,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.line_input.as_ref().unwrap().selections.selections[0].range(),
            "😀 ".len().."😀 tiếng Việt".len()
        )
    });
}

#[gpui::test]
fn superseded_file_work_is_cancelled_and_cannot_apply(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let (_temp, owner, mut v) = quick_setup(cx);
    quick(&mut v);
    v.simulate_input("s");
    let (session, request, index, cancelled) = owner.read_with(&v, |view, _| {
        let files = view.popup.as_ref().unwrap().files.as_ref().unwrap();
        (
            view.popup_generation,
            files.request,
            files.index.as_ref().unwrap().clone(),
            files.work_cancelled.clone(),
        )
    });
    v.simulate_input("t");
    assert!(
        cancelled.load(Ordering::Relaxed),
        "superseded file match is still running"
    );
    let expected = names(&owner, &v);
    let old = index.matching("s");
    owner.update(&mut v, |view, cx| {
        view.apply_file_matches(session, request, index, old, cx)
    });
    assert_eq!(names(&owner, &v), expected);
    assert_eq!(
        owner.read_with(&v, |view, _| view
            .popup
            .as_ref()
            .unwrap()
            .state
            .query()
            .to_owned()),
        "st"
    );
    let cancelled = owner.read_with(&v, |view, _| {
        view.popup
            .as_ref()
            .unwrap()
            .files
            .as_ref()
            .unwrap()
            .work_cancelled
            .clone()
    });
    v.simulate_keystrokes("escape");
    assert!(
        cancelled.load(Ordering::Relaxed),
        "closed picker left file work running"
    );
}

#[gpui::test]
fn the_recent_switcher_adds_the_tab_to_the_focused_group_without_touching_the_other(
    cx: &mut TestAppContext,
) {
    use crate::state::editor_groups::Axis;
    use tempest_text::SelectionSet;

    let (_temp, owner, mut visual) = switcher_setup(cx);
    let (a, b, target, original_tabs, original_viewport) = owner.update(&mut visual, |view, _| {
        let documents = &mut view.documents;
        let current = documents.active.unwrap();
        let target = documents
            .tabs
            .iter()
            .find(|doc| doc.name() == "store.ts")
            .unwrap()
            .id;
        let a = documents.groups.focused();
        let b = documents.groups.split(a, Axis::Horizontal);
        assert!(documents.groups.focus(b));
        documents.switch(current);
        documents.groups.remove_tab(a, current);
        documents.get_mut(current).unwrap().drop_view(a, &[b]);
        let original = documents.groups.group(a).unwrap();
        assert_eq!(original.active, Some(target));
        let tabs = original.tabs.clone();
        let doc = documents.get_mut(target).unwrap();
        doc.selections = SelectionSet::caret(2);
        (a, b, target, tabs, doc.viewport.clone())
    });

    hold_control(&mut visual);
    visual.simulate_keystrokes("ctrl-tab");
    assert_eq!(selected_tab(&owner, &visual), "store.ts");
    visual.simulate_modifiers_change(gpui::Modifiers::none());

    owner.read_with(&visual, |view, _| {
        let documents = &view.documents;
        assert_eq!(documents.groups.focused(), b);
        assert_eq!(documents.groups.group(a).unwrap().tabs, original_tabs);
        assert_eq!(documents.groups.group(a).unwrap().active, Some(target));
        assert_eq!(documents.groups.group(b).unwrap().active, Some(target));
        assert_eq!(documents.groups.showing(target), [a, b]);
        assert_eq!(documents.active, Some(target));
        let doc = documents.get(target).unwrap();
        assert_eq!(doc.views.live, b);
        let original = doc.view_of(a);
        assert_eq!(*original.selections, SelectionSet::caret(2));
        assert!(std::rc::Rc::ptr_eq(original.viewport, &original_viewport));
        assert!(!std::rc::Rc::ptr_eq(original.viewport, &doc.viewport));
    });
}
