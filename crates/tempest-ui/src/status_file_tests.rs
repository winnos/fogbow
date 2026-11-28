use crate::input::tests::setup;
use gpui::TestAppContext;

const CRLF_FIXTURE: &[u8] = include_bytes!("../../../fixtures/ts-sample/crlf.ts");
const BAD_UTF8_FIXTURE: &[u8] = include_bytes!("../../../fixtures/ts-sample/bad-utf8.ts");

#[gpui::test]
fn file_segments_sit_left_of_the_caret_position(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, CRLF_FIXTURE);
    let status = owner.read_with(&visual, |shell, _| shell.file_status().unwrap());
    assert_eq!(status.line_ending, "CRLF");
    assert_eq!(status.encoding, "UTF-8");
    assert_eq!(status.indentation, "4 spaces");

    let bar = visual.debug_bounds("statusbar").unwrap();
    let mut previous_right = bar.left();
    for selector in [
        "status-line-ending",
        "status-encoding",
        "status-indentation",
        "caret-position",
    ] {
        let segment = visual.debug_bounds(selector).unwrap();
        assert!(segment.left() >= previous_right);
        assert!(segment.right() <= bar.right());
        assert!((f32::from(segment.center().y - bar.center().y)).abs() <= 0.5);
        previous_right = segment.right();
    }
}

#[gpui::test]
fn file_segments_follow_the_active_tab_and_hide_without_a_document(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"a\nb");
    let label = |visual: &gpui::VisualTestContext| {
        owner.read_with(visual, |shell, _| shell.file_status().unwrap().line_ending)
    };
    assert_eq!(label(&visual), "LF");
    let lf_width = visual
        .debug_bounds("status-line-ending")
        .unwrap()
        .size
        .width;

    let path = temp.path().join("crlf.ts");
    std::fs::write(&path, CRLF_FIXTURE).unwrap();
    owner.update(&mut visual, |shell, cx| shell.open_document(path, cx));
    visual.run_until_parked();
    assert_eq!(label(&visual), "CRLF");
    assert!(
        visual
            .debug_bounds("status-line-ending")
            .unwrap()
            .size
            .width
            > lf_width
    );
    owner.update_in(&mut visual, |shell, window, cx| {
        shell.switch_document(1, window, cx)
    });
    visual.run_until_parked();
    assert_eq!(label(&visual), "LF");
    assert_eq!(
        visual
            .debug_bounds("status-line-ending")
            .unwrap()
            .size
            .width,
        lf_width
    );

    owner.update(&mut visual, |shell, cx| {
        shell.close_document(2, cx);
        shell.close_document(1, cx);
    });
    visual.run_until_parked();
    for selector in [
        "status-line-ending",
        "status-encoding",
        "status-indentation",
        "status-read-only",
    ] {
        assert!(visual.debug_bounds(selector).is_none(), "{selector}");
    }
    assert!(visual.debug_bounds("statusbar").is_some());
}

#[gpui::test]
fn read_only_lock_appears_with_its_reason(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, BAD_UTF8_FIXTURE);
    assert!(visual.debug_bounds("status-read-only").is_some());
    assert!(visual.debug_bounds("status-encoding").is_some());
    owner.read_with(&visual, |shell, _| {
        let reason = shell
            .documents
            .active()
            .unwrap()
            .read_only_reason
            .as_ref()
            .unwrap();
        assert_eq!(shell.file_status().unwrap().encoding, "Not UTF-8");
        for selector in ["status-read-only", "status-encoding"] {
            assert_eq!(
                shell.tooltips.content_for(selector).unwrap().lines(),
                [reason.as_str()]
            );
        }
    });

    let path = temp.path().join("valid.ts");
    std::fs::write(&path, "export const x = 1;").unwrap();
    owner.update(&mut visual, |shell, cx| shell.open_document(path, cx));
    visual.run_until_parked();
    assert!(visual.debug_bounds("status-read-only").is_none());
    owner.read_with(&visual, |shell, _| {
        assert_eq!(shell.file_status().unwrap().encoding, "UTF-8");
        assert!(shell.tooltips.content_for("status-encoding").is_none());
    });
}

#[gpui::test]
fn the_schema_segment_is_last_and_only_on_json_documents(cx: &mut TestAppContext) {
    use crate::json_tests::{open_json, settle};
    let (temp, owner, mut visual) = setup(cx, b"");
    assert!(visual.debug_bounds("status-schema").is_none());
    open_json(&owner, &mut visual, temp.path(), "data.json", "{}");
    settle(&mut visual);
    let schema = visual.debug_bounds("status-schema").unwrap();
    assert!(schema.left() >= visual.debug_bounds("status-indentation").unwrap().right());
    assert!(schema.right() <= visual.debug_bounds("caret-position").unwrap().left());
    owner.update_in(&mut visual, |view, window, cx| {
        view.switch_document(1, window, cx)
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("status-schema").is_none());
}

#[gpui::test]
fn the_schema_segment_tooltip_names_the_uri_and_source(cx: &mut TestAppContext) {
    use crate::json_tests::{open_json, settle};
    let (temp, owner, mut visual) = setup(cx, b"");
    let uri = tempest_json::bundled_by_name("package").unwrap().uri;
    open_json(
        &owner,
        &mut visual,
        temp.path(),
        "data.json",
        &format!(r#"{{"$schema":"{uri}"}}"#),
    );
    settle(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.tooltips.content_for("status-schema").unwrap().lines(),
            [format!("{uri}\nfrom $schema")]
        );
    });
}
