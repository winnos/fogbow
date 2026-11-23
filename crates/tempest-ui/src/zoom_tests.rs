use super::Foundation;
use crate::{
    input::tests::setup,
    theme_adapter::{self, ThemeAdapter},
};
use gpui::{Entity, TestAppContext, VisualTestContext};

fn configured(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let (directory, owner, mut v) = setup(cx, b"editor text\nsecond line");
    let source = "// The session zoom must not change this file.\n{\"editor.fontSize\":20,\"editor.lineHeight\":1.8}\n";
    std::fs::write(directory.path().join("settings.json"), source).unwrap();
    owner.update(&mut v, |view, cx| {
        view.config_directory = Some(directory.path().into());
        view.apply_settings(super::read_settings(directory.path()), cx);
        view.watch_settings(cx);
    });
    v.run_until_parked();
    (directory, owner, v)
}

fn size(v: &VisualTestContext) -> f32 {
    v.read(|cx| cx.global::<ThemeAdapter>().scales.typography.code_md.size)
}

#[gpui::test]
fn zoom_in_then_actual_size_restores_the_setting(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = configured(cx);
    let chrome = v.read(|cx| {
        let a = cx.global::<ThemeAdapter>();
        (
            a.scales.typography.ui_md.size,
            a.scales.typography.ui_md.line,
            a.ui_family(),
        )
    });
    v.simulate_keystrokes("cmd-=");
    assert_eq!(size(&v), 21.);
    v.simulate_keystrokes("cmd-=");
    assert_eq!(size(&v), 22.);
    v.update(|_, cx| theme_adapter::appearance_changed(gpui::WindowAppearance::Light, cx));
    assert_eq!(size(&v), 22., "OS appearance does not reset session zoom");
    v.run_until_parked();
    v.simulate_keystrokes("cmd-0");
    assert_eq!(size(&v), 20.);
    v.simulate_keystrokes("cmd--");
    assert_eq!(size(&v), 19.);
    v.simulate_keystrokes("cmd-0");
    assert_eq!(size(&v), 20.);
    owner.read_with(&v, |view, cx| {
        assert_eq!(view.settings.font_size, 20);
        let a = cx.global::<ThemeAdapter>();
        assert_eq!(a.scales.typography.code_md.line, 36.);
        assert_eq!(
            (
                a.scales.typography.ui_md.size,
                a.scales.typography.ui_md.line,
                a.ui_family()
            ),
            chrome
        );
    });
}

#[gpui::test]
fn zoom_stops_at_the_range_limits(cx: &mut TestAppContext) {
    let (_directory, _owner, mut v) = configured(cx);
    for _ in 0..40 {
        v.simulate_keystrokes("cmd-=");
    }
    assert_eq!(size(&v), 32.);
    for _ in 0..50 {
        v.simulate_keystrokes("cmd--");
    }
    assert_eq!(size(&v), 10.);
    v.simulate_keystrokes("cmd-0");
    assert_eq!(size(&v), 20.);
}

#[gpui::test]
fn zoom_writes_nothing_to_settings_json(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = configured(cx);
    let path = directory.path().join("settings.json");
    let before = std::fs::read(&path).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    v.simulate_keystrokes("cmd-= cmd-= cmd-- cmd-0 cmd-=");
    v.run_until_parked();
    assert_eq!(size(&v), 21., "real bound actions executed");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
    owner.read_with(&v, |view, _| {
        assert_eq!(view.settings.font_size, 20);
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "editor text\nsecond line"
        );
    });
    assert_eq!(
        super::read_settings(directory.path()).unwrap().font_size,
        20
    );
}

#[gpui::test]
fn actual_size_after_a_settings_reload_restores_the_new_setting(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = configured(cx);
    v.simulate_keystrokes("cmd-= cmd-=");
    assert_eq!(size(&v), 22.);
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"editor.fontSize":15}"#,
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while owner.read_with(&v, |view, _| view.settings.font_size) != 15 {
        assert!(
            std::time::Instant::now() < deadline,
            "settings did not reload"
        );
        v.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    v.simulate_keystrokes("cmd-0");
    assert_eq!(size(&v), 15.);
    v.simulate_keystrokes("cmd--");
    assert_eq!(size(&v), 14.);
}
