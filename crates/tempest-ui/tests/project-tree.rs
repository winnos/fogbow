use gpui::{Context, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use std::{cell::RefCell, rc::Rc};
use tempest_ui::{
    state::theme::Appearance,
    theme_adapter::ThemeAdapter,
    tree::{OpenFileRequest, ProjectTree},
};

#[gpui::test]
fn clicking_a_real_file_selects_it_and_emits_an_open_request(cx: &mut TestAppContext) {
    let fixture = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    let file = fixture.path().join("a.ts");
    std::fs::write(&file, "export const value = 1;\n").unwrap();
    cx.update(|cx| cx.set_global(ThemeAdapter::new(Appearance::Dark)));
    let window = cx
        .add_window(|_, cx: &mut Context<ProjectTree>| ProjectTree::new(fixture.path().into(), cx));
    let view = window.root(cx).unwrap();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let events = opened.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &OpenFileRequest, _| {
            events.borrow_mut().push(event.0.clone())
        })
        .detach()
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let bounds = visual
        .debug_bounds("tree-row-0")
        .expect("real directory row is laid out");
    let adapter = ThemeAdapter::new(Appearance::Dark);
    assert_eq!(
        f32::from(bounds.size.height),
        adapter.scales.metric.tree_row_height
    );
    assert_eq!(f32::from(bounds.left()), adapter.scales.space.step_1_5);
    let viewport = visual.update(|window, _| window.viewport_size());
    assert_eq!(
        f32::from(viewport.width - bounds.right()),
        adapter.scales.space.step_1_5
    );
    visual.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    assert_eq!(opened.borrow().as_slice(), [file]);
    view.read_with(&visual, |tree, _| {
        assert_eq!(tree.state.selected(), Some([0].as_slice()))
    });
}
