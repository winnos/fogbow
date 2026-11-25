use crate::{
    foundation::Foundation,
    state::{diagnostics::Severity, theme::Appearance},
    theme_adapter::ThemeAdapter,
};
use gpui::TestAppContext;
#[gpui::test]
fn diagnostics_attach_to_document_opened_through_symlinked_path(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.ts");
    let alias = temp.path().join("alias.ts");
    std::fs::write(&path, "😀const n = 1;\n").unwrap();
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_document(alias, cx);
        view
    });
    cx.run_until_parked();
    window.root(cx).unwrap().update(cx,|view,_| {
        let key=tempest_project::DocumentKey::new(&path).unwrap();
        let buffer=view.documents.active().unwrap().buffer.as_ref().unwrap().snapshot();
        let raw=serde_json::json!({"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":7}},"severity":1,"code":2322,"source":"typescript","message":"Type mismatch"});
        let batch=tempest_lsp::diagnostics::Batch{server:tempest_lsp::lifecycle::ServerId(1),uri:tempest_lsp::sync::key_to_uri(&key).unwrap(),version:Some(19),diagnostics:vec![serde_json::from_value(raw).unwrap()]};
        view.receive_diagnostics(key,batch,0,buffer,tempest_lsp::lifecycle::Encoding::Utf16);
        let doc=view.documents.active().unwrap();
        assert_eq!(doc.diagnostics.entries.len(),1);
        assert_eq!(doc.diagnostics.entries[0].range,4..9);
        assert_eq!(doc.diagnostics.entries[0].severity,Severity::Error);
        assert_eq!(view.documents.tabs.len(),1);
    });
}
#[gpui::test]
fn framed_diagnostics_reach_the_ui_then_edit_shifts_and_clear_removes_them(
    cx: &mut TestAppContext,
) {
    use crate::state::lsp::tests::{Fixture, runtime};
    use std::time::{Duration, Instant};
    cx.executor().allow_parking();
    let fixture = Fixture::new(false);
    let command = fixture.server.clone();
    let source = std::fs::read_to_string(&command).unwrap().replace(
        "diagnostics=[diagnostic]",
        "diagnostics=[] if method=='textDocument/didChange' else [diagnostic]",
    );
    std::fs::write(command, source).unwrap();
    let path = fixture.root.join("a.ts");
    std::fs::write(&path, "const n=1;").unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.lsp_environment = fixture.environment.clone();
        view.open_project(fixture.root.clone(), cx);
        view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
        view.open_document(path, cx);
        view
    });
    cx.run_until_parked();
    let owner = window.root(cx).unwrap();
    owner.update(cx, |view, cx| view.answer_folder_trust(true, cx));
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if owner.read_with(cx, |view, _| {
            view.active_diagnostic_codes().is_empty()
                && !view
                    .documents
                    .active()
                    .unwrap()
                    .diagnostics
                    .entries
                    .is_empty()
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    owner.update(cx, |view, cx| {
        view.edit(
            tempest_text::EditCommand::Insert("hi"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        assert_eq!(
            view.documents.active().unwrap().diagnostics.entries[0].range,
            2..3
        );
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server clear never reached the document"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let session = owner
        .update(cx, |view, _| view.take_language_server_for_shutdown())
        .unwrap();
    runtime().block_on(session.shutdown());
}

#[gpui::test]
fn diagnostic_primitives_follow_glyph_ranges_and_severity_in_both_themes(cx: &mut TestAppContext) {
    use crate::state::diagnostics::Severity;
    use crate::{
        input::tests::setup,
        theme_adapter::{color, length},
    };
    use gpui::{Bounds, EntityInputHandler, point, size};
    let (_temp, owner, mut v) = setup(cx, "😀hello world\n".as_bytes());
    for appearance in [Appearance::Dark, Appearance::Light] {
        v.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        for severity in [
            Severity::Error,
            Severity::Warning,
            Severity::Info,
            Severity::Hint,
        ] {
            owner.update(&mut v, |view, cx| {
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                let entry = crate::state::diagnostics::Diagnostic {
                    server: tempest_lsp::lifecycle::ServerId(1),
                    range: 4..9,
                    severity,
                    unnecessary: true,
                    deprecated: false,
                    source: Some("typescript".into()),
                    code: Some("2322".into()),
                    message: "Type 'string' is not assignable.\n  Details".into(),
                };
                doc.diagnostics.entries = std::sync::Arc::new(vec![entry]);
                cx.notify();
            });
            v.run_until_parked();
            v.update(|window, app| {
                owner.update(app, |view, cx| {
                    let editor = view.input.bounds.unwrap().1;
                    let glyph = view.bounds_for_range(2..7, editor, window, cx).unwrap();
                    let a = cx.global::<ThemeAdapter>();
                    let expected = window.pixel_snap_bounds(glyph).scale(window.scale_factor());
                    let ink = color(severity.color(&a.theme.color));
                    let underlines: Vec<_> = window
                        .painted_underlines()
                        .into_iter()
                        .filter(|u| u.color == ink)
                        .collect();
                    if severity == Severity::Hint {
                        assert!(underlines.is_empty(), "hint must use separate dotted quads");
                        let dots: Vec<_> = window
                            .painted_quads()
                            .into_iter()
                            .filter(|q| {
                                q.background == ink.into()
                                    && q.bounds.size.height
                                        == (a.scales.metric.squiggle_thickness
                                            * window.scale_factor())
                                        .into()
                            })
                            .collect();
                        assert!(dots.len() > 2, "hint dots were not painted");
                        assert_eq!(dots[0].bounds.origin.x, expected.origin.x);
                        assert_eq!(
                            dots[1].bounds.origin.x - dots[0].bounds.origin.x,
                            (a.scales.metric.squiggle_wavelength * window.scale_factor()).into()
                        );
                    } else {
                        assert_eq!(underlines.len(), 1);
                        let underline = &underlines[0];
                        assert_eq!(underline.bounds.origin.x, expected.origin.x);
                        assert_eq!(underline.bounds.size.width, expected.size.width);
                        assert_eq!(
                            underline.thickness,
                            (a.scales.metric.squiggle_thickness * window.scale_factor()).into()
                        );
                        assert_eq!(underline.wavy, (severity != Severity::Info).into());
                        assert!(
                            underline.bounds.bottom() <= expected.bottom(),
                            "underline extends below its line box: {:?} vs {:?}",
                            underline.bounds,
                            expected
                        );
                    }
                    let marker = Bounds::new(
                        point(
                            editor.origin.x
                                + length(
                                    a.scales.metric.gutter_pad_left
                                        + (a.scales.metric.gutter_marker_lane
                                            - a.scales.metric.gutter_marker_dot)
                                            / 2.,
                                ),
                            glyph.origin.y
                                + length(
                                    (a.scales.typography.code_md.line
                                        - a.scales.metric.gutter_marker_dot)
                                        / 2.,
                                ),
                        ),
                        size(
                            length(a.scales.metric.gutter_marker_dot),
                            length(a.scales.metric.gutter_marker_dot),
                        ),
                    );
                    let marker = window
                        .pixel_snap_bounds(marker)
                        .scale(window.scale_factor());
                    let painted = window
                        .painted_quads()
                        .into_iter()
                        .find(|q| q.background == ink.into() && q.bounds == marker)
                        .expect("severity-colored seven-pixel gutter marker is missing");
                    assert_eq!(
                        painted.corner_radii.top_left,
                        (a.scales.metric.gutter_marker_dot / 2. * window.scale_factor()).into(),
                        "circle radius must fit the marker"
                    );
                    assert_eq!(
                        painted.bounds.intersect(&painted.content_mask.bounds),
                        painted.bounds
                    );
                })
            });
        }
    }
}
#[gpui::test]
fn measured_hover_card_is_offset_and_input_hides_it(cx: &mut TestAppContext) {
    use crate::input::tests::setup;
    let (_temp, owner, mut v) = setup(cx, b"const n=1;");
    owner.update(&mut v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries =
            std::sync::Arc::new(vec![crate::state::diagnostics::Diagnostic {
                server: tempest_lsp::lifecycle::ServerId(1),
                range: 6..7,
                severity: Severity::Error,
                unnecessary: false,
                deprecated: false,
                source: Some("typescript".into()),
                code: Some("2322".into()),
                message: "Type 'string' is not assignable.\n  Details".into(),
            }]);
        cx.notify();
    });
    v.run_until_parked();
    let target = owner.update(&mut v, |view, cx| {
        let target = view.diagnostic_targets[0].clone();
        view.hover_diagnostic_at(target.bounds.x + 1., target.bounds.y + 1., cx);
        assert!(!view.diagnostic_hover_visible());
        let now = view.input.epoch.elapsed().as_millis() as u64;
        view.diagnostic_hover.tick(now + 350, 350, 80);
        cx.notify();
        target
    });
    v.run_until_parked();
    let card = v
        .debug_bounds("diagnostic-hover")
        .expect("actual hover panel was not painted");
    let snapped = v.update(|window, _| {
        window.pixel_snap_bounds(gpui::Bounds::new(
            gpui::point(
                crate::theme_adapter::length(target.bounds.x - 12.),
                card.origin.y,
            ),
            card.size,
        ))
    });
    assert_eq!(card.origin.x, snapped.origin.x);
    assert!(f32::from(card.origin.y) >= target.bounds.y + target.bounds.height + 4.);
    v.simulate_mouse_move(card.center(), None, gpui::Modifiers::default());
    v.run_until_parked();
    owner.update(&mut v, |view, _| {
        let now = view.input.epoch.elapsed().as_millis() as u64;
        view.diagnostic_hover.tick(now + 1000, 350, 80);
        assert!(
            view.diagnostic_hover_visible(),
            "entering the card was mistaken for leaving both hover regions"
        );
    });
    let selection = owner.read_with(&v, |view, _| {
        view.documents.active().unwrap().selections.clone()
    });
    v.simulate_mouse_down(
        card.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    v.simulate_mouse_up(
        card.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections,
            selection,
            "clicking the card must not move the underlying caret"
        )
    });
    v.simulate_keystrokes("x");
    v.run_until_parked();
    assert!(v.debug_bounds("diagnostic-hover").is_none());
}

#[gpui::test]
fn hover_renders_every_diagnostic_at_the_pointer(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"const n=1;");
    owner.update(&mut v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.entries = std::sync::Arc::new(
            ["2322", "6133"]
                .into_iter()
                .map(|code| crate::state::diagnostics::Diagnostic {
                    server: tempest_lsp::lifecycle::ServerId(1),
                    range: 6..7,
                    severity: Severity::Error,
                    unnecessary: false,
                    deprecated: false,
                    source: Some("typescript".into()),
                    code: Some(code.into()),
                    message: code.into(),
                })
                .collect(),
        );
        cx.notify();
    });
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        let t = view.diagnostic_targets[0].clone();
        view.hover_diagnostic_at(t.bounds.x + 1., t.bounds.y + 1., cx);
        let now = view.input.epoch.elapsed().as_millis() as u64;
        view.diagnostic_hover.tick(now + 350, 350, 80);
        cx.notify();
    });
    v.run_until_parked();
    assert!(v.debug_bounds("diagnostic-message-2322").is_some());
    assert!(v.debug_bounds("diagnostic-message-6133").is_some());
}
