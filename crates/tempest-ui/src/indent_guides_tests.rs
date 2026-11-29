use crate::{foundation::Foundation, input::tests::setup};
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
