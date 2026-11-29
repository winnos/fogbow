use crate::{foundation::Foundation, input::tests::setup, state::settings};
use gpui::{TestAppContext, VisualTestContext};
use std::cell::RefCell;

thread_local! {
    static GUIDES: RefCell<Option<Vec<(usize, u32, bool)>>> = const { RefCell::new(None) };
}

pub(crate) fn observe_guide(row: usize, level: u32, active: bool) {
    GUIDES.with(|guides| {
        if let Some(guides) = guides.borrow_mut().as_mut() {
            guides.push((row, level, active));
        }
    });
}

pub(crate) fn painted_guides(visual: &mut VisualTestContext) -> Vec<(usize, u32, bool)> {
    GUIDES.with(|guides| guides.replace(Some(Vec::new())));
    visual.update(|window, app| {
        window.refresh();
        window.draw(app).clear(app);
    });
    GUIDES.with(|guides| guides.take().unwrap())
}

#[gpui::test]
fn guides_paint_only_for_visible_rows(cx: &mut TestAppContext) {
    let text = format!("outer\n{}", "  line\n".repeat(49_999));
    let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
    painted_guides(&mut visual);
    owner.update(&mut visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().line_count(), 50_001);
        // Stay away from the start and end of the buffer.
        doc.viewport.borrow_mut().y = 65_000.;
    });
    let painted = painted_guides(&mut visual);
    let visible = owner.read_with(&visual, |view: &Foundation, _| {
        view.documents
            .active()
            .unwrap()
            .viewport
            .borrow()
            .visible
            .clone()
    });
    assert!(visible.start > 0 && visible.end < 50_000);
    assert_eq!(
        painted,
        visible.map(|line| (line, 1, false)).collect::<Vec<_>>()
    );
}

#[gpui::test]
fn the_setting_turns_guides_off(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"outer\n  inner\n    body\n");
    assert!(!painted_guides(&mut visual).is_empty());
    owner.update(&mut visual, |view, cx| {
        let edited = settings::load(&view.settings, Some(r#"{"editor.indentGuides":false}"#));
        view.apply_settings(edited, cx);
    });
    assert!(painted_guides(&mut visual).is_empty());
}

#[gpui::test]
fn scripted_sessions_keep_guides_off_after_settings_reload(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"outer\n  inner\n");
    assert!(!painted_guides(&mut visual).is_empty());
    owner.update(&mut visual, |view, cx| {
        view.set_editor_aids_enabled(false, cx);
        let reloaded = settings::load(&view.settings, Some(r#"{"editor.indentGuides":true}"#));
        view.apply_settings(reloaded, cx);
        assert!(view.settings.indent_guides);
    });
    assert!(painted_guides(&mut visual).is_empty());
    owner.update(&mut visual, |view, cx| {
        view.set_editor_aids_enabled(true, cx);
    });
    assert!(!painted_guides(&mut visual).is_empty());
}

#[gpui::test]
fn the_indent_unit_is_sampled_once_per_text_version(cx: &mut TestAppContext) {
    use crate::state::indent_guides::unit_samples;
    let (_temp, _owner, mut visual) = setup(cx, b"outer\n  inner\n    body\n");
    painted_guides(&mut visual);
    let first = unit_samples();
    assert!(!painted_guides(&mut visual).is_empty());
    assert_eq!(unit_samples(), first);
    visual.simulate_input("x");
    painted_guides(&mut visual);
    painted_guides(&mut visual);
    assert_eq!(unit_samples(), first + 1);
}
