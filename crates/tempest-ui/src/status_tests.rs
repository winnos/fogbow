use crate::input::tests::setup;
use gpui::TestAppContext;

#[gpui::test]
fn caret_position_widget_appears_at_the_right_of_the_statusbar(cx: &mut TestAppContext) {
    let (_temp, _owner, mut v) = setup(cx, "á😀e\u{301}\t\nx".as_bytes());
    let position = v
        .debug_bounds("caret-position")
        .expect("visible line:col widget");
    let bar = v.debug_bounds("statusbar").unwrap();
    assert!(position.right() <= bar.right());
    assert!(position.left() > bar.center().x);
    assert!((f32::from(position.center().y - bar.center().y)).abs() <= 0.5);
}

#[gpui::test]
fn caret_position_follows_navigation_tab_switches_and_composition_preview(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (temp, owner, mut v) = setup(cx, "á😀\nline".as_bytes());
    let text =
        |v: &gpui::VisualTestContext| owner.read_with(v, |view, _| view.caret_position().unwrap());
    assert_eq!(text(&v), "1:1");
    let width = v.debug_bounds("caret-position").unwrap().size.width;
    v.simulate_keystrokes("cmd-right");
    v.run_until_parked();
    assert_eq!(text(&v), "1:3");
    assert_eq!(
        v.debug_bounds("caret-position").unwrap().size.width,
        width,
        "tabular digits keep equal-width columns"
    );
    v.simulate_keystrokes("cmd-down");
    assert_eq!(text(&v), "2:5");
    v.simulate_keystrokes("cmd-shift-up");
    assert_eq!(text(&v), "1:1", "display the head of a reversed selection");
    owner.update_in(&mut v, |view, window, cx| {
        view.replace_and_mark_text_in_range(None, "ế", Some(1..1), window, cx)
    });
    v.run_until_parked();
    assert_eq!(text(&v), "1:2");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "á😀\nline"
        )
    });
    let path = temp.path().join("b.ts");
    std::fs::write(&path, "b").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(path, cx));
    v.run_until_parked();
    assert_eq!(text(&v), "1:1");
    owner.update_in(&mut v, |view, window, cx| {
        view.switch_document(1, window, cx)
    });
    v.run_until_parked();
    assert_eq!(text(&v), "1:2");
}

#[gpui::test]
fn caret_position_is_absent_when_no_document_is_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"clean");
    owner.update(&mut v, |view, cx| view.close_document(1, cx));
    v.run_until_parked();
    assert!(v.debug_bounds("caret-position").is_none());
    owner.read_with(&v, |view, _| assert_eq!(view.caret_position(), None));
}

#[gpui::test]
fn ready_status_dot_matches_mock_inset(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"x");
    owner.update(&mut v, |view, cx| {
        let mut trust =
            crate::state::trust::FolderTrust::load(temp.path().into(), temp.path().join("trust"));
        trust.dont_trust();
        view.folder_trust = Some(trust);
        view.lsp_status.state = Some(tempest_lsp::lifecycle::State::Ready {
            encoding: tempest_lsp::lifecycle::Encoding::Utf16,
            generation: 1,
        });
        cx.notify();
    });
    v.run_until_parked();
    let dot = v.debug_bounds("status-ready-dot").unwrap();
    assert_eq!(f32::from(dot.origin.x), 18.);
    assert_eq!(f32::from(dot.size.width), 7.);
}
