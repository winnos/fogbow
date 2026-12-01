use gpui::{Bounds, ClipboardItem, EntityInputHandler, TestAppContext, point, size};
use tempest_history::{Event, EventKind};

use crate::{
    actions,
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::{actions::ActionId, focus::FocusRegion, history_run_menu, popup::Mode},
    theme_adapter::{ThemeAdapter, color, length},
};

const CARD: &str = "put-label-card";
const FIELD: &str = "put-label-input";
const MARK: &str = "tiếng";

fn project(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
    assert!(work.read(|view, _| view.history_recorder().is_some()));
    (temp, work)
}

fn dispatch(work: &mut Workbench) {
    work.visual
        .update(|window, cx| window.dispatch_action(actions::action(ActionId::PutLabel), cx));
    work.settle();
}

fn card(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    let (temp, mut work) = project(cx);
    dispatch(&mut work);
    assert!(work.bounds(CARD).is_some());
    (temp, work)
}

fn events(work: &mut Workbench, cx: &mut TestAppContext) -> Vec<Event> {
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    work.read(|view, _| view.history_recorder().unwrap().history().events().unwrap())
}

fn value(work: &Workbench) -> String {
    work.read(|view, _| view.line_input.as_ref().unwrap().text())
}

fn type_text(work: &mut Workbench, text: &str) {
    work.visual.simulate_input(text);
    work.settle();
}

fn draw(work: &mut Workbench) {
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn put_label_paints_a_title_and_placeholder(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    assert!(work.bounds("Put Label").is_some());
    assert!(work.bounds(FIELD).is_some());
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
        ("Label name".into(), false, false)
    );
}

#[gpui::test]
fn owned_query_uses_the_empty_session_defaults(cx: &mut TestAppContext) {
    let (_temp, work) = card(cx);
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::PutLabel));
        let session = view.popup.as_ref().unwrap();
        assert_eq!(session.state.mode, Mode::InputOnly);
        assert!(session.state.items.is_empty() && session.state.filtered.is_empty());
        assert!(session.state.selected.is_none() && session.state.query().is_empty());
        assert!(session.actions.is_empty() && session.test_subject_paths.is_empty());
        assert!(!session.query_dragging && session.query_scroll.get() == 0.);
        assert!(session.files.is_none() && session.tabs.is_none() && session.symbols.is_none());
        assert!(session.typescript.is_none() && session.branches.is_none());
        assert!(session.usages.is_none() && session.everywhere.is_none());
    });
}

#[gpui::test]
fn typing_paints_the_label_in_the_field(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    work.keys("r e v i e w");
    draw(&mut work);
    assert_eq!(value(&work), "review");
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
        ("review".into(), false, false)
    );
}

#[gpui::test]
fn enter_records_one_project_label_and_closes(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    type_text(&mut work, "Before review");
    work.keys("enter");
    assert!(work.read(|view, _| view.popup.is_none() && view.owned_popup().is_none()));
    let events = events(&mut work, cx);
    let [event] = events.as_slice() else {
        panic!("expected one project label")
    };
    assert_eq!(event.kind, EventKind::Label);
    assert_eq!(event.label.as_deref(), Some("Before review"));
    assert!(event.path.is_none());
}

#[gpui::test]
fn enter_with_only_spaces_leaves_the_card_open(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    type_text(&mut work, "   ");
    work.keys("enter");
    assert!(work.bounds(CARD).is_some());
    assert_eq!(value(&work), "   ");
    assert!(events(&mut work, cx).is_empty());
}

#[gpui::test]
fn escape_discards_unsubmitted_text(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    type_text(&mut work, "Draft");
    work.keys("escape");
    assert!(work.read(|view, _| view.popup.is_none()));
    assert!(events(&mut work, cx).is_empty());
}

#[gpui::test]
fn marked_text_is_painted_and_underlined_in_the_field(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    work.mark(MARK);
    draw(&mut work);
    assert_eq!(value(&work), MARK);
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
        (MARK.into(), false, false)
    );
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        let bounds = view
            .bounds_for_range(range, view.input.line_bounds.unwrap(), window, cx)
            .unwrap();
        let a = cx.global::<ThemeAdapter>();
        let hairline = length(a.scales.border.hairline);
        let underline = Bounds::new(
            point(bounds.origin.x, bounds.bottom() - hairline),
            size(bounds.size.width, hairline),
        );
        let expected = Bounds::from_corners(
            window.pixel_snap_point(underline.origin),
            window.pixel_snap_point(underline.bottom_right()),
        )
        .scale(window.scale_factor());
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == color(a.theme.color.text_primary).into() && quad.bounds == expected
        }));
    });
}

#[gpui::test]
fn enter_while_composing_commits_only_the_mark(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    work.mark(MARK);
    work.keys("enter");
    assert!(work.bounds(CARD).is_some());
    work.read(|view, _| {
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), MARK);
    });
    assert!(events(&mut work, cx).is_empty());
    work.keys("enter");
    assert_eq!(events(&mut work, cx)[0].label.as_deref(), Some(MARK));
}

#[gpui::test]
fn escape_while_composing_clears_only_the_mark(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    type_text(&mut work, "Before ");
    work.mark(MARK);
    work.keys("escape");
    assert!(work.bounds(CARD).is_some());
    assert!(work.read(|view, _| view.input_composition().is_none()));
    assert_eq!(value(&work), "Before ");
    assert!(events(&mut work, cx).is_empty());
}

#[gpui::test]
fn an_editor_snippet_cannot_consume_the_cards_composition_escape(cx: &mut TestAppContext) {
    use crate::state::snippet::SnippetSession;

    let (_temp, mut work) = project(cx);
    let path = work.write("notes.txt", "abc");
    let id = work.open(&path);
    work.update(|view, _, cx| {
        view.select_at(0, false, false, cx);
        let doc = view.documents.get_mut(id).unwrap();
        let stops = vec![
            std::iter::once(0..1).collect(),
            std::iter::once(3..3).collect(),
        ];
        doc.snippet = Some(SnippetSession::start(stops, &doc.selections).unwrap());
    });
    dispatch(&mut work);
    work.mark(MARK);
    work.keys("escape");
    assert!(work.bounds(CARD).is_some());
    assert!(work.read(|view, _| view.input_composition().is_none()));
    assert_eq!(work.text(id), "abc");
}

#[gpui::test]
fn tab_while_composing_keeps_the_mark_and_query_focus(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    work.mark(MARK);
    work.keys("tab shift-tab");
    work.update(|view, window, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::PutLabel));
        assert!(view.focus.owns(FocusRegion::Query));
        assert!(view.focus_handle.is_focused(window));
        assert_eq!(view.input_composition().unwrap().text, MARK);
        assert!(
            view.line_input
                .as_ref()
                .unwrap()
                .buffer
                .serialize()
                .is_empty()
        );
    });
    assert!(events(&mut work, cx).is_empty());
}

#[gpui::test]
fn both_paste_routes_refuse_a_line_break(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    type_text(&mut work, "Keep");
    work.visual
        .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("one\r\ntwo".into())));
    work.keys("cmd-v");
    assert_eq!(value(&work), "Keep");
    work.update(|view, window, cx| {
        view.paste(ClipboardItem::new_string("three\nfour".into()), window, cx)
    });
    assert_eq!(value(&work), "Keep");
    work.visual
        .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(" this".into())));
    work.keys("cmd-v");
    assert_eq!(value(&work), "Keep this");
}

#[gpui::test]
fn a_long_label_paints_ellipsis_and_is_stored_whole(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    let label = "ế".repeat(200);
    type_text(&mut work, &label);
    draw(&mut work);
    assert_eq!(value(&work), label);
    assert!(crate::popup::QUERY_PAINT.with(|paint| paint.borrow().1));
    work.keys("home");
    draw(&mut work);
    assert!(crate::popup::QUERY_PAINT.with(|paint| paint.borrow().2));
    work.keys("enter");
    assert_eq!(
        events(&mut work, cx)[0].label.as_deref(),
        Some(label.as_str())
    );
}

#[gpui::test]
fn command_palette_replaces_the_owned_generation(cx: &mut TestAppContext) {
    let (_temp, mut work) = card(cx);
    let generation = work.read(|view, _| view.popup_generation);
    work.keys("cmd-shift-p");
    assert!(work.bounds("picker-panel").is_some());
    assert!(work.bounds(CARD).is_none());
    work.read(|view, _| {
        assert!(view.popup_generation > generation && view.owned_popup().is_none());
        assert!(
            view.popup
                .as_ref()
                .unwrap()
                .actions
                .contains(&ActionId::PutLabel)
        );
    });
    type_text(&mut work, "Put Label");
    work.keys("enter");
    work.visual
        .update(|window, cx| window.simulate_next_frame(cx));
    work.settle();
    assert!(work.bounds(CARD).is_some());
    assert_eq!(value(&work), "");
}

#[gpui::test]
fn closing_restores_editor_focus_and_the_same_caret(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx);
    let path = work.write("notes.txt", "abcdef");
    let doc = work.open(&path);
    work.keys("home right right");
    let before = work.read(|view, _| view.documents.active().unwrap().selections.clone());
    assert_eq!(before.selections[0].head, 2);
    dispatch(&mut work);
    type_text(&mut work, "Draft");
    work.keys("escape");
    work.update(|view, window, _| {
        assert!(view.editor_focused() && view.focus_handle.is_focused(window));
        assert_eq!(view.documents.get(doc).unwrap().selections, before);
    });
}

#[gpui::test]
fn put_label_is_disabled_without_a_recorder(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx);
    work.update(|view, _, _| {
        view.shutdown_local_history();
    });
    work.settle();
    work.read(|view, _| {
        assert!(view.history_recorder().is_none());
        assert!(
            !ActionId::PutLabel
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    dispatch(&mut work);
    assert!(work.read(|view, _| view.popup.is_none()));
}

#[gpui::test]
fn editor_local_history_menu_offers_put_label(cx: &mut TestAppContext) {
    let (_temp, mut work) = project(cx);
    let file = work.write("notes.txt", "before");
    work.open(&file);
    work.read(|view, _| {
        let rows = history_run_menu::editor_extra(&view.action_context(), Some("notes.txt"));
        let submenu = rows
            .iter()
            .find(|row| row.label.as_deref() == Some("Local History"))
            .unwrap();
        let label = submenu.children.last().unwrap();
        assert_eq!(label.action, Some(ActionId::PutLabel));
        assert!(label.enabled);
    });
}
