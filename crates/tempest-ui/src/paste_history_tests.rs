use gpui::{
    Bounds, ClipboardItem, Entity, EntityInputHandler, Modifiers, MouseButton, Pixels,
    TestAppContext, VisualTestContext, point, size,
};
use tempest_text::{Selection, SelectionSet};

use crate::{
    clipboard_history::{FixedProbe, install, read, write},
    clipboard_history_tests::FakeProbe,
    foundation::Foundation,
    input::tests::{setup, state},
    paste_history::Session,
    state::{actions::ActionId, focus::FocusRegion, scenes::Step, settings::Settings},
    theme_adapter::{ThemeAdapter, color, length},
};

struct Work {
    temp: tempfile::TempDir,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Work {
    fn new(cx: &mut TestAppContext, source: &str, entries: &[&str]) -> Self {
        let (temp, owner, mut visual) = setup(cx, source.as_bytes());
        visual.update(|_, cx| {
            install(Box::new(FixedProbe), temp.path().to_owned(), None, cx);
            for entry in entries {
                write(ClipboardItem::new_string((*entry).into()), cx);
            }
        });
        Self {
            temp,
            owner,
            visual,
        }
    }

    fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
    }

    fn open(&mut self) {
        self.press("shift-cmd-v");
        assert!(
            self.visual.debug_bounds("paste-history").is_some(),
            "missing paste-history"
        );
    }

    fn session<T>(&self, inspect: impl FnOnce(&Session) -> T) -> T {
        self.owner.read_with(&self.visual, |view, _| {
            inspect(view.paste_history().unwrap())
        })
    }

    fn mark(&mut self, text: &str) {
        self.visual.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx);
            });
        });
        self.visual.run_until_parked();
    }

    fn assert_text(&self, expected: &str) {
        assert!(
            state(&self.owner, &self.visual).0 == expected,
            "editor contents differed"
        );
    }

    fn assert_entries(&mut self, expected: &[&str]) {
        self.visual.update(|_, cx| {
            let matches = read(cx, |model| {
                model
                    .entries()
                    .map(|entry| entry.text.as_ref())
                    .eq(expected.iter().copied())
            });
            assert_eq!(matches, Some(true), "clipboard history differed");
        });
    }

    fn assert_closed(&self) {
        self.owner.read_with(&self.visual, |view, _| {
            assert!(view.popup.is_none());
            assert!(view.paste_history().is_none());
        });
    }

    fn click(&mut self, selector: &'static str, modifiers: Modifiers) {
        let position = self.visual.debug_bounds(selector).unwrap().center();
        self.visual
            .simulate_mouse_down(position, MouseButton::Left, modifiers);
        self.visual
            .simulate_mouse_up(position, MouseButton::Left, modifiers);
        self.visual.run_until_parked();
    }
}

#[gpui::test]
fn shift_cmd_v_lists_entries_newest_first_with_a_multi_line_preview(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["older", "newer\nline two"]);
    work.open();
    for selector in [
        "paste-history-row-0",
        "paste-history-row-1",
        "paste-history-line-count-0",
        "paste-history-preview-line-1",
    ] {
        assert!(
            work.visual.debug_bounds(selector).is_some(),
            "missing {selector}"
        );
    }
    assert!(
        work.visual
            .debug_bounds("paste-history-line-count-1")
            .is_none()
    );
    work.owner.read_with(&work.visual, |view, cx| {
        let session = view.paste_history().unwrap();
        let in_order = read(cx, |model| {
            model
                .entries()
                .map(|entry| entry.id)
                .eq(session.shown.iter().copied())
        });
        assert_eq!(in_order, Some(true));
        assert!(
            session.preview.serialize() == "newer\nline two",
            "wrong text in preview"
        );
    });
}

#[gpui::test]
fn opening_the_popup_first_records_an_outside_copy(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &[]);
    work.visual.update(|_, cx| {
        let probe = FakeProbe::default();
        install(
            Box::new(probe.clone()),
            work.temp.path().to_owned(),
            None,
            cx,
        );
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        probe.count.set(1);
    });
    work.assert_entries(&[]);
    work.open();
    work.assert_entries(&["outside copy"]);
    work.session(|session| assert_eq!(session.shown.len(), 1));
}

#[gpui::test]
fn the_filter_uses_committed_text_and_ignores_the_marked_text(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["Bàn phím", "khác", "Bản đồ"]);
    work.open();
    work.visual.simulate_input("ban");
    let shown = work.session(|session| session.shown.clone());
    assert_eq!(shown.len(), 2);
    work.mark("ộ");
    work.session(|session| assert_eq!(session.shown, shown));
    work.visual.update(|window, app| {
        work.owner.update(app, |view, cx| {
            let input = view.line_input.as_ref().unwrap();
            assert!(input.buffer.serialize() == "ban" && input.text() == "banộ");
            let mark = view
                .bounds_for_range(3..4, view.input.line_bounds.unwrap(), window, cx)
                .unwrap();
            let a = cx.global::<ThemeAdapter>();
            let hairline = length(a.scales.border.hairline);
            let underline = Bounds::new(
                point(mark.origin.x, mark.bottom() - hairline),
                size(mark.size.width, hairline),
            );
            let snapped = Bounds::from_corners(
                window.pixel_snap_point(underline.origin),
                window.pixel_snap_point(underline.bottom_right()),
            )
            .scale(window.scale_factor());
            assert!(
                window.painted_quads().iter().any(|quad| {
                    quad.background == color(a.theme.color.text_primary).into()
                        && quad.bounds == snapped
                }),
                "the marked query had no painted underline"
            );
        });
    });
}

#[gpui::test]
fn enter_while_composing_commits_only_the_query(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["bộ nhớ", "else"]);
    work.open();
    work.mark("ộ");
    work.press("enter");
    work.assert_text("");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.paste_history().unwrap().shown.len(), 1);
        let input = view.line_input.as_ref().unwrap();
        assert!(input.buffer.serialize() == "ộ");
        assert!(input.composition().is_none());
    });
    work.press("enter");
    work.assert_text("bộ nhớ");
}

#[gpui::test]
fn escape_while_composing_clears_only_the_mark(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["bộ nhớ", "other"]);
    work.open();
    work.visual.simulate_input("bo");
    work.mark("ộ");
    work.press("escape");
    work.assert_text("");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.paste_history().unwrap().shown.len(), 1);
        let input = view.line_input.as_ref().unwrap();
        assert!(input.text() == "bo");
        assert!(input.composition().is_none());
    });
}

#[gpui::test]
fn tab_while_composing_keeps_the_mark_and_the_popup(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["bộ nhớ", "other"]);
    work.open();
    work.press("down");
    work.mark("ộ");
    work.press("tab");
    work.assert_text("");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.paste_history().unwrap().picks.cursor(), Some(1));
        assert!(view.focus.owns(FocusRegion::Query));
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_some_and(|mark| mark.text == "ộ"));
        assert!(input.buffer.is_empty());
    });
}

#[gpui::test]
fn enter_pastes_the_selected_entry_into_every_caret_and_moves_it_to_the_top(
    cx: &mut TestAppContext,
) {
    let mut work = Work::new(cx, "x\ny", &["picked", "newest"]);
    work.owner.update(&mut work.visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().selections = SelectionSet {
            selections: vec![Selection::caret(0), Selection::caret(2)],
        };
        cx.notify();
    });
    work.open();
    work.press("down enter");
    work.assert_closed();
    work.assert_text("pickedx\npickedy");
    work.assert_entries(&["picked", "newest"]);
}

#[gpui::test]
fn enter_on_several_rows_pastes_them_joined_in_list_order(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["third", "second", "first\n"]);
    work.open();
    work.press("shift-down");
    work.session(|session| assert!(session.preview.serialize() == "first\nsecond"));
    work.press("enter");
    work.assert_closed();
    work.assert_text("first\nsecond");
    work.assert_entries(&["first\nsecond", "first\n", "second", "third"]);
    work.visual.update(|_, cx| {
        let item = cx.read_from_clipboard().unwrap();
        assert!(
            item.text().is_some_and(|text| text == "first\nsecond"),
            "joined entry was absent from the clipboard"
        );
        assert!(item.metadata().is_none());
    });
}

fn assert_paste_history_focus_ring(
    visual: &mut VisualTestContext,
    rows: &[Bounds<Pixels>],
    cursor: Option<usize>,
) {
    let popup = visual.debug_bounds("paste-history").unwrap();
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let theme = cx.global::<ThemeAdapter>();
        let scale = window.scale_factor();
        let popup = popup.scale(scale);
        let rings: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                quad.border_color == color(theme.theme.color.focus_ring)
                    && quad.bounds.is_contained_within(&popup)
            })
            .map(|quad| quad.bounds)
            .collect();
        let Some(cursor) = cursor else {
            assert!(rings.is_empty(), "a single picked cursor needs no ring");
            return;
        };
        // GPUI can emit several clipped quads for one border.
        let ring = rings
            .iter()
            .copied()
            .reduce(|bounds, quad| bounds.union(&quad))
            .expect("the cursor row should have a focus ring");
        assert_eq!(ring, rows[cursor].scale(scale));
        for (index, row) in rows.iter().enumerate() {
            if index != cursor {
                assert!(
                    rings.iter().all(|ring| !ring.intersects(&row.scale(scale))),
                    "focus ring intersects row {index}"
                );
            }
        }
    });
}

#[gpui::test]
fn every_picked_row_keeps_the_selection_fill_under_the_pointer(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["third", "second", "first"]);
    work.open();
    assert_paste_history_focus_ring(&mut work.visual, &[], None);
    work.press("shift-down");
    work.press("shift-down");
    let row_bounds = |visual: &mut VisualTestContext| {
        [
            "paste-history-row-0",
            "paste-history-row-1",
            "paste-history-row-2",
        ]
        .map(|selector| visual.debug_bounds(selector).unwrap())
    };
    let rows = row_bounds(&mut work.visual);
    work.visual
        .simulate_mouse_move(rows[2].center(), None, Modifiers::default());
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let theme = cx.global::<ThemeAdapter>();
        let selected = color(theme.theme.color.fill_selected).into();
        let hover = color(theme.theme.color.fill_hover).into();
        let scale = window.scale_factor();
        let quads = window.painted_quads();
        for (index, row) in rows.iter().enumerate() {
            assert!(
                quads
                    .iter()
                    .any(|quad| { quad.background == selected && quad.bounds == row.scale(scale) }),
                "picked row {index} must carry the selection fill"
            );
        }
        assert!(
            !quads
                .iter()
                .any(|quad| { quad.background == hover && quad.bounds == rows[2].scale(scale) }),
            "hover must leave the picked row's fill unchanged"
        );
    });
    assert_paste_history_focus_ring(&mut work.visual, &rows, Some(2));

    let command = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    work.click("paste-history-row-2", command);
    work.click("paste-history-row-1", command);
    work.session(|session| {
        assert!(session.picks.picked(&session.shown).eq([session.shown[0]]));
        assert_eq!(session.picks.cursor(), Some(1));
    });
    let rows = row_bounds(&mut work.visual);
    assert_paste_history_focus_ring(&mut work.visual, &rows, Some(1));
}

#[gpui::test]
fn an_unpicked_row_keeps_the_hover_tint_in_both_themes(cx: &mut TestAppContext) {
    use crate::state::theme::Appearance;

    let mut work = Work::new(cx, "", &["third", "second", "first"]);
    work.open();
    work.press("shift-down");
    let rows = [
        "paste-history-row-0",
        "paste-history-row-1",
        "paste-history-row-2",
    ]
    .map(|selector| work.visual.debug_bounds(selector).unwrap());
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        work.visual
            .simulate_mouse_move(rows[2].center(), None, Modifiers::default());
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            let theme = cx.global::<ThemeAdapter>();
            let selected = color(theme.theme.color.fill_selected).into();
            let hover = color(theme.theme.color.fill_hover).into();
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            let paints = |row: Bounds<Pixels>, fill| {
                quads
                    .iter()
                    .any(|quad| quad.background == fill && quad.bounds == row.scale(scale))
            };
            for (index, row) in rows[..2].iter().enumerate() {
                assert!(
                    paints(*row, selected),
                    "picked row {index} must carry the selection fill in {appearance:?}"
                );
            }
            assert!(
                paints(rows[2], hover),
                "the hovered unpicked row must carry the hover tint in {appearance:?}"
            );
            assert!(
                !paints(rows[2], selected),
                "the hovered unpicked row must not look picked in {appearance:?}"
            );
        });
    }
}

#[gpui::test]
fn shift_and_command_click_change_the_preview_in_list_order(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["third", "second", "first"]);
    work.open();
    work.click(
        "paste-history-row-2",
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    work.session(|session| assert!(session.preview.serialize() == "first\nsecond\nthird"));
    work.click(
        "paste-history-row-1",
        Modifiers {
            platform: true,
            ..Modifiers::default()
        },
    );
    work.session(|session| assert!(session.preview.serialize() == "first\nthird"));
    work.click("paste-history-row-1", Modifiers::default());
    work.session(|session| assert!(session.preview.serialize() == "second"));
}

#[gpui::test]
fn a_pasted_block_is_reindented_like_cmd_v(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "    end", &["one\n  two\n    three\n"]);
    work.owner.update(&mut work.visual, |view, cx| {
        view.select_at(4, false, false, cx)
    });
    work.open();
    work.press("enter");
    work.assert_text("    one\n    two\n      three\n    end");
    work.press("cmd-z");
    work.assert_text("    end");
}

#[gpui::test]
fn a_whole_line_history_pick_keeps_its_linewise_metadata(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "  one\n    two\n", &[]);
    work.press("cmd-c");
    work.owner.update(&mut work.visual, |view, cx| {
        view.select_at(11, false, false, cx)
    });
    work.open();
    work.press("enter");
    work.assert_text("  one\n    one\n    two\n");
}

#[gpui::test]
fn delete_removes_the_picked_entries_and_selects_the_neighbour(cx: &mut TestAppContext) {
    let mut work = Work::new(
        cx,
        "",
        &[
            "common last",
            "common third",
            "common second",
            "common first",
        ],
    );
    work.open();
    work.visual.simulate_input("common");
    work.press("down shift-down");
    work.mark("ộ");
    work.press("delete");
    work.assert_entries(&[
        "common first",
        "common second",
        "common third",
        "common last",
    ]);
    work.owner.read_with(&work.visual, |view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_some_and(|mark| mark.text == "ộ"));
    });
    work.press("escape delete");
    work.assert_entries(&["common first", "common last"]);
    work.session(|session| {
        assert_eq!(session.picks.cursor(), Some(1));
        assert!(session.preview.serialize() == "common last");
    });
    work.owner.read_with(&work.visual, |view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert!(input.buffer.serialize() == "common");
        assert!(input.composition().is_none());
    });
}

#[gpui::test]
fn backspace_deletes_only_when_the_filter_is_empty(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["bravo", "xray"]);
    work.open();
    work.mark("ộ");
    work.press("backspace");
    work.assert_entries(&["xray", "bravo"]);
    work.visual.simulate_input("x");
    work.press("backspace");
    work.assert_entries(&["xray", "bravo"]);
    work.press("backspace");
    work.assert_entries(&["bravo"]);
}

#[gpui::test]
fn escape_closes_and_leaves_the_document_untouched(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "editor", &["clip"]);
    work.open();
    work.press("escape");
    work.assert_closed();
    work.assert_text("editor");
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.focus.owns(FocusRegion::Editor))
    });
}

#[gpui::test]
fn enter_after_switching_documents_leaves_the_clipboard_and_editor_untouched(
    cx: &mut TestAppContext,
) {
    let mut work = Work::new(cx, "original", &["older", "most recent"]);
    work.open();
    work.press("down");
    let other = work.temp.path().join("other.txt");
    std::fs::write(&other, "other document").unwrap();
    work.owner
        .update(&mut work.visual, |view, cx| view.open_document(other, cx));
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.picks.cursor(), Some(1)));
    work.press("enter");
    work.assert_closed();
    work.assert_text("other document");
    work.assert_entries(&["most recent", "older"]);
}
#[gpui::test]
fn the_empty_history_and_the_no_match_messages_are_shown(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &[]);
    work.open();
    assert!(
        work.visual
            .debug_bounds("Clipboard history is empty")
            .is_some()
    );
    work.press("escape");
    work.visual
        .update(|_, cx| write(ClipboardItem::new_string("entry".into()), cx));
    work.open();
    work.visual.simulate_input("unmatched");
    assert!(work.visual.debug_bounds("No matching entries").is_some());
    work.press("enter");
    work.assert_text("");
}

#[gpui::test]
fn the_editor_context_menu_row_opens_the_popup(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "editor", &["clip"]);
    work.visual.update(|window, app| {
        work.owner
            .update(app, |view, cx| view.arrange_editor_menu(window, cx));
    });
    work.visual.run_until_parked();
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.focus.owns(FocusRegion::Editor));
        assert!(!view.editor_focused());
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows[4].action, Some(ActionId::Paste));
        assert_eq!(rows[5].action, Some(ActionId::PasteFromHistory));
        assert!(rows[5].enabled);
    });
    work.click("menu-row-0-5", Modifiers::default());
    assert!(work.visual.debug_bounds("paste-history").is_some());
    work.session(|session| assert_eq!(session.shown.len(), 1));
}

#[gpui::test]
fn a_read_only_document_keeps_the_action_disabled(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "editor", &["clip"]);
    work.owner.update(&mut work.visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().read_only_reason = Some("Read-only fixture".into());
        cx.notify();
    });
    work.visual.run_until_parked();
    work.owner.read_with(&work.visual, |view, _| {
        assert!(
            !ActionId::PasteFromHistory
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    work.press("shift-cmd-v");
    work.assert_closed();
    work.assert_text("editor");
}

#[gpui::test]
fn shift_cmd_v_in_the_terminal_or_tree_does_not_open_the_popup(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "editor", &["clip"]);
    work.visual.update(|window, app| {
        work.owner.update(app, |view, cx| {
            assert!(view.arrange_run_scene(Step::DockTerminal, window, cx))
        });
    });
    work.visual.run_until_parked();
    for region in [FocusRegion::Dock, FocusRegion::Tree, FocusRegion::Find] {
        match region {
            FocusRegion::Tree => work.visual.update(|window, app| {
                work.owner
                    .update(app, |view, cx| view.focus_region(region, window, cx));
            }),
            FocusRegion::Find => work.press("cmd-f"),
            _ => {}
        }
        work.visual.run_until_parked();
        work.owner.read_with(&work.visual, |view, _| {
            assert!(view.focus.owns(region));
            assert_eq!(view.terminal_focused(), region == FocusRegion::Dock);
            assert!(
                !ActionId::PasteFromHistory
                    .spec()
                    .enabled(&view.action_context(), true)
            );
        });
        work.press("shift-cmd-v");
        work.assert_closed();
    }
    work.assert_text("editor");
}

#[gpui::test]
fn enter_during_filtering_waits_for_the_latest_committed_query(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["matching", "wrong"]);
    work.open();
    // Dispatch all keys before the first background filter can warm the keys.
    work.visual.update(|window, cx| {
        for key in ["w", "backspace", "m", "enter"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
        assert!(work.owner.read(cx).paste_history().is_some());
    });
    work.visual.run_until_parked();
    work.assert_closed();
    work.assert_text("matching");
}

#[gpui::test]
fn warm_keys_show_the_new_query_results_in_the_first_draw(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["matching", "wrong"]);
    work.open();
    work.press("w");
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.shown.len(), 1));
    work.press("backspace");
    work.session(|session| assert_eq!(session.shown.len(), 2));

    work.visual.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("m").unwrap(), cx);
        window.refresh();
        window.draw(cx).clear(cx);
        let session = work.owner.read(cx).paste_history().unwrap();
        assert_eq!(session.shown.len(), 1);
        assert_eq!(session.preview.serialize(), "matching");
    });
}

#[gpui::test]
fn a_long_committed_query_uses_the_worker_even_with_warm_keys(cx: &mut TestAppContext) {
    use crate::state::clipboard_history::FILTER_PREFIX_BYTES;

    let mut work = Work::new(cx, "", &["matching", "wrong"]);
    work.open();
    work.press("w");
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.shown.len(), 1));
    work.press("backspace");

    let query = "é".repeat(FILTER_PREFIX_BYTES / 2 + 1);
    work.visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_text_in_range(None, &query, window, cx);
            view.sync_paste_history(cx);
        });
        assert_eq!(work.owner.read(cx).paste_history().unwrap().shown.len(), 2);
    });
    work.visual.run_until_parked();
    work.session(|session| assert!(session.shown.is_empty()));
}

#[gpui::test]
fn paste_history_rejects_a_pick_excluded_by_the_pending_query(cx: &mut TestAppContext) {
    use crate::state::clipboard_history::FILTER_PREFIX_BYTES;

    let mut work = Work::new(cx, "", &["matching", "wrong"]);
    work.open();
    work.press("w");
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.shown.len(), 1));
    work.press("backspace");
    work.session(|session| {
        assert_eq!(session.shown.len(), 2);
        assert_eq!(session.preview.serialize(), "wrong");
    });

    let query = "é".repeat(FILTER_PREFIX_BYTES / 2 + 1);
    work.visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_text_in_range(None, &query, window, cx);
            view.sync_paste_history(cx);
        });
        for key in ["down", "enter"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    });
    work.visual.run_until_parked();
    assert_eq!(state(&work.owner, &work.visual).0, "");
    work.session(|session| assert!(session.shown.is_empty()));
}

#[gpui::test]
fn a_marked_update_waits_for_the_background_filter_even_with_warm_keys(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["bộ nhớ", "ba", "other"]);
    work.open();
    work.press("x");
    work.visual.run_until_parked();
    work.press("backspace");
    work.session(|session| assert_eq!(session.shown.len(), 3));

    // Telex: a committed letter and the next mark arrive before one frame.
    work.visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_text_in_range(None, "b", window, cx);
            view.replace_and_mark_text_in_range(None, "ộ", None, window, cx);
        });
        window.refresh();
        window.draw(cx).clear(cx);
        let view = work.owner.read(cx);
        assert_eq!(view.paste_history().unwrap().shown.len(), 3);
        assert!(view.line_input.as_ref().unwrap().text() == "bộ");
    });
    work.visual.run_until_parked();
    work.session(|session| assert_eq!(session.shown.len(), 2));

    work.press("enter");
    work.owner.read_with(&work.visual, |view, _| {
        assert_eq!(view.paste_history().unwrap().shown.len(), 1);
        let input = view.line_input.as_ref().unwrap();
        assert!(input.buffer.serialize() == "bộ");
        assert!(input.composition().is_none());
    });
    work.press("enter");
    work.assert_closed();
    work.assert_text("bộ nhớ");
}

#[gpui::test]
fn the_large_history_lays_out_only_visible_rows(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &[]);
    work.visual.update(|_, cx| {
        install(
            Box::new(FixedProbe),
            work.temp.path().to_owned(),
            Some(&Settings {
                clipboard_history_size: 2000,
                ..Settings::default()
            }),
            cx,
        );
        for index in 0..2000 {
            write(ClipboardItem::new_string(format!("entry {index}")), cx);
        }
    });
    work.open();
    work.session(|session| assert_eq!(session.shown.len(), 2000));
    assert!(work.visual.debug_bounds("paste-history-row-0").is_some());
    assert!(work.visual.debug_bounds("paste-history-row-1999").is_none());
    work.visual.simulate_input("entry 0");
    work.session(|session| assert_eq!(session.shown.len(), 1));
    work.press("enter");
    work.assert_text("entry 0");
}

#[gpui::test]
fn a_history_block_pasted_into_carets_at_different_indents_reindents_at_each_caret(
    cx: &mut TestAppContext,
) {
    let original = "  a\n      b";
    let mut work = Work::new(cx, original, &["one\n  two\n    three"]);
    work.owner.update(&mut work.visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().selections = SelectionSet {
            selections: vec![Selection::caret(10), Selection::caret(2)],
        };
        cx.notify();
    });
    work.open();
    work.press("enter");
    work.assert_text("  one\n  two\n    threea\n      one\n      two\n        threeb");
    work.press("cmd-z");
    work.assert_text(original);
}

#[gpui::test]
fn a_history_pick_into_a_column_block_pastes_like_cmd_v(cx: &mut TestAppContext) {
    let original = "    first\n    second";
    let mut work = Work::new(cx, original, &["one\n  two\n    three"]);
    work.owner.update(&mut work.visual, |view, cx| {
        view.set_column_block(
            crate::state::column::ColumnBlock {
                anchor: (0, 4),
                head: (1, 4),
                set: SelectionSet {
                    selections: vec![Selection::caret(14), Selection::caret(4)],
                },
                virtual_cells: vec![0, 0],
                remeasure_corners: false,
            },
            false,
            cx,
        );
    });
    work.open();
    work.press("enter");
    work.assert_text("    one\n  two\n    threefirst\n    one\n  two\n    threesecond");
    work.press("cmd-z");
    work.assert_text(original);
}

#[gpui::test]
fn an_older_whole_line_cut_picked_from_history_lands_above_the_line_at_its_indent(
    cx: &mut TestAppContext,
) {
    let mut work = Work::new(cx, "  one\n    two\n    three\n", &[]);
    work.press("cmd-x");
    work.assert_text("    two\n    three\n");
    work.visual
        .update(|_, cx| write(ClipboardItem::new_string("newer".into()), cx));
    work.owner.update(&mut work.visual, |view, cx| {
        view.select_at(14, false, false, cx)
    });
    work.open();
    work.press("down enter");
    work.assert_text("    two\n    one\n    three\n");
    work.assert_entries(&["  one\n", "newer"]);
    work.visual.update(|_, cx| {
        let item = cx.read_from_clipboard().unwrap();
        assert!(
            item.metadata()
                .is_some_and(|metadata| metadata.contains("tempest_lines")),
            "the picked whole-line entry lost its line metadata"
        );
    });
    work.press("cmd-z");
    work.assert_text("    two\n    three\n");
}

#[gpui::test]
fn a_copy_reference_entry_pastes_inline_at_the_caret(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "first\nsecond", &[]);
    let root = work.temp.path().canonicalize().unwrap();
    work.owner.update(&mut work.visual, |view, cx| {
        view.project_root = Some(root);
        cx.notify();
    });
    work.press("down alt-shift-cmd-c");
    work.assert_entries(&["a.ts:2"]);
    work.visual.update(|_, cx| {
        assert!(
            read(cx, |model| model
                .entries()
                .next()
                .unwrap()
                .metadata
                .is_none())
            .unwrap()
        );
    });
    work.owner.update(&mut work.visual, |view, cx| {
        view.select_at(2, false, false, cx)
    });
    work.open();
    work.press("enter");
    work.assert_text("fia.ts:2rst\nsecond");
}

#[gpui::test]
fn an_open_filtered_popup_updates_after_an_outside_copy(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &[]);
    let probe = FakeProbe::default();
    work.visual.update(|window, cx| {
        install(
            Box::new(probe.clone()),
            work.temp.path().to_owned(),
            None,
            cx,
        );
        write(ClipboardItem::new_string("older match".into()), cx);
        window.activate_window();
    });
    work.visual.run_until_parked();
    work.open();
    work.visual.simulate_input("match");
    let old = work.session(|session| session.shown[0]);
    work.visual.deactivate_window();
    work.visual.update(|window, cx| {
        assert!(!window.is_window_active());
        cx.write_to_clipboard(ClipboardItem::new_string("outside match".into()));
        probe.count.set(1);
        window.activate_window();
    });
    work.visual.run_until_parked();
    work.assert_entries(&["outside match", "older match"]);
    work.session(|session| {
        assert_eq!(session.shown.len(), 2);
        assert_eq!(session.shown[1], old);
        assert!(session.picks.contains(old));
        assert_eq!(session.picks.cursor(), Some(1));
    });
    work.press("up enter");
    work.assert_text("outside match");
}

#[gpui::test]
fn shrinking_capacity_updates_open_rows_and_drops_evicted_picks(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["evicted", "retained", "newest"]);
    work.open();
    work.press("down shift-down");
    let evicted = work.session(|session| {
        let evicted = session.shown[2];
        assert!(session.picks.contains(evicted));
        evicted
    });
    work.visual.update(|_, cx| {
        crate::clipboard_history::apply_settings(
            &Settings {
                clipboard_history_size: 2,
                ..Settings::default()
            },
            cx,
        );
    });
    work.visual.run_until_parked();
    work.assert_entries(&["newest", "retained"]);
    work.session(|session| {
        assert_eq!(session.shown.len(), 2);
        assert!(!session.picks.contains(evicted));
        assert_eq!(session.picks.cursor(), Some(1));
    });
    work.press("enter");
    work.assert_closed();
    work.assert_text("retained");
}

#[gpui::test]
fn delete_during_filtering_does_not_remove_a_stale_pick(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["matching", "wrong"]);
    work.open();
    work.visual.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("m").unwrap(), cx);
        assert_eq!(work.owner.read(cx).paste_history().unwrap().shown.len(), 2);
        window.dispatch_keystroke(gpui::Keystroke::parse("delete").unwrap(), cx);
    });
    work.visual.run_until_parked();
    work.assert_entries(&["wrong", "matching"]);
    work.session(|session| assert_eq!(session.shown.len(), 1));
    work.press("delete");
    work.assert_entries(&["wrong"]);
}

#[gpui::test]
fn forward_delete_while_composing_edits_only_the_mark(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["clipboard entry"]);
    work.open();
    work.visual.update(|window, app| {
        work.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ộb", Some(0..0), window, cx);
        });
    });
    work.press("delete");
    work.assert_entries(&["clipboard entry"]);
    work.owner.read_with(&work.visual, |view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert!(input.buffer.is_empty());
        assert!(input.composition().is_some_and(|mark| mark.text == "b"));
    });
}

#[gpui::test]
fn joining_whole_line_picks_pastes_above_the_landing_line(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "first\nsecond\ntarget", &[]);
    work.press("cmd-c");
    work.owner.update(&mut work.visual, |view, cx| {
        view.select_at(8, false, false, cx)
    });
    work.press("cmd-c");
    work.assert_entries(&["second\n", "first\n"]);
    work.owner.update(&mut work.visual, |view, cx| {
        view.select_at(15, false, false, cx)
    });
    work.open();
    work.press("shift-down enter");
    work.assert_closed();
    work.assert_text("first\nsecond\nsecond\nfirst\ntarget");
}

#[gpui::test]
fn paste_history_cancels_deferred_enter_when_any_pick_is_evicted(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "", &["miss", "older match", "newer match"]);
    work.visual.update(|_, cx| {
        crate::clipboard_history::apply_settings(
            &Settings {
                clipboard_history_size: 3,
                ..Settings::default()
            },
            cx,
        );
    });
    work.open();
    work.visual.simulate_input("match");
    work.press("shift-down");
    work.session(|session| assert_eq!(session.picks.picked(&session.shown).count(), 2));

    work.visual.update(|_, cx| {
        write(ClipboardItem::new_string("latest match".into()), cx);
    });
    work.visual.update(|window, app| {
        work.owner.update(app, |view, cx| {
            let enter = gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            assert!(view.paste_history_key(&enter, window, cx));
            assert!(
                view.paste_history().is_some(),
                "Enter did not wait for filtering"
            );
        });
        crate::clipboard_history::apply_settings(
            &Settings {
                clipboard_history_size: 2,
                ..Settings::default()
            },
            app,
        );
    });
    work.visual.run_until_parked();
    work.assert_text("");
    work.session(|session| assert_eq!(session.shown.len(), 2));
    work.press("enter");
    work.assert_text("newer match");
}
